//! Preview: how the TUI renders a goose-1.64-style ACP stream, driven by
//! `tests/fixtures/mock_goose_acp.py` (stdio JSON-RPC, no goose needed).
//!
//! Run with output:
//!   cargo test --test mock_goose_preview -- --nocapture
//!
//! The mock replays the same wire shapes goose v1.64.0 sends: thought and
//! message chunks, `tool_call` with `rawInput`, `tool_call_update` with
//! `_meta.toolNotification` (live_output / progress / message), the final
//! `content` + `rawOutput`, optionally the LLM title + `toolChainSummary`
//! (only when `toolCallLabelEnrichment` is requested — rossii requests it
//! now), and the goose-custom
//! `_goose/unstable/session/update` channel (status_message / usage_update /
//! message_usage) which rossii's client drops today.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rossii::acp::block_mode::BlockMode;
use rossii::acp::transcript::{Entry, Transcript};
use rossii::acp::{AcpClient, AcpClientOptions};
use rossii::tui::render::render_transcript_lines;
use serde_json::{json, Value};

const WIDTH: usize = 100;

fn mock_path() -> String {
    format!(
        "{}/tests/fixtures/mock_goose_acp.py",
        env!("CARGO_MANIFEST_DIR")
    )
}

/// Exactly what `ChatSession::connect` sends today (src/tui/session.rs:690-697).
fn our_caps() -> Value {
    json!({
        "fs": {"readTextFile": true, "writeTextFile": true},
        "_meta": {"goose": {
            "customNotifications": true,
            "toolCallLabelEnrichment": true
        }}
    })
}

/// Caps without the label-enrichment opt-in (goose keeps the default
/// `shell · <command…>` titles).
fn caps_without_enrichment() -> Value {
    let mut caps = our_caps();
    caps["_meta"]["goose"]
        .as_object_mut()
        .unwrap()
        .remove("toolCallLabelEnrichment");
    caps
}

async fn run_mock(caps: Value, mode: BlockMode) -> Arc<Mutex<Transcript>> {
    let client = AcpClient::spawn(AcpClientOptions {
        bin: "python3".into(),
        args: vec!["-u".into(), mock_path()],
        ..Default::default()
    })
    .expect("spawn mock goose");
    let transcript = Arc::new(Mutex::new(Transcript::new(mode)));
    let sink = Arc::clone(&transcript);
    client.on_update(Arc::new(move |update: Value| {
        let mut t = sink.lock().unwrap();
        t.set_now(0);
        t.handle_session_update(&update);
    }));
    client.initialize(caps).await.expect("initialize");
    let new = client
        .new_session(json!({"cwd": "/tmp", "mcpServers": []}))
        .await
        .expect("session/new");
    let sid = new["sessionId"].as_str().expect("sessionId").to_string();
    let result = client
        .prompt(
            &sid,
            json!([{"type": "text", "text": "Проверь, как рендерятся tool-блоки"}]),
            Some(Duration::from_secs(10)),
        )
        .await
        .expect("session/prompt");
    assert_eq!(result["stopReason"], "end_turn");
    // Let the reader thread drain notifications that arrived with the result.
    tokio::time::sleep(Duration::from_millis(100)).await;
    client.stop(Duration::from_millis(200)).await;
    transcript
}

fn screen(t: &Transcript) -> Vec<String> {
    render_transcript_lines(t, WIDTH)
        .into_iter()
        .map(|line| line.text)
        .collect()
}

fn print_screen(title: &str, t: &Transcript) {
    println!("\n──── {title} ────");
    for line in screen(t) {
        println!("{line}");
    }
}

/// Click the first rendered line containing `needle` (the TUI's mouse click).
fn click(t: &mut Transcript, needle: &str) {
    let lines = render_transcript_lines(t, WIDTH);
    let target = lines
        .iter()
        .find(|line| line.text.contains(needle))
        .and_then(|line| line.target)
        .unwrap_or_else(|| {
            let text: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
            panic!("no click target on a line with {needle:?}: {text:#?}")
        });
    assert!(
        t.toggle_at(target),
        "toggle_at({target:?}) failed for {needle:?}"
    );
}

