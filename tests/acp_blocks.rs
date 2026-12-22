//! Unit tests for the collapsible transcript blocks and tool-call payloads
//! (ports of `acp-thought-test.ts`, `acp-tool-call-block-test.ts`,
//! `acp-tools-group-test.ts`, `acp-working-group-test.ts`).

use rossii::acp::block_mode::BlockMode;
use rossii::acp::blocks::{
    STATUS_ICON, ThoughtAction, ThoughtBlock, ToolAction, ToolCallBlock, ToolsGroup, WorkingChild,
    WorkingGroup, parse_thought_command, parse_tool_command, status_icon, summarize_statuses,
};
use rossii::acp::tool_content::{
    live_output_from_meta, tool_call_payload, tool_content_text, tool_detail_from_raw_input,
};
use serde_json::json;

// ─── ThoughtBlock ───────────────────────────────────────────────────────────

fn streaming_thought(chunk: &str) -> ThoughtBlock {
    let mut block = ThoughtBlock::new(BlockMode::Live);
    block.append(chunk);
    block
}

fn finished_thought(chunk: &str) -> ThoughtBlock {
    let mut block = streaming_thought(chunk);
    block.set_finished();
    block
}

#[test]
fn thought_streaming_block_is_expanded_and_counts_chars() {
    let block = streaming_thought("first **thought**");
    assert!(block.is_expanded());
    assert_eq!(block.text(), "first **thought**");
    assert!(block.bar_label().contains("Thinking…"));
    assert!(block.bar_label().contains("click to collapse"));
    assert!(block.bar_label().contains("17 chars"));
}

#[test]
fn thought_append_accumulates_and_counts_code_points() {
    let mut block = ThoughtBlock::new(BlockMode::Closed);
    block.append("💭");
    block.append("ab");
    assert_eq!(block.char_count(), 3);
    block.append("hello");
    block.append(" world");
    assert_eq!(block.char_count(), 14);
}

#[test]
fn thought_collapses_on_finish_unless_user_toggled() {
    let block = finished_thought("some reasoning text");
    assert!(!block.is_expanded());
    assert!(block.bar_label().contains("Thought"));
    assert!(block.bar_label().contains("click to expand"));

    let mut manual = streaming_thought("reasoning");
    manual.toggle();
    assert!(!manual.is_expanded());
    manual.set_finished();
    assert!(!manual.is_expanded());

    let mut manual = streaming_thought("reasoning");
    manual.toggle();
    manual.toggle();
    manual.set_finished();
    assert!(manual.is_expanded());
}

#[test]
fn thought_modes_follow_block_mode() {
    // closed: never expands by itself.
    let mut block = ThoughtBlock::new(BlockMode::Closed);
    block.append("r");
    assert!(!block.is_expanded());
    block.set_finished();
    assert!(!block.is_expanded());

    // open: stays expanded.
    let mut block = ThoughtBlock::new(BlockMode::Open);
    block.append("r");
    assert!(block.is_expanded());
    block.set_finished();
    assert!(block.is_expanded());

    // open-without-tools: thoughts behave like open (stays expanded).
    let mut block = ThoughtBlock::new(BlockMode::OpenWithoutTools);
    block.append("r");
    assert!(block.is_expanded());
    block.set_finished();
    assert!(block.is_expanded());

    // done: hidden while streaming, revealed on finish.
    let mut block = ThoughtBlock::new(BlockMode::Done);
    block.append("r");
    assert!(!block.is_expanded());
    assert!(block.bar_label().contains("click to expand"));
    block.set_finished();
    assert!(block.is_expanded());

    // live: expanded while streaming, collapses on finish.
    let mut block = ThoughtBlock::new(BlockMode::Live);
    block.append("r");
    assert!(block.is_expanded());
    block.set_finished();
    assert!(!block.is_expanded());
}