#[tokio::test]
async fn preview_mock_goose_turn_closed_then_expand_step_by_step() {
    let transcript = run_mock(our_caps(), BlockMode::Closed).await;
    let mut t = transcript.lock().unwrap();

    // The transcript state itself: comments and tool output were all received.
    assert!(
        t.entries()
            .iter()
            .any(|entry| matches!(entry, Entry::Answer(a) if a.text.contains("Посмотрю тесты"))),
        "agent_message_chunk before the tool call becomes an Answer"
    );
    assert!(
        t.entries()
            .iter()
            .any(|entry| matches!(entry, Entry::Answer(a) if a.text.contains("Готово"))),
        "final agent_message_chunk becomes an Answer"
    );

    print_screen(
        "1. после хода, BlockMode::Closed (дефолт): комментарии-Answer видны, Working свёрнут",
        &t,
    );
    let collapsed = screen(&t);
    assert!(collapsed.iter().any(|l| l.contains("Working")));
    assert!(
        !collapsed.iter().any(|l| l.contains("Нужно найти тесты")),
        "thought is collapsed: {collapsed:#?}"
    );
    assert!(
        !collapsed.iter().any(|l| l.contains("7:use rossii")),
        "tool output is collapsed: {collapsed:#?}"
    );

    // The second Working group is the one that holds the tool group.
    click(&mut t, "Working · Thoughts: 88 chars · Tools: ✅ 1");
    print_screen(
        "2. клик по Working: Thought и Tools — независимые, оба свёрнуты",
        &t,
    );
    let work_open = screen(&t);
    assert!(work_open.iter().any(|l| l.contains("Thought")));
    assert!(work_open.iter().any(|l| l.contains("Tools")));
    assert!(!work_open.iter().any(|l| l.contains("Нужно найти тесты")));
    assert!(!work_open.iter().any(|l| l.contains("rg -n")));

    click(&mut t, "Tools · 1");
    print_screen(
        "3. клик по Tools: дети всё ещё свёрнуты — видны только команды (detail из rawInput)",
        &t,
    );
    let tools_open = screen(&t);
    assert!(
        tools_open
            .iter()
            .any(|l| l.contains("Find ToolCallBlock render tests")),
        "LLM title from goose enrichment names the call: {tools_open:#?}"
    );
    assert!(tools_open.iter().any(|l| l.contains("rg -n")));
    assert!(
        !tools_open.iter().any(|l| l.contains("7:use rossii")),
        "child tool block is still collapsed: {tools_open:#?}"
    );

    click(&mut t, "rg -n");
    print_screen(
        "4. клик по дочернему shell: команда + content (вывод инструмента)",
        &t,
    );
    let child_open = screen(&t);
    assert!(child_open.iter().any(|l| l.contains("rg -n")));
    assert!(
        child_open.iter().any(|l| l.contains("7:use rossii")),
        "content renders when the child tool block is expanded: {child_open:#?}"
    );
}

#[tokio::test]
async fn preview_mock_goose_without_enrichment_keeps_default_title() {
    let transcript = run_mock(caps_without_enrichment(), BlockMode::Closed).await;
    let mut t = transcript.lock().unwrap();
    t.toggle_all_work(&["expand", "all"]);
    t.toggle_all_tools(&["group", "expand", "all"]);
    print_screen(
        "5. без toolCallLabelEnrichment: goose оставляет заголовок `shell · <команда…>`",
        &t,
    );
    let lines = screen(&t);
    assert!(
        lines.iter().any(|l| l.contains("shell · ")),
        "default goose title: {lines:#?}"
    );
    assert!(
        !lines
            .iter()
            .any(|l| l.contains("Find ToolCallBlock render tests")),
        "no LLM title without the capability: {lines:#?}"
    );
    // `_meta.goose.toolChainSummary` arrives only with enrichment; even when
    // it does arrive (see the enriched preview), rossii neither stores nor
    // renders it.
    assert!(
        !lines
            .iter()
            .any(|l| l.contains("Found the ToolCallBlock render tests"))
    );
}