#[test]
fn thought_manual_toggle_outranks_every_mode() {
    for mode in [
        BlockMode::Live,
        BlockMode::Open,
        BlockMode::OpenWithoutTools,
        BlockMode::Done,
        BlockMode::Closed,
    ] {
        let mut opened = ThoughtBlock::new(mode);
        opened.append("r");
        opened.set_expanded(false);
        opened.set_expanded(true);
        opened.set_finished();
        assert!(opened.is_expanded(), "{mode:?}: manual expand sticks");

        let mut closed = ThoughtBlock::new(mode);
        closed.append("r");
        closed.set_expanded(true);
        closed.set_expanded(false);
        closed.set_finished();
        assert!(!closed.is_expanded(), "{mode:?}: manual collapse sticks");
    }
}

#[test]
fn thought_hints_depend_on_mouse() {
    let mut block = ThoughtBlock::new(BlockMode::Closed);
    block.append("x");
    assert!(block.bar_label().contains("click to expand"));

    let mut no_mouse = ThoughtBlock::with_clickable(BlockMode::Closed, false);
    no_mouse.append("x");
    assert!(no_mouse.bar_label().contains("/think expand"));
    no_mouse.toggle();
    assert!(no_mouse.bar_label().contains("/think collapse"));
}

#[test]
fn thought_bar_uses_compact_char_counts() {
    let block = streaming_thought(&"a".repeat(500));
    assert!(block.bar_label().contains("500 chars"));
    let block = streaming_thought(&"a".repeat(1500));
    assert!(block.bar_label().contains("1.5k"));
    let block = streaming_thought(&"a".repeat(12000));
    assert!(block.bar_label().contains("12k"));
}

#[test]
fn parse_thought_command_words() {
    let bare = parse_thought_command(&[]).unwrap();
    assert_eq!(bare.action, ThoughtAction::Toggle);
    assert!(!bare.all);

    let all = parse_thought_command(&["all"]).unwrap();
    assert_eq!(all.action, ThoughtAction::Toggle);
    assert!(all.all);

    let expand = parse_thought_command(&["expand"]).unwrap();
    assert_eq!(expand.action, ThoughtAction::Expand);
    assert!(!expand.all);

    let collapse = parse_thought_command(&["Collapse", "ALL"]).unwrap();
    assert_eq!(collapse.action, ThoughtAction::Collapse);
    assert!(collapse.all);

    assert!(parse_thought_command(&["foo"]).is_none());
    assert!(parse_thought_command(&["all", "foo"]).is_none());
}

// ─── ToolCallBlock ──────────────────────────────────────────────────────────

fn streaming_tool(chunk: &str) -> ToolCallBlock {
    let mut block = ToolCallBlock::new(BlockMode::Live);
    block.set_title("test_tool");
    block.set_status("in_progress");
    block.append_content(chunk);
    block
}

#[test]
fn status_icons_map_known_statuses_and_fall_back() {
    assert_eq!(STATUS_ICON.pending, "⏳");
    assert_eq!(STATUS_ICON.in_progress, "🔄");
    assert_eq!(STATUS_ICON.completed, "✅");
    assert_eq!(STATUS_ICON.failed, "❌");
    assert_eq!(status_icon("bogus"), "🔨");

    let mut block = ToolCallBlock::new(BlockMode::Closed);
    block.set_title("x");
    block.set_status("bogus");
    assert_eq!(block.status_icon(), "🔨");
}

#[test]
fn tool_streaming_block_is_expanded_and_shows_title_and_chars() {
    let block = streaming_tool("abcdefghij");
    assert!(block.is_expanded());
    assert!(block.bar_label().contains("🔄"));
    assert!(block.bar_label().contains("test_tool"));
    assert!(block.bar_label().contains("10 chars"));
    assert!(block.bar_label().contains("click to collapse"));
}

#[test]
fn tool_append_accumulates_and_content_replaces() {
    let mut block = ToolCallBlock::new(BlockMode::Closed);
    block.set_title("tool");
    block.append_content("hello");
    block.append_content(" world");
    assert_eq!(block.char_count(), 11);
    assert_eq!(block.text(), "hello world");
    block.set_content("fresh");
    assert_eq!(block.char_count(), 5);
    assert_eq!(block.text(), "fresh");
    block.set_content("");
    assert_eq!(block.char_count(), 0);
}

#[test]
fn tool_collapses_on_finish_unless_user_toggled() {
    let mut block = streaming_tool("some output");
    block.set_status("completed");
    block.set_finished();
    assert!(!block.is_expanded());
    assert!(block.bar_label().contains("✅"));
    assert!(block.bar_label().contains("click to expand"));

    let mut manual = streaming_tool("output");
    manual.toggle();
    manual.set_status("completed");
    manual.set_finished();
    assert!(!manual.is_expanded());

    let mut manual = streaming_tool("output");
    manual.toggle();
    manual.toggle();
    manual.set_status("completed");
    manual.set_finished();
    assert!(manual.is_expanded());
}

#[test]
fn tool_modes_follow_block_mode() {
    for mode in [
        BlockMode::Live,
        BlockMode::Open,
        BlockMode::OpenWithoutTools,
        BlockMode::Done,
        BlockMode::Closed,
    ] {
        let mut block = ToolCallBlock::new(mode);
        block.set_title("test_tool");
        block.set_status("in_progress");
        block.append_content("output");
        let live = mode == BlockMode::Live || mode == BlockMode::Open;
        assert_eq!(block.is_expanded(), live, "{mode:?}: streaming state");
        block.set_status("completed");
        block.set_finished();
        let resting = mode == BlockMode::Open || mode == BlockMode::Done;
        assert_eq!(block.is_expanded(), resting, "{mode:?}: resting state");
    }

    // A manual expand still wins over the mode's collapsed leaf.
    let mut manual = ToolCallBlock::new(BlockMode::OpenWithoutTools);
    manual.set_title("test_tool");
    manual.set_status("completed");
    manual.set_expanded(true);
    manual.set_finished();
    assert!(manual.is_expanded(), "manual expand sticks");
}

#[test]
fn tool_hints_depend_on_mouse_and_detail_falls_back_to_title() {
    let mut block = ToolCallBlock::new(BlockMode::Closed);
    block.set_title("shell · printf hi");
    assert_eq!(block.tool_name(), "shell");
    assert_eq!(block.detail_text().as_deref(), Some("printf hi"));
    assert!(block.bar_label().contains("click to expand"));

    block.set_detail(Some("printf 'full command'"));
    assert_eq!(block.detail_text().as_deref(), Some("printf 'full command'"));
    // `None` leaves the title-derived detail alone.
    block.set_detail(None);
    assert_eq!(block.detail_text().as_deref(), Some("printf 'full command'"));

    let mut no_mouse = ToolCallBlock::with_clickable(BlockMode::Closed, false);
    no_mouse.set_title("shell");
    assert!(no_mouse.bar_label().contains("/tool expand"));
    no_mouse.toggle();
    assert!(no_mouse.bar_label().contains("/tool collapse"));
}

#[test]
fn parse_tool_command_words() {
    let bare = parse_tool_command(&[]).unwrap();
    assert_eq!(bare.action, ToolAction::Toggle);
    assert!(!bare.all);

    let expand = parse_tool_command(&["Expand", "ALL"]).unwrap();
    assert_eq!(expand.action, ToolAction::Expand);
    assert!(expand.all);

    let collapse = parse_tool_command(&["collapse"]).unwrap();
    assert_eq!(collapse.action, ToolAction::Collapse);
    assert!(!collapse.all);

    assert!(parse_tool_command(&["group"]).is_none());
}

// ─── ToolsGroup ─────────────────────────────────────────────────────────────

fn tool_block(title: &str, status: &str) -> ToolCallBlock {
    let mut block = ToolCallBlock::with_clickable(BlockMode::Closed, true);
    block.set_title(title);
    block.set_status(status);
    block
}

#[test]
fn summarize_statuses_follows_fixed_order() {
    assert_eq!(summarize_statuses(&[]), "");
    assert_eq!(
        summarize_statuses(&["pending", "completed", "failed", "completed", "in_progress"]),
        "✅ 2 · ❌ 1 · 🔄 1 · ⏳ 1"
    );
    assert_eq!(summarize_statuses(&["", "bogus", "failed"]), "❌ 1");
}

#[test]
fn tools_group_bar_counts_and_summarizes() {
    let mut group = ToolsGroup::new(BlockMode::Closed);
    group.add_child(tool_block("shell", "completed"));
    group.add_child(tool_block("shell", "failed"));
    group.add_child(tool_block("read", "pending"));
    assert_eq!(group.child_count(), 3);
    let bar = group.bar_label();
    assert!(bar.contains("▸ Tools · 3"), "{bar}");
    assert!(bar.contains("✅ 1"), "{bar}");
    assert!(bar.contains("❌ 1"), "{bar}");
    assert!(bar.contains("⏳ 1"), "{bar}");
    assert!(bar.contains("click to expand"), "{bar}");
}

#[test]
fn tools_group_expand_toggle_and_modes() {
    let mut group = ToolsGroup::with_clickable(BlockMode::Closed, false);
    group.add_child(tool_block("shell", "completed"));
    assert!(group.bar_label().contains("/tool group expand"));
    group.set_expanded(true);
    assert!(group.bar_label().contains("▾"));
    assert!(group.bar_label().contains("/tool group collapse"));
    group.set_expanded(false);

    for mode in [
        BlockMode::Live,
        BlockMode::Open,
        BlockMode::OpenWithoutTools,
        BlockMode::Done,
        BlockMode::Closed,
    ] {
        let mut group = ToolsGroup::new(mode);
        group.add_child(tool_block("shell", "in_progress"));
        group.set_finished();
        let resting =
            matches!(mode, BlockMode::Open | BlockMode::OpenWithoutTools | BlockMode::Done);
        assert_eq!(group.is_expanded(), resting, "{mode:?}: resting state");

        let mut manual = ToolsGroup::new(mode);
        manual.add_child(tool_block("shell", "in_progress"));
        manual.set_expanded(!resting);
        manual.set_finished();
        assert_eq!(manual.is_expanded(), !resting, "{mode:?}: manual wins");
    }
}

// ─── WorkingGroup ───────────────────────────────────────────────────────────

#[test]
fn working_group_bar_aggregates_thoughts_and_tools() {
    let mut work = WorkingGroup::new(BlockMode::Closed);

    let mut thought = ThoughtBlock::new(BlockMode::Closed);
    thought.append("some reasoning");
    work.add_child(WorkingChild::Thought(thought));

    let mut group = ToolsGroup::new(BlockMode::Closed);
    group.add_child(tool_block("shell", "completed"));
    group.add_child(tool_block("shell", "failed"));
    group.add_child(tool_block("shell", "completed"));
    work.add_child(WorkingChild::Tools(group));

    let mut thought2 = ThoughtBlock::new(BlockMode::Closed);
    thought2.append("more reasoning");
    work.add_child(WorkingChild::Thought(thought2));

    assert_eq!(work.child_count(), 3);
    assert_eq!(work.thought_chars(), 28);
    assert_eq!(work.tool_count(), 3);

    let bar = work.bar_label();
    assert!(bar.contains("▸ Working"), "{bar}");
    assert!(bar.contains("Thoughts: 28 chars"), "{bar}");
    assert!(bar.contains("Tools: ✅ 2 · ❌ 1"), "{bar}");
    assert!(bar.contains("click to expand"), "{bar}");
}

#[test]
fn working_group_parts_appear_only_when_children_exist() {
    let work = WorkingGroup::new(BlockMode::Closed);
    assert!(work.bar_label().contains("▾") || work.bar_label().contains("▸"));
    assert!(!work.bar_label().contains("Thoughts:"));
    assert!(!work.bar_label().contains("Tools:"));

    let mut thoughts_only = WorkingGroup::new(BlockMode::Closed);
    let mut thought = ThoughtBlock::new(BlockMode::Closed);
    thought.append("abc");
    thoughts_only.add_child(WorkingChild::Thought(thought));
    let bar = thoughts_only.bar_label();
    assert!(bar.contains("Thoughts: 3 chars"));
    assert!(!bar.contains("Tools:"));
}

#[test]
fn working_group_modes_and_manual_toggle() {
    let mut live = WorkingGroup::new(BlockMode::Live);
    assert!(live.is_expanded());
    live.set_finished();
    assert!(!live.is_expanded());

    let mut open = WorkingGroup::new(BlockMode::Open);
    open.set_finished();
    assert!(open.is_expanded());

    let mut open_without_tools = WorkingGroup::new(BlockMode::OpenWithoutTools);
    open_without_tools.set_finished();
    assert!(open_without_tools.is_expanded());

    let mut done = WorkingGroup::new(BlockMode::Done);
    assert!(!done.is_expanded());
    done.set_finished();
    assert!(done.is_expanded());

    let mut closed = WorkingGroup::new(BlockMode::Closed);
    closed.set_expanded(true);
    closed.set_finished();
    assert!(closed.is_expanded());
}

#[test]
fn working_group_key_hint_without_mouse() {
    let mut work = WorkingGroup::with_clickable(BlockMode::Closed, false);
    assert!(work.bar_label().contains("/work expand"));
    work.toggle();
    assert!(work.bar_label().contains("/work collapse"));
}

#[test]
fn working_group_exposes_children_for_commands() {
    let mut work = WorkingGroup::new(BlockMode::Open);
    let mut thought = ThoughtBlock::new(BlockMode::Open);
    thought.append("abc");
    work.add_child(WorkingChild::Thought(thought));

    let children = work.entries_mut();
    let mut toggled = 0;
    for child in children {
        if let WorkingChild::Thought(block) = child {
            block.set_expanded(false);
            toggled += 1;
        }
    }
    assert_eq!(toggled, 1);
    assert!(!work.entries()[0].as_thought().unwrap().is_expanded());
}

// ─── tool-call-content ──────────────────────────────────────────────────────

#[test]
fn detail_from_raw_input_prefers_command_and_falls_back() {
    assert_eq!(
        tool_detail_from_raw_input(Some(&json!({"command": "ls -la", "path": "/tmp"}))).as_deref(),
        Some("ls -la")
    );
    assert_eq!(
        tool_detail_from_raw_input(Some(&json!({"path": "/tmp/x"}))).as_deref(),
        Some("/tmp/x")
    );
    assert_eq!(
        tool_detail_from_raw_input(Some(&json!({"query": "cats"}))).as_deref(),
        Some("cats")
    );
    assert_eq!(
        tool_detail_from_raw_input(Some(&json!({"url": "https://x"}))).as_deref(),
        Some("https://x")
    );
    assert_eq!(
        tool_detail_from_raw_input(Some(&json!({"command": "", "path": "/tmp"}))).as_deref(),
        Some("/tmp")
    );
    assert_eq!(tool_detail_from_raw_input(Some(&json!({"command": "   "}))), None);
    assert_eq!(
        tool_detail_from_raw_input(Some(&json!({"command": {"a": 1}}))).as_deref(),
        Some("{\"a\":1}")
    );
    assert_eq!(tool_detail_from_raw_input(None), None);
    assert_eq!(tool_detail_from_raw_input(Some(&json!("str"))), None);
    assert_eq!(tool_detail_from_raw_input(Some(&json!({}))), None);
}

#[test]
fn content_text_unwraps_wrappers_and_labels_special_shapes() {
    assert_eq!(
        tool_content_text(&json!({"type": "content", "content": {"type": "text", "text": "hello"}})).as_deref(),
        Some("hello")
    );
    assert_eq!(
        tool_content_text(&json!({"type": "content", "content": {"type": "resource", "uri": "file:///x"}})).as_deref(),
        Some("📄 file:///x")
    );
    assert_eq!(
        tool_content_text(
            &json!({"type": "content", "content": {"type": "resource", "resource": {"uri": "file:///y"}}})
        )
        .as_deref(),
        Some("📄 file:///y")
    );
    assert_eq!(
        tool_content_text(&json!({"type": "content", "content": {"type": "image"}})).as_deref(),
        Some("🖼 image")
    );
    assert_eq!(
        tool_content_text(&json!({"type": "content", "content": {"type": "audio"}})).as_deref(),
        Some("🔊 audio")
    );
    assert_eq!(
        tool_content_text(&json!({"type": "diff", "path": "/tmp/a.ts", "newText": "line"})).as_deref(),
        Some("📝 /tmp/a.ts\nline")
    );
    assert_eq!(
        tool_content_text(&json!({"type": "diff", "path": "/tmp/a.ts"})).as_deref(),
        Some("📝 /tmp/a.ts")
    );
    assert_eq!(
        tool_content_text(&json!({"type": "terminal", "terminalId": "term_1"})).as_deref(),
        Some("🖥 term_1")
    );
    assert_eq!(tool_content_text(&json!({"type": "unknown"})), None);
}

#[test]
fn live_output_joins_chunks_and_ignores_other_notifications() {
    let meta = json!({
        "toolNotification": {
            "type": "live_output",
            "params": {"sequence": 3, "chunks": [{"output": "a\n"}, {"output": "b\n"}]}
        }
    });
    let live = live_output_from_meta(Some(&meta)).unwrap();
    assert_eq!(live.text, "a\nb\n");
    assert_eq!(live.sequence, Some(3));

    let meta = json!({"toolNotification": {"type": "live_output", "params": {"chunks": [{"output": "x"}]}}});
    let live = live_output_from_meta(Some(&meta)).unwrap();
    assert_eq!(live.text, "x");
    assert_eq!(live.sequence, None);

    assert!(live_output_from_meta(Some(&json!({"toolNotification": {"type": "progress"}}))).is_none());
    assert!(live_output_from_meta(Some(&json!({}))).is_none());
    assert!(live_output_from_meta(None).is_none());

    let meta = json!({"toolNotification": {"type": "live_output", "params": {"chunks": [{"output": ""}]}}});
    assert!(live_output_from_meta(Some(&meta)).is_none());
}

#[test]
fn tool_call_payload_replaces_and_appends() {
    let payload = tool_call_payload(&json!({
        "content": [{"type": "content", "content": {"type": "text", "text": "tick-1\ntick-2"}}]
    }));
    assert_eq!(payload.replace.as_deref(), Some("tick-1\ntick-2"));
    assert_eq!(payload.append, None);

    let payload = tool_call_payload(&json!({
        "content": [
            {"type": "content", "content": {"type": "text", "text": "one"}},
            {"type": "content", "content": {"type": "text", "text": "two"}}
        ]
    }));
    assert_eq!(payload.replace.as_deref(), Some("one\ntwo"));

    let payload = tool_call_payload(&json!({
        "_meta": {"toolNotification": {"type": "live_output", "params": {"chunks": [{"output": "tick-1\n"}]}}}
    }));
    assert_eq!(payload.replace, None);
    assert_eq!(payload.append.as_deref(), Some("tick-1\n"));

    let payload = tool_call_payload(&json!({
        "content": [{"type": "content", "content": {"type": "text", "text": "full"}}],
        "_meta": {"toolNotification": {"type": "live_output", "params": {"chunks": [{"output": "tail"}]}}}
    }));
    assert_eq!(payload.replace.as_deref(), Some("full"));
    assert_eq!(payload.append.as_deref(), Some("tail"));

    assert_eq!(tool_call_payload(&json!({})).replace, None);
    assert_eq!(tool_call_payload(&json!({"content": []})).replace, None);
    assert_eq!(
        tool_call_payload(&json!({"content": [{"type": "unknown"}]})).replace,
        None
    );
}
