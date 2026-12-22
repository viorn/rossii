//! Integration tests for the chat session layer (`src/tui/session.rs`):
//! wires `AcpClient` to `ChatApp` against a fake python ACP agent.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rossii::acp::block_mode::BlockMode;
use rossii::cli::StartupMode;
use rossii::acp::transcript::Entry;
use rossii::acp::{AcpClient, AcpClientOptions};
use rossii::tui::app::ChatApp;
use rossii::tui::session::ChatSession;
use serde_json::{Value, json};
use tempfile::TempDir;

const AGENT: &str = r#"
import sys, json, time

log = sys.argv[1]
def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

def record(msg):
    with open(log, "a") as f:
        f.write(json.dumps(msg) + "\n")

def text_of(msg):
    parts = []
    for item in msg.get("params", {}).get("prompt", []):
        if item.get("type") == "text":
            parts.append(item.get("text", ""))
    return "".join(parts)

pending_prompt = None
permission_prompt = None
session_counter = 0
config_options = [
    {"id": "provider", "name": "Provider", "currentValue": "openai", "options": [
        {"value": "openai", "name": "OpenAI"},
        {"value": "anthropic", "name": "Anthropic"},
        {"value": "nomodel", "name": "No Model"},
    ]},
    {"id": "model", "name": "Model", "currentValue": "gpt-5", "options": [
        {"value": "gpt-5", "name": "GPT-5"},
        {"value": "deepseek-v4-flash", "name": "DeepSeek Flash"},
    ]},
    {"id": "thinking_effort", "name": "Thinking effort", "currentValue": "off", "options": [
        {"value": "off", "name": "Off"},
        {"value": "high", "name": "High"},
    ]},
]
for line in sys.stdin:
    msg = json.loads(line)
    record(msg)
    method = msg.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {
            "protocolVersion": 1,
            "agentCapabilities": {"loadSession": True},
        }})
    elif method == "session/new":
        session_counter += 1
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {
            "sessionId": "s" + str(session_counter),
            "configOptions": config_options,
        }})
    elif method == "session/fork":
        session_counter += 1
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {
            "sessionId": "s" + str(session_counter),
            "configOptions": config_options,
        }})
    elif method == "session/load":
        sid = msg["params"]["sessionId"]
        if sid == "s-old":
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": sid,
                "update": {"sessionUpdate": "user_message_chunk", "messageId": "old-u",
                           "content": {"type": "text", "text": "replayed question"}},
            }})
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": sid,
                "update": {"sessionUpdate": "agent_message_chunk", "messageId": "old-a",
                           "content": {"type": "text", "text": "replayed answer"}},
            }})
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {
            "sessionId": sid,
            "configOptions": config_options,
        }})
    elif method == "_goose/unstable/session/conversation/truncate":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {}})
    elif method == "_goose/unstable/session/rename":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {}})
    elif method == "_goose/unstable/session/system-prompt/set":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {}})
    elif method == "_goose/unstable/session/extensions/list":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"extensions": []}})
    elif method in ("_goose/unstable/session/extensions/add", "_goose/unstable/session/extensions/remove"):
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {}})
    elif method == "session/set_config_option":
        cid = msg["params"]["configId"]
        val = msg["params"]["value"]
        for option in config_options:
            if option["id"] == cid:
                option["currentValue"] = val
        if cid == "provider" and val == "nomodel":
            for option in config_options:
                if option["id"] == "model":
                    option["options"] = []
                    option["currentValue"] = ""
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"configOptions": config_options}})
    elif method == "session/prompt":
        text = text_of(msg)
        if "die" in text:
            sys.stderr.write("agent is dying\n")
            sys.stderr.flush()
            time.sleep(0.05)
            sys.exit(1)
        elif "fail" in text:
            send({"jsonrpc": "2.0", "id": msg["id"], "error": {"code": -32000, "message": "boom"}})
        elif "announce" in text:
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": "s1",
                "update": {
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": [
                        {"name": "compact", "description": "Compact the conversation"},
                        {"name": "clear", "description": "Clear the conversation"},
                    ],
                },
            }})
            send({"jsonrpc": "2.0", "id": msg["id"], "result": {"stopReason": "end_turn"}})
        elif "slowsteer" in text:
            pending_prompt = msg["id"]
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": "s1",
                "update": {"sessionUpdate": "session_info_update", "_meta": {"goose": {"activeRunId": "run-2"}}},
            }})
        elif "steerable-wait" in text:
            pending_prompt = msg["id"]
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": "s1",
                "update": {"sessionUpdate": "session_info_update", "_meta": {"goose": {"activeRunId": "run-3"}}},
            }})
        elif "steerable" in text:
            pending_prompt = msg["id"]
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": "s1",
                "update": {"sessionUpdate": "session_info_update", "_meta": {"goose": {"activeRunId": "run-1"}}},
            }})
        elif "slow" in text:
            pending_prompt = msg["id"]
        elif "tool" in text:
            permission_prompt = msg["id"]
            send({"jsonrpc": "2.0", "id": 900, "method": "session/request_permission", "params": {
                "sessionId": "s1",
                "toolCall": {"title": "Run ls", "toolCallId": "t1"},
                "options": [
                    {"optionId": "allow", "name": "Allow"},
                    {"optionId": "deny", "name": "Deny"},
                ],
            }})
        else:
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": "s1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "messageId": "m1",
                    "content": {"type": "text", "text": "Hi there"},
                },
            }})
            send({"jsonrpc": "2.0", "id": msg["id"], "result": {"stopReason": "end_turn"}})
    elif method == "_goose/unstable/session/steer":
        expected = msg["params"].get("expectedRunId")
        if expected == "run-2":
            send({"jsonrpc": "2.0", "id": msg["id"], "error": {"code": -32601, "message": "Method not found"}})
        else:
            send({"jsonrpc": "2.0", "id": msg["id"], "result": {"runId": expected, "messageId": "steer-1"}})
            if expected == "run-1":
                send({"jsonrpc": "2.0", "method": "session/update", "params": {
                    "sessionId": "s1",
                    "update": {"sessionUpdate": "session_info_update", "_meta": {"goose": {"queuedSteer": {"messageId": "steer-1"}}}},
                }})
                steer_text = "".join(item.get("text", "") for item in msg["params"].get("prompt", []))
                send({"jsonrpc": "2.0", "method": "session/update", "params": {
                    "sessionId": "s1",
                    "update": {
                        "sessionUpdate": "user_message_chunk",
                        "messageId": "steer-1",
                        "content": {"type": "text", "text": steer_text},
                        "_meta": {"goose": {"steer": True, "messageId": "steer-1"}},
                    },
                }})
    elif method == "session/cancel":
        if pending_prompt is not None:
            send({"jsonrpc": "2.0", "id": pending_prompt, "result": {"stopReason": "cancelled"}})
            pending_prompt = None
    elif method is None and msg.get("id") == 900 and permission_prompt is not None:
        outcome = msg.get("result", {}).get("outcome", {})
        label = outcome.get("optionId") or outcome.get("outcome") or "unknown"
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "messageId": "m1",
                "content": {"type": "text", "text": "done: " + str(label)},
            },
        }})
        send({"jsonrpc": "2.0", "id": permission_prompt, "result": {"stopReason": "end_turn"}})
        permission_prompt = None
"#;

fn spawn_agent() -> (TempDir, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("agent.py");
    let log_path = dir.path().join("requests.log");
    std::fs::write(&script_path, AGENT).unwrap();
    (
        dir,
        script_path.to_string_lossy().into_owned(),
        log_path.to_string_lossy().into_owned(),
    )
}

fn options(path: &str, log: &str) -> AcpClientOptions {
    AcpClientOptions {
        bin: "python3".into(),
        args: vec!["-u".into(), path.into(), log.into()],
        on_stderr: Some(Arc::new(|line| eprintln!("[agent stderr] {line}"))),
        ..Default::default()
    }
}

fn read_log(path: &str) -> Vec<Value> {
    let Ok(content) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    content
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

#[tokio::test]
async fn connect_and_prompt_stream_updates_into_transcript() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = ChatSession::new(client.clone(), app.clone());

    session.connect("/tmp/work").await.unwrap();
    assert_eq!(session.session_id().as_deref(), Some("s1"));
    {
        let a = app.lock().unwrap();
        assert!(a.status_text().contains("openai/gpt-5"), "{}", a.status_text());
    }

    session.submit("hello").await;
    {
        let a = app.lock().unwrap();
        let entries = a.transcript().entries();
        assert!(
            entries
                .iter()
                .any(|entry| matches!(entry, Entry::UserLine { text } if text == "hello")),
            "{entries:?}"
        );
        assert!(
            entries
                .iter()
                .any(|entry| matches!(entry, Entry::Answer(answer) if answer.text == "Hi there")),
            "{entries:?}"
        );
        assert!(!a.transcript().is_busy());
    }

    let log = read_log(&log);
    let init = log.iter().find(|m| m["method"] == "initialize").unwrap();
    assert_eq!(init["params"]["clientCapabilities"]["fs"]["readTextFile"], true);
    assert_eq!(init["params"]["clientCapabilities"]["fs"]["writeTextFile"], true);
    assert_eq!(
        init["params"]["clientCapabilities"]["_meta"]["goose"]["customNotifications"],
        true
    );
    assert_eq!(
        init["params"]["clientCapabilities"]["_meta"]["goose"]["toolCallLabelEnrichment"],
        true,
        "goose only sends LLM tool titles / toolChainSummary when the client asks for it"
    );
    let new_session = log.iter().find(|m| m["method"] == "session/new").unwrap();
    assert_eq!(new_session["params"]["cwd"], "/tmp/work");
    assert_eq!(new_session["params"]["mcpServers"], json!([]));
    assert_eq!(new_session["params"]["_meta"]["client"], "rossii");
    let prompt = log.iter().find(|m| m["method"] == "session/prompt").unwrap();
    assert_eq!(prompt["params"]["sessionId"], "s1");
    assert_eq!(prompt["params"]["prompt"][0]["type"], "text");
    assert_eq!(prompt["params"]["prompt"][0]["text"], "hello");

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn help_is_local_and_unknown_slash_command_goes_to_agent() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = ChatSession::new(client.clone(), app.clone());
    session.connect("/tmp/work").await.unwrap();

    session.submit("/help").await;
    {
        let a = app.lock().unwrap();
        let notices: Vec<&String> = a
            .transcript()
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                Entry::Notice(text) => Some(text),
                _ => None,
            })
            .collect();
        assert!(
            notices
                .iter()
                .any(|text| text.contains("The chat:") && text.contains("/config")),
            "{notices:?}"
        );
        assert!(
            notices
                .iter()
                .any(|text| text.contains("goose also has its own commands")),
            "{notices:?}"
        );
    }
    assert!(!read_log(&log).iter().any(|m| m["method"] == "session/prompt"));

    session.submit("/compact").await;
    let log = read_log(&log);
    assert!(
        log.iter()
            .any(|m| m["method"] == "session/prompt" && m["params"]["prompt"][0]["text"] == "/compact"),
        "{log:?}"
    );

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn available_commands_extend_composer_completion() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = ChatSession::new(client.clone(), app.clone());
    session.connect("/tmp/work").await.unwrap();

    session.submit("announce").await;
    for _ in 0..100 {
        if !app.lock().unwrap().transcript().goose_commands().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    {
        let mut a = app.lock().unwrap();
        assert!(
            !a.transcript().goose_commands().is_empty(),
            "goose announced no commands"
        );
        for ch in "/com".chars() {
            a.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        let menu = a.menu().expect("completion menu open");
        let values: Vec<&str> = menu.items.iter().map(|i| i.value.as_str()).collect();
        assert!(values.contains(&"compact"), "{values:?}");
    }

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn cancel_marks_turn_cancelling_and_finishes_it() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(ChatSession::new(client.clone(), app.clone()));
    session.connect("/tmp/work").await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("slow prompt").await }
    });

    for _ in 0..100 {
        if read_log(&log).iter().any(|m| m["method"] == "session/prompt") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    {
        let a = app.lock().unwrap();
        assert!(a.transcript().is_busy());
        let loader = a.loader_text().unwrap_or_default();
        assert!(loader.contains("thinking") || loader.contains("answering"), "{loader}");
    }

    session.cancel().await;
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("turn should finish after cancel")
        .unwrap();

    {
        let a = app.lock().unwrap();
        assert!(!a.transcript().is_busy());
        assert!(a.loader_text().is_none());
    }
    let log = read_log(&log);
    assert!(
        log.iter().any(|m| m["method"] == "session/cancel"),
        "session/cancel notification expected: {log:?}"
    );

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn prompt_error_is_shown_as_notice_and_turn_ends() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = ChatSession::new(client.clone(), app.clone());
    session.connect("/tmp/work").await.unwrap();

    session.submit("please fail").await;
    let a = app.lock().unwrap();
    assert!(!a.transcript().is_busy());
    assert!(
        a.transcript()
            .entries()
            .iter()
            .any(|entry| matches!(entry, Entry::Notice(text) if text.contains("boom"))),
        "{:?}",
        a.transcript().entries()
    );

    client.stop(Duration::from_millis(200)).await;
}

fn key(code: crossterm::event::KeyCode) -> crossterm::event::KeyEvent {
    crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE)
}

async fn wait_permission(app: &Arc<Mutex<ChatApp>>) {
    for _ in 0..100 {
        if app.lock().unwrap().permission_prompt().is_some() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("permission prompt did not appear");
}

#[tokio::test]
async fn permission_request_is_shown_and_selected_option_is_sent() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(ChatSession::new(client.clone(), app.clone()));
    session.connect("/tmp/work").await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("tool call").await }
    });
    wait_permission(&app).await;
    {
        let a = app.lock().unwrap();
        let prompt = a.permission_prompt().unwrap();
        assert_eq!(prompt.title, "Run ls");
        assert_eq!(prompt.options[1].option_id, "deny");
    }
    let action = {
        let mut a = app.lock().unwrap();
        a.handle_key(key(crossterm::event::KeyCode::Enter))
    };
    assert_eq!(
        action,
        rossii::tui::app::AppAction::Permission(Some("allow".into()))
    );
    session.answer_permission(Some("allow".into()));

    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("turn finishes after permission")
        .unwrap();

    {
        let a = app.lock().unwrap();
        assert!(a.permission_prompt().is_none());
        assert!(
            a.transcript()
                .entries()
                .iter()
                .any(|entry| matches!(entry, Entry::Answer(answer) if answer.text == "done: allow")),
            "{:?}",
            a.transcript().entries()
        );
    }
    let log = read_log(&log);
    let response = log.iter().find(|m| m["id"] == 900).expect("permission response");
    assert_eq!(response["result"]["outcome"]["outcome"], "selected");
    assert_eq!(response["result"]["outcome"]["optionId"], "allow");

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn permission_esc_sends_cancelled_outcome() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(ChatSession::new(client.clone(), app.clone()));
    session.connect("/tmp/work").await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("tool call").await }
    });
    wait_permission(&app).await;
    let action = {
        let mut a = app.lock().unwrap();
        a.handle_key(key(crossterm::event::KeyCode::Esc))
    };
    assert_eq!(action, rossii::tui::app::AppAction::Permission(None));
    session.answer_permission(None);

    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("turn finishes after cancel")
        .unwrap();
    let log = read_log(&log);
    let response = log.iter().find(|m| m["id"] == 900).expect("permission response");
    assert_eq!(response["result"]["outcome"]["outcome"], "cancelled");

    client.stop(Duration::from_millis(200)).await;
}

fn notice_texts(app: &Arc<Mutex<ChatApp>>) -> Vec<String> {
    app.lock()
        .unwrap()
        .transcript()
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::Notice(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn model_provider_and_effort_commands_change_session_config() {
    let (_dir, path, log) = spawn_agent();
    let projects = tempfile::tempdir().unwrap();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(projects.path().to_path_buf()),
    );
    session.connect("/tmp/work").await.unwrap();

    session.submit("/model gpt-6").await;
    assert!(
        app.lock().unwrap().status_text().contains("openai/gpt-6"),
        "{}",
        app.lock().unwrap().status_text()
    );
    assert!(
        notice_texts(&app)
            .iter()
            .any(|text| text == "⚙ Model changed to gpt-6"),
        "{:?}",
        notice_texts(&app)
    );

    session.submit("/provider anthropic").await;
    assert!(
        app.lock().unwrap().status_text().contains("anthropic/gpt-5"),
        "{}",
        app.lock().unwrap().status_text()
    );
    assert!(
        notice_texts(&app)
            .iter()
            .any(|text| text == "⚙ Provider changed to anthropic, model: gpt-5"),
        "{:?}",
        notice_texts(&app)
    );

    session.submit("/effort high").await;
    assert!(
        notice_texts(&app)
            .iter()
            .any(|text| text == "⚙ Thinking effort changed to high"),
        "{:?}",
        notice_texts(&app)
    );

    let logged = read_log(&log);
    let sets: Vec<(String, String)> = logged
        .iter()
        .filter(|m| m["method"] == "session/set_config_option")
        .map(|m| {
            (
                m["params"]["configId"].as_str().unwrap().to_string(),
                m["params"]["value"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        sets,
        vec![
            ("model".into(), "gpt-6".into()),
            ("provider".into(), "anthropic".into()),
            ("model".into(), "gpt-5".into()),
            ("thinking_effort".into(), "high".into()),
        ]
    );

    // `/model` without an argument opens the model menu instead of leaking to goose.
    let menu_task = tokio::spawn({
        let session = Arc::clone(&session);
        async move { session.submit("/model").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        assert_eq!(a.choice_menu().unwrap().title(), "Select Model");
    }
    session.answer_choice(None);
    tokio::time::timeout(Duration::from_secs(3), menu_task)
        .await
        .expect("menu submit returns")
        .unwrap();
    assert!(!read_log(&log).iter().any(|m| m["method"] == "session/prompt"));

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn provider_change_without_models_opens_model_picker() {
    let (_dir, path, log) = spawn_agent();
    let projects = tempfile::tempdir().unwrap();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(projects.path().to_path_buf()),
    );
    session.connect("/tmp/work").await.unwrap();

    session.submit("/model gpt-6").await;
    let submitter = tokio::spawn({
        let session = Arc::clone(&session);
        async move { session.submit("/provider nomodel").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        let menu = a.choice_menu().unwrap();
        assert_eq!(menu.title(), "Select Model");
        let items = menu.matching();
        assert!(items.iter().any(|item| item.value == "!fetch"));
        assert!(items.iter().any(|item| item.value == "cancel"));
    }
    assert_eq!(app.lock().unwrap().provider(), "nomodel");
    assert!(
        notice_texts(&app)
            .iter()
            .any(|text| text == "⚙ Provider changed to nomodel"),
        "{:?}",
        notice_texts(&app)
    );

    session.answer_choice(None);
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("picker closes on Esc")
        .unwrap();
    assert_eq!(app.lock().unwrap().provider(), "nomodel");
    assert!(
        !notice_texts(&app)
            .iter()
            .any(|text| text.contains("model: gpt-6")),
        "{:?}",
        notice_texts(&app)
    );
    assert_eq!(app.lock().unwrap().model(), "");
    assert!(
        app.lock().unwrap().status_text().starts_with("nomodel/"),
        "{}",
        app.lock().unwrap().status_text()
    );

    let logged = read_log(&log);
    let sets: Vec<(String, String)> = logged
        .iter()
        .filter(|m| m["method"] == "session/set_config_option")
        .map(|m| {
            (
                m["params"]["configId"].as_str().unwrap().to_string(),
                m["params"]["value"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        sets,
        vec![
            ("model".into(), "gpt-6".into()),
            ("provider".into(), "nomodel".into()),
        ]
    );

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn timeout_command_shows_and_saves_project_timeouts() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let cwd = work.path().to_string_lossy().into_owned();
    app.lock().unwrap().set_cwd(&cwd);
    let session = ChatSession::new(client.clone(), app.clone())
        .with_projects_dir(projects.path().to_path_buf());
    session.connect(&cwd).await.unwrap();

    session.submit("/timeout").await;
    let texts = notice_texts(&app);
    assert!(
        texts.iter().any(|text| text.starts_with("idle     ") && text.ends_with("(default)")),
        "{texts:?}"
    );
    assert!(texts.iter().any(|text| text.starts_with("tool     ")), "{texts:?}");
    assert!(texts.iter().any(|text| text.starts_with("hard cap ")), "{texts:?}");
    assert!(texts.iter().any(|text| text.contains("/timeout 30m")), "{texts:?}");

    session.submit("/timeout 30m").await;
    let texts = notice_texts(&app);
    assert!(
        texts
            .iter()
            .any(|text| text == "⚙ idle timeout → 30m (saved for this project)"),
        "{texts:?}"
    );
    let meta_path = rossii::project::project_meta_path(projects.path(), work.path());
    assert_eq!(
        rossii::project::read_project_timeouts(&meta_path).idle_ms,
        Some(1_800_000)
    );

    session.submit("/timeout").await;
    assert!(
        notice_texts(&app)
            .iter()
            .any(|text| text == "idle     30m (project)"),
        "{:?}",
        notice_texts(&app)
    );

    session.submit("/timeout reset idle").await;
    assert!(
        notice_texts(&app)
            .iter()
            .any(|text| text == "⚙ idle timeout → 5m (default) — project value cleared"),
        "{:?}",
        notice_texts(&app)
    );

    session.submit("/timeout tool off").await;
    assert!(
        notice_texts(&app)
            .iter()
            .any(|text| text == "⚙ tool timeout → off (saved for this project)"),
        "{:?}",
        notice_texts(&app)
    );

    assert!(!read_log(&log).iter().any(|m| m["method"] == "session/prompt"));

    client.stop(Duration::from_millis(200)).await;
}

fn has_notice(app: &Arc<Mutex<ChatApp>>, fragment: &str) -> bool {
    notice_texts(app).iter().any(|text| text.contains(fragment))
}

async fn wait_for<F: Fn() -> bool>(condition: F) {
    for _ in 0..100 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("condition not reached in time");
}

async fn wait_for_entries<F: Fn(&[Entry]) -> bool>(
    app: &Arc<Mutex<ChatApp>>,
    condition: F,
) -> bool {
    for _ in 0..100 {
        if condition(app.lock().unwrap().transcript().entries()) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

#[tokio::test]
async fn steer_during_active_turn_uses_steer_method_and_removes_provisional_line() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(ChatSession::new(client.clone(), app.clone()));
    session.connect("/tmp/work").await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("steerable prompt").await }
    });
    wait_for(|| {
        let a = app.lock().unwrap();
        a.transcript().is_busy() && a.transcript().active_run_id() == Some("run-1")
    })
    .await;

    session.submit("extra context").await;
    wait_for(|| {
        app.lock()
            .unwrap()
            .transcript()
            .entries()
            .iter()
            .any(|entry| matches!(entry, Entry::UserLine { text } if text == "extra context"))
    })
    .await;
    {
        let a = app.lock().unwrap();
        assert!(
            !a.transcript()
                .entries()
                .iter()
                .any(|entry| matches!(entry, Entry::Steer { .. })),
            "provisional steer line must be removed on delivery: {:?}",
            a.transcript().entries()
        );
        assert!(a.transcript().is_busy());
    }

    session.cancel().await;
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("turn should finish")
        .unwrap();

    let log = read_log(&log);
    let steer = log
        .iter()
        .find(|m| m["method"] == "_goose/unstable/session/steer")
        .expect("steer request");
    assert_eq!(steer["params"]["sessionId"], "s1");
    assert_eq!(steer["params"]["expectedRunId"], "run-1");
    assert_eq!(steer["params"]["prompt"][0]["type"], "text");
    assert_eq!(steer["params"]["prompt"][0]["text"], "extra context");

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn prompt_while_busy_without_run_id_is_queued_and_runs_after_turn() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(ChatSession::new(client.clone(), app.clone()));
    session.connect("/tmp/work").await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("slow").await }
    });
    wait_for(|| app.lock().unwrap().transcript().is_busy()).await;

    session.submit("follow up").await;
    assert!(
        has_notice(&app, "⧗ queued for after this turn: follow up"),
        "{:?}",
        notice_texts(&app)
    );

    session.cancel().await;
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("turn and queued prompt should finish")
        .unwrap();

    {
        let a = app.lock().unwrap();
        assert!(!a.transcript().is_busy());
        assert!(
            a.transcript()
                .entries()
                .iter()
                .any(|entry| matches!(entry, Entry::Answer(answer) if answer.text == "Hi there")),
            "{:?}",
            a.transcript().entries()
        );
    }
    let log = read_log(&log);
    let prompts: Vec<String> = log
        .iter()
        .filter(|m| m["method"] == "session/prompt")
        .map(|m| m["params"]["prompt"][0]["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(prompts, vec!["slow".to_string(), "follow up".to_string()]);

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn steer_unsupported_is_noted_and_text_is_queued() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(ChatSession::new(client.clone(), app.clone()));
    session.connect("/tmp/work").await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("slowsteer").await }
    });
    wait_for(|| {
        let a = app.lock().unwrap();
        a.transcript().is_busy() && a.transcript().active_run_id() == Some("run-2")
    })
    .await;

    session.submit("retry text").await;
    assert!(
        has_notice(&app, "This goose cannot steer a running turn"),
        "{:?}",
        notice_texts(&app)
    );
    assert!(
        has_notice(&app, "⧗ queued for after this turn: retry text"),
        "{:?}",
        notice_texts(&app)
    );
    {
        let a = app.lock().unwrap();
        assert!(!a.transcript().steer_supported());
        assert!(
            !a.transcript()
                .entries()
                .iter()
                .any(|entry| matches!(entry, Entry::Steer { .. }))
        );
    }

    session.cancel().await;
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("queued retry should run after cancel")
        .unwrap();

    {
        let a = app.lock().unwrap();
        assert!(!a.transcript().is_busy());
        assert!(
            a.transcript()
                .entries()
                .iter()
                .any(|entry| matches!(entry, Entry::Answer(answer) if answer.text == "Hi there")),
            "{:?}",
            a.transcript().entries()
        );
    }
    let log = read_log(&log);
    let prompts: Vec<String> = log
        .iter()
        .filter(|m| m["method"] == "session/prompt")
        .map(|m| m["params"]["prompt"][0]["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        prompts,
        vec!["slowsteer".to_string(), "retry text".to_string()]
    );

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn pending_steer_abandoned_at_turn_end_restores_draft() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(ChatSession::new(client.clone(), app.clone()));
    session.connect("/tmp/work").await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("steerable-wait").await }
    });
    wait_for(|| {
        let a = app.lock().unwrap();
        a.transcript().is_busy() && a.transcript().active_run_id() == Some("run-3")
    })
    .await;

    session.submit("lost context").await;
    {
        let a = app.lock().unwrap();
        assert!(
            a.transcript()
                .entries()
                .iter()
                .any(|entry| matches!(entry, Entry::Steer { text, .. } if text == "lost context")),
            "{:?}",
            a.transcript().entries()
        );
    }

    session.cancel().await;
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("turn should finish")
        .unwrap();

    {
        let a = app.lock().unwrap();
        assert!(!a.transcript().is_busy());
        assert_eq!(a.composer().text(), "lost context");
        assert!(
            !a.transcript()
                .entries()
                .iter()
                .any(|entry| matches!(entry, Entry::Steer { .. }))
        );
    }
    assert!(
        has_notice(&app, "steer not delivered (the turn ended)"),
        "{:?}",
        notice_texts(&app)
    );
    assert!(
        has_notice(&app, "the text is back in the composer"),
        "{:?}",
        notice_texts(&app)
    );

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn session_rename_fork_and_new_commands() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(ChatSession::new(client.clone(), app.clone()));
    session.connect("/tmp/work").await.unwrap();
    assert_eq!(session.session_id().as_deref(), Some("s1"));

    session.submit("hello").await;
    session.submit("/session rename My title").await;
    assert!(
        has_notice(&app, "⚙ Session renamed to \"My title\""),
        "{:?}",
        notice_texts(&app)
    );
    assert!(
        app.lock().unwrap().header_text().contains("· My title"),
        "{}",
        app.lock().unwrap().header_text()
    );

    session.submit("/rename Other").await;
    assert!(app.lock().unwrap().header_text().contains("· Other"));
    session.submit("/session rename").await;
    assert!(
        notice_texts(&app)
            .iter()
            .any(|text| text.contains("new session title")),
        "{:?}",
        notice_texts(&app)
    );

    session.submit("/fork").await;
    assert_eq!(session.session_id().as_deref(), Some("s2"));
    assert!(
        has_notice(&app, "─── Forked into a new session: Other (fork) (s2) ───"),
        "{:?}",
        notice_texts(&app)
    );
    assert!(
        app.lock().unwrap().header_text().contains("· Other (fork)"),
        "{}",
        app.lock().unwrap().header_text()
    );
    // Fork keeps the conversation.
    assert!(
        app.lock()
            .unwrap()
            .transcript()
            .entries()
            .iter()
            .any(|entry| matches!(entry, Entry::Answer(answer) if answer.text == "Hi there")),
        "{:?}",
        app.lock().unwrap().transcript().entries()
    );

    session.submit("/session new").await;
    assert_eq!(session.session_id().as_deref(), Some("s3"));
    {
        let a = app.lock().unwrap();
        assert_eq!(a.transcript().entries().len(), 1, "{:?}", a.transcript().entries());
        assert!(
            matches!(&a.transcript().entries()[0], Entry::Notice(text) if text == "─── New session started: s3 ───"),
            "{:?}",
            a.transcript().entries()
        );
        assert!(a.status_text().contains("openai/gpt-5"), "{}", a.status_text());
        assert!(a.header_text().contains("· New Chat"), "{}", a.header_text());
        assert!(!a.transcript().is_busy());
    }

    let logged = read_log(&log);
    let renames: Vec<(String, String)> = logged
        .iter()
        .filter(|m| m["method"] == "_goose/unstable/session/rename")
        .map(|m| {
            (
                m["params"]["sessionId"].as_str().unwrap().to_string(),
                m["params"]["title"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        renames,
        vec![
            ("s1".to_string(), "My title".to_string()),
            ("s1".to_string(), "Other".to_string()),
            ("s2".to_string(), "Other (fork)".to_string()),
        ]
    );
    let fork = logged
        .iter()
        .find(|m| m["method"] == "session/fork")
        .expect("fork request");
    assert_eq!(fork["params"]["sessionId"], "s1");
    assert_eq!(fork["params"]["cwd"], "/tmp/work");
    assert_eq!(fork["params"]["mcpServers"], json!([]));
    let new_requests: Vec<&Value> = logged
        .iter()
        .filter(|m| m["method"] == "session/new")
        .collect();
    assert_eq!(new_requests.len(), 2);
    assert_eq!(new_requests[1]["params"]["_meta"]["sessionTitle"], "New Chat");
    assert_eq!(new_requests[1]["params"]["cwd"], "/tmp/work");
    // Provider/model re-applied on the fresh session.
    assert!(
        logged.iter().any(|m| m["method"] == "session/set_config_option"
            && m["params"]["sessionId"] == "s3"
            && m["params"]["configId"] == "model"
            && m["params"]["value"] == "gpt-5"),
        "{logged:?}"
    );

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn session_new_and_fork_refuse_while_busy() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(ChatSession::new(client.clone(), app.clone()));
    session.connect("/tmp/work").await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("slow").await }
    });
    wait_for(|| app.lock().unwrap().transcript().is_busy()).await;

    session.submit("/session new").await;
    assert!(
        has_notice(&app, "⚠ Cannot start a new session while a turn is in progress."),
        "{:?}",
        notice_texts(&app)
    );
    session.submit("/fork").await;
    assert!(
        has_notice(&app, "⚠ Cannot fork while a turn is in progress."),
        "{:?}",
        notice_texts(&app)
    );
    assert_eq!(session.session_id().as_deref(), Some("s1"));

    session.cancel().await;
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("turn should finish")
        .unwrap();
    client.stop(Duration::from_millis(200)).await;
}


fn type_chars(app: &Arc<Mutex<ChatApp>>, text: &str) {
    let mut a = app.lock().unwrap();
    for ch in text.chars() {
        a.handle_key(key(crossterm::event::KeyCode::Char(ch)));
    }
}

#[tokio::test]
async fn model_menu_filters_and_persists_selection() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let cwd = work.path().to_string_lossy().into_owned();
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(projects.path().to_path_buf()),
    );
    session.connect(&cwd).await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/model").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        let menu = a.choice_menu().unwrap();
        assert_eq!(menu.title(), "Select Model");
        let items = menu.matching();
        assert!(
            items.iter().any(|item| item.value == "gpt-5"
                && item.label.starts_with('✦')
                && item.description.as_deref() == Some("current")),
            "{items:?}"
        );
        assert!(items.iter().any(|item| item.value == "deepseek-v4-flash"), "{items:?}");
        assert!(items.iter().any(|item| item.value == "!fetch"), "{items:?}");
        assert!(items.iter().any(|item| item.value == "cancel"), "{items:?}");
    }
    type_chars(&app, "fla");
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.filter() == "fla" && menu.matching().len() == 1)
            .unwrap_or(false)
    })
    .await;
    {
        let mut a = app.lock().unwrap();
        assert_eq!(
            a.handle_key(key(crossterm::event::KeyCode::Enter)),
            rossii::tui::app::AppAction::Choice(Some("deepseek-v4-flash".into()))
        );
    }
    session.answer_choice(Some("deepseek-v4-flash".into()));
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("menu selection applies")
        .unwrap();

    {
        let a = app.lock().unwrap();
        assert!(a.status_text().contains("openai/deepseek-v4-flash"), "{}", a.status_text());
    }
    let logged = read_log(&log);
    assert!(
        logged.iter().any(|m| m["method"] == "session/set_config_option"
            && m["params"]["configId"] == "model"
            && m["params"]["value"] == "deepseek-v4-flash"),
        "{logged:?}"
    );
    let meta_path = rossii::project::project_meta_path(projects.path(), work.path());
    let meta = rossii::project::read_project_meta(&meta_path).expect("project meta saved");
    assert_eq!(
        meta.model_history.get("openai").map(|list| list[0].as_str()),
        Some("deepseek-v4-flash")
    );
    assert_eq!(meta.provider_history.first().map(String::as_str), Some("openai"));

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn config_menu_routes_to_provider_and_effort_menus() {
    let projects = tempfile::tempdir().unwrap();
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(projects.path().to_path_buf()),
    );
    session.connect("/tmp/work").await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/config").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        let menu = a.choice_menu().unwrap();
        assert_eq!(menu.title(), "Configuration");
        let values: Vec<&str> = menu.matching().iter().map(|i| i.value.as_str()).collect();
        assert_eq!(
            values,
            vec!["provider", "model", "effort", "timeouts", "settings", "set", "session"]
        );
    }
    session.answer_choice(Some("provider".into()));
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Select Provider")
            .unwrap_or(false)
    })
    .await;
    {
        let a = app.lock().unwrap();
        let items = a.choice_menu().unwrap().matching();
        assert!(
            items.iter().any(|item| item.value == "anthropic" && item.label == "Anthropic"),
            "{items:?}"
        );
        assert!(
            items.iter().any(|item| item.value == "openai"
                && item.description.as_deref() == Some("current")),
            "{items:?}"
        );
    }
    session.answer_choice(Some("anthropic".into()));
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("provider selection applies")
        .unwrap();
    assert!(
        app.lock().unwrap().status_text().contains("anthropic/gpt-5"),
        "{}",
        app.lock().unwrap().status_text()
    );

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/effort").await }
    });
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Select Thinking Effort")
            .unwrap_or(false)
    })
    .await;
    {
        let a = app.lock().unwrap();
        let items = a.choice_menu().unwrap().matching();
        assert!(items.iter().any(|item| item.value == "high" && item.label == "High"), "{items:?}");
        assert!(
            items.iter().any(|item| item.value == "off"
                && item.description.as_deref() == Some("current")),
            "{items:?}"
        );
    }
    session.answer_choice(Some("high".into()));
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("effort selection applies")
        .unwrap();
    assert!(
        has_notice(&app, "⚙ Thinking effort changed to high"),
        "{:?}",
        notice_texts(&app)
    );

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn session_menu_offers_actions_and_rename_prompts_for_a_title() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let missing_db = tempfile::tempdir().unwrap().path().join("no-sessions.db");
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone()).with_sessions_db(missing_db),
    );
    session.connect("/tmp/work").await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/session").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        let menu = a.choice_menu().unwrap();
        assert_eq!(menu.title(), "Select Session");
        let values: Vec<&str> = menu.matching().iter().map(|i| i.value.as_str()).collect();
        assert_eq!(values, vec!["!rename", "!fork", "new", "cancel"]);
    }
    session.answer_choice(Some("!rename".into()));
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("session menu returns")
        .unwrap();
    assert!(
        notice_texts(&app)
            .iter()
            .any(|text| text.contains("new session title")),
        "{:?}",
        notice_texts(&app)
    );
    session.submit("Menu title").await;
    assert!(
        has_notice(&app, "⚙ Session renamed to \"Menu title\""),
        "{:?}",
        notice_texts(&app)
    );
    assert!(app.lock().unwrap().header_text().contains("· Menu title"));

    session.submit("/rename").await;
    assert!(
        notice_texts(&app)
            .iter()
            .any(|text| text.contains("new session title")),
        "{:?}",
        notice_texts(&app)
    );
    session.submit("Second title").await;
    assert!(app.lock().unwrap().header_text().contains("· Second title"));

    let logged = read_log(&log);
    let renames: Vec<(String, String)> = logged
        .iter()
        .filter(|m| m["method"] == "_goose/unstable/session/rename")
        .map(|m| {
            (
                m["params"]["sessionId"].as_str().unwrap().to_string(),
                m["params"]["title"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        renames,
        vec![
            ("s1".to_string(), "Menu title".to_string()),
            ("s1".to_string(), "Second title".to_string()),
        ]
    );

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn goose_command_while_busy_is_queued_not_steered() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(ChatSession::new(client.clone(), app.clone()));
    session.connect("/tmp/work").await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("slow prompt").await }
    });
    wait_for(|| app.lock().unwrap().transcript().is_busy()).await;

    tokio::time::timeout(Duration::from_secs(2), session.submit("/compact"))
        .await
        .expect("/compact must not steer or block");
    {
        let texts = notice_texts(&app);
        assert!(
            texts
                .iter()
                .any(|text| text.contains("runs on goose's side") && text.contains("/compact")),
            "{texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|text| text.contains("queued for after this turn: /compact")),
            "{texts:?}"
        );
    }
    assert!(
        !read_log(&log)
            .iter()
            .any(|m| m["method"] == "_goose/unstable/session/steer"),
        "goose commands are never steered"
    );

    session.cancel().await;
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("slow turn finishes")
        .unwrap();
    wait_for(|| {
        read_log(&log).iter().any(|m| m["method"] == "session/prompt"
            && m["params"]["prompt"][0]["text"] == "/compact")
    })
    .await;
    wait_for(|| !app.lock().unwrap().transcript().is_busy()).await;

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn watchdog_cancels_a_silent_turn() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let cwd = work.path().to_string_lossy().into_owned();
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(projects.path().to_path_buf()),
    );
    session.connect(&cwd).await.unwrap();
    let meta_path = rossii::project::project_meta_path(projects.path(), work.path());
    rossii::project::write_project_timeouts(
        &meta_path,
        &rossii::project::TimeoutsPatch {
            idle_ms: Some(Some(50)),
            tool_ms: None,
        },
    );

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("slow prompt").await }
    });
    wait_for(|| app.lock().unwrap().transcript().is_busy()).await;
    tokio::time::sleep(Duration::from_millis(120)).await;
    session.watchdog_tick().await;
    {
        let texts = notice_texts(&app);
        assert!(
            texts
                .iter()
                .any(|text| text.contains("no agent activity") && text.contains("cancelling the turn")),
            "{texts:?}"
        );
    }
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("watchdog cancels the turn")
        .unwrap();
    assert!(
        read_log(&log).iter().any(|m| m["method"] == "session/cancel"),
        "session/cancel expected"
    );
    assert!(!app.lock().unwrap().transcript().is_busy());

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn agent_exit_is_reported_and_esc_exits() {
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = ChatSession::new(client.clone(), app.clone());
    session.connect("/tmp/work").await.unwrap();

    session.submit("die").await;
    wait_for(|| has_notice(&app, "goose acp exited unexpectedly")).await;
    {
        let a = app.lock().unwrap();
        assert!(a.agent_dead());
        assert!(!a.transcript().is_busy());
    }
    assert!(has_notice(&app, "Press Esc to exit."), "{:?}", notice_texts(&app));
    let action = app
        .lock()
        .unwrap()
        .handle_key(key(crossterm::event::KeyCode::Esc));
    assert_eq!(action, rossii::tui::app::AppAction::Exit);

    client.stop(Duration::from_millis(200)).await;
}

fn create_sessions_db(path: &std::path::Path, cwd: &str) {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE sessions (
            id TEXT PRIMARY KEY, name TEXT, description TEXT, working_dir TEXT,
            session_type TEXT, provider_name TEXT, model_config_json TEXT,
            created_at TEXT, updated_at TEXT);
         CREATE TABLE messages (
            id INTEGER PRIMARY KEY, session_id TEXT, metadata_json TEXT,
            role TEXT, content_json TEXT,
            created_timestamp INTEGER);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO sessions VALUES (?1, ?2, NULL, ?3, ?4, 'openai', '{\"model_name\":\"gpt-5\"}', '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
        rusqlite::params!["s-old", "Old Chat", cwd, "acp"],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO sessions VALUES (?1, ?2, NULL, ?3, ?4, NULL, NULL, '2026-01-02 10:00:00', '2026-01-02 10:00:00')",
        rusqlite::params!["s-other", "Other project", "/somewhere/else", "user"],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (session_id, metadata_json, created_timestamp) VALUES ('s-old', NULL, 1767261600)",
        [],
    )
    .unwrap();
}

#[tokio::test]
async fn session_menu_lists_project_sessions_and_switches() {
    let work = tempfile::tempdir().unwrap();
    let db_dir = tempfile::tempdir().unwrap();
    let db = db_dir.path().join("sessions.db");
    let cwd = work.path().to_string_lossy().into_owned();
    create_sessions_db(&db, &cwd);

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone()).with_sessions_db(db.clone()),
    );
    session.connect(&cwd).await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/session").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        let items = a.choice_menu().unwrap().matching();
        let values: Vec<&str> = items.iter().map(|item| item.value.as_str()).collect();
        assert!(
            values.contains(&"s-old"),
            "project session must be listed: {values:?}"
        );
        assert!(
            !values.contains(&"s-other"),
            "other project's session must be hidden: {values:?}"
        );
        let old = items.iter().find(|item| item.value == "s-old").unwrap();
        assert_eq!(old.label, "Old Chat");
        assert_eq!(old.description.as_deref(), Some("1 msg · acp"));
    }
    session.answer_choice(Some("s-old".into()));
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("menu closes")
        .unwrap();

    wait_for(|| session.session_id().as_deref() == Some("s-old")).await;
    assert!(
        has_notice(&app, "Switched to session: Old Chat (s-old)"),
        "{:?}",
        notice_texts(&app)
    );
    assert!(
        wait_for_entries(&app, |entries| {
            entries
                .iter()
                .any(|entry| matches!(entry, Entry::UserLine { text } if text == "replayed question"))
                && entries
                    .iter()
                    .any(|entry| matches!(entry, Entry::Answer(answer) if answer.text == "replayed answer"))
        })
        .await,
        "session/load replay must survive the switch: {:?}",
        app.lock().unwrap().transcript().entries()
    );
    assert!(app.lock().unwrap().header_text().contains("· Old Chat"));

    let logged = read_log(&log);
    let load = logged
        .iter()
        .find(|m| m["method"] == "session/load")
        .expect("session/load sent");
    assert_eq!(load["params"]["sessionId"], "s-old");
    assert_eq!(load["params"]["cwd"], cwd);
    assert_eq!(load["params"]["mcpServers"], json!([]));

    // Direct /session <id|name> resolves by name and reports unknown ids.
    session.submit("/session Old Chat").await;
    wait_for(|| {
        read_log(&log)
            .iter()
            .filter(|m| m["method"] == "session/load")
            .count()
            >= 2
    })
    .await;
    session.submit("/session nope-missing").await;
    assert!(
        has_notice(&app, "Session \"nope-missing\" not found"),
        "{:?}",
        notice_texts(&app)
    );

    client.stop(Duration::from_millis(200)).await;
}

fn create_empty_sessions_db(path: &std::path::Path) {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE sessions (
            id TEXT PRIMARY KEY, name TEXT, description TEXT, working_dir TEXT,
            session_type TEXT, provider_name TEXT, model_config_json TEXT,
            created_at TEXT, updated_at TEXT);
         CREATE TABLE messages (
            id INTEGER PRIMARY KEY, session_id TEXT, metadata_json TEXT,
            role TEXT, content_json TEXT,
            created_timestamp INTEGER);",
    )
    .unwrap();
}

#[tokio::test]
async fn startup_resume_loads_the_latest_project_session_without_create() {
    let work = tempfile::tempdir().unwrap();
    let db_dir = tempfile::tempdir().unwrap();
    let db = db_dir.path().join("sessions.db");
    let cwd = work.path().to_string_lossy().into_owned();
    create_sessions_db(&db, &cwd);
    // An older session in the same project must lose to `s-old`.
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "INSERT INTO sessions VALUES ('s-ancient', 'Ancient Chat', NULL, ?1, 'acp', NULL, NULL, '2025-01-01 10:00:00', '2025-01-01 10:00:00')",
        rusqlite::params![cwd],
    )
    .unwrap();
    drop(conn);

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone()).with_sessions_db(db.clone()),
    );
    let id = session
        .connect_with_mode(&cwd, StartupMode::ResumeLast)
        .await
        .unwrap();
    assert_eq!(id, "s-old");
    assert_eq!(session.session_id().as_deref(), Some("s-old"));
    assert!(app.lock().unwrap().header_text().contains("· Old Chat"));
    assert!(
        wait_for_entries(&app, |entries| {
            entries
                .iter()
                .any(|entry| matches!(entry, Entry::UserLine { text } if text == "replayed question"))
                && entries.iter().any(|entry| matches!(entry, Entry::Answer(answer) if answer.text == "replayed answer"))
        })
        .await,
        "replayed history must be shown: {:?}",
        app.lock().unwrap().transcript().entries()
    );

    let logged = read_log(&log);
    assert!(
        !logged.iter().any(|m| m["method"] == "session/new"),
        "resume must not create a throwaway session: {logged:?}"
    );
    let load = logged
        .iter()
        .find(|m| m["method"] == "session/load")
        .expect("session/load sent");
    assert_eq!(load["params"]["sessionId"], "s-old");
    assert_eq!(load["params"]["cwd"], cwd);

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn startup_resume_without_sessions_falls_back_to_a_new_session() {
    let work = tempfile::tempdir().unwrap();
    let db_dir = tempfile::tempdir().unwrap();
    let db = db_dir.path().join("sessions.db");
    let cwd = work.path().to_string_lossy().into_owned();
    create_empty_sessions_db(&db);

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone()).with_sessions_db(db.clone()),
    );
    let id = session
        .connect_with_mode(&cwd, StartupMode::ResumeLast)
        .await
        .unwrap();
    assert_eq!(id, "s1");
    assert!(
        has_notice(&app, "No sessions found for this project"),
        "{:?}",
        notice_texts(&app)
    );
    let logged = read_log(&log);
    assert!(logged.iter().any(|m| m["method"] == "session/new"));
    assert!(!logged.iter().any(|m| m["method"] == "session/load"));

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn startup_pick_lists_project_sessions_and_loads_the_choice() {
    let work = tempfile::tempdir().unwrap();
    let db_dir = tempfile::tempdir().unwrap();
    let db = db_dir.path().join("sessions.db");
    let cwd = work.path().to_string_lossy().into_owned();
    create_sessions_db(&db, &cwd);

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone()).with_sessions_db(db.clone()),
    );
    let connector = tokio::spawn({
        let session = session.clone();
        let cwd = cwd.clone();
        async move { session.connect_with_mode(&cwd, StartupMode::PickSession).await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        let menu = a.choice_menu().unwrap();
        assert_eq!(menu.title(), "Select Session");
        let items = menu.matching();
        let values: Vec<&str> = items.iter().map(|item| item.value.as_str()).collect();
        assert_eq!(values.first(), Some(&"new"), "New is the first entry: {values:?}");
        assert!(values.contains(&"s-old"), "project session listed: {values:?}");
        assert!(!values.contains(&"s-other"), "other project hidden: {values:?}");
        let delete_pos = values
            .iter()
            .position(|value| *value == "!delete")
            .expect("delete entry offered");
        let session_pos = values.iter().position(|value| *value == "s-old").unwrap();
        assert!(delete_pos > session_pos, "delete comes after the sessions: {values:?}");
        assert_eq!(values.last(), Some(&"cancel"), "cancel stays last: {values:?}");
    }
    session.answer_choice(Some("s-old".into()));
    let id = tokio::time::timeout(Duration::from_secs(3), connector)
        .await
        .expect("picker closes")
        .unwrap()
        .unwrap();
    assert_eq!(id, "s-old");
    assert_eq!(session.session_id().as_deref(), Some("s-old"));
    assert!(app.lock().unwrap().header_text().contains("· Old Chat"));
    assert!(
        wait_for_entries(&app, |entries| {
            entries
                .iter()
                .any(|entry| matches!(entry, Entry::UserLine { text } if text == "replayed question"))
        })
        .await,
        "replayed history must be shown: {:?}",
        app.lock().unwrap().transcript().entries()
    );
    let logged = read_log(&log);
    assert!(!logged.iter().any(|m| m["method"] == "session/new"));
    assert!(
        logged
            .iter()
            .any(|m| m["method"] == "session/load" && m["params"]["sessionId"] == "s-old")
    );

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn startup_pick_new_creates_a_new_session() {
    let work = tempfile::tempdir().unwrap();
    let db_dir = tempfile::tempdir().unwrap();
    let db = db_dir.path().join("sessions.db");
    let cwd = work.path().to_string_lossy().into_owned();
    create_sessions_db(&db, &cwd);

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone()).with_sessions_db(db.clone()),
    );
    let connector = tokio::spawn({
        let session = session.clone();
        let cwd = cwd.clone();
        async move { session.connect_with_mode(&cwd, StartupMode::PickSession).await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("new".into()));
    let id = tokio::time::timeout(Duration::from_secs(3), connector)
        .await
        .expect("picker closes")
        .unwrap()
        .unwrap();
    assert_eq!(id, "s1");
    let logged = read_log(&log);
    assert!(logged.iter().any(|m| m["method"] == "session/new"));
    assert!(!logged.iter().any(|m| m["method"] == "session/load"));

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn startup_edit_rolls_back_to_the_picked_user_message() {
    let work = tempfile::tempdir().unwrap();
    let db_dir = tempfile::tempdir().unwrap();
    let db = db_dir.path().join("sessions.db");
    let cwd = work.path().to_string_lossy().into_owned();
    create_sessions_db(&db, &cwd);
    let text = |value: &str| serde_json::json!([{"type": "text", "text": value}]).to_string();
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "INSERT INTO messages (session_id, role, content_json, created_timestamp, metadata_json) VALUES ('s-old', 'user', ?1, 1767261540, NULL)",
        rusqlite::params![text("first question")],
    )
    .unwrap();
    // Hidden turn context and tool results are not offered for rollback.
    conn.execute(
        "INSERT INTO messages (session_id, role, content_json, created_timestamp, metadata_json) VALUES ('s-old', 'user', ?1, 1767261550, '{\"userVisible\":false}')",
        rusqlite::params![text("<turn-context>")],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (session_id, role, content_json, created_timestamp, metadata_json) VALUES ('s-old', 'user', ?1, 1767261560, '{\"userVisible\":true}')",
        rusqlite::params![serde_json::json!([{"type": "toolResponse", "id": "c1", "toolResult": {}}]).to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (session_id, role, content_json, created_timestamp, metadata_json) VALUES ('s-old', 'user', ?1, 1767261570, NULL)",
        rusqlite::params![text("second\nquestion")],
    )
    .unwrap();
    drop(conn);

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone()).with_sessions_db(db.clone()),
    );
    let connector = tokio::spawn({
        let session = session.clone();
        let cwd = cwd.clone();
        async move { session.connect_with_mode(&cwd, StartupMode::Edit).await }
    });

    let has_menu = |app: &Arc<Mutex<ChatApp>>, title: &str| {
        let app = app.clone();
        let title = title.to_string();
        async move {
            wait_for(|| {
                app.lock()
                    .unwrap()
                    .choice_menu()
                    .is_some_and(|menu| menu.title() == title)
            })
            .await
        }
    };

    has_menu(&app, "Edit Session — pick one to roll back").await;
    {
        let a = app.lock().unwrap();
        let items: Vec<_> = a.choice_menu().unwrap().matching();
        let values: Vec<&str> = items.iter().map(|item| item.value.as_str()).collect();
        assert!(values.contains(&"s-old"), "project session listed: {values:?}");
        assert!(!values.contains(&"s-other"), "other project hidden: {values:?}");
        assert!(values.contains(&"cancel"), "cancel offered: {values:?}");
    }
    session.answer_choice(Some("s-old".into()));

    has_menu(&app, "Select Message to Roll Back To").await;
    {
        let a = app.lock().unwrap();
        let items: Vec<_> = a.choice_menu().unwrap().matching();
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, vec!["first question", "second question"]);
    }
    session.answer_choice(Some("1".into()));

    let id = tokio::time::timeout(Duration::from_secs(3), connector)
        .await
        .expect("rollback closes")
        .unwrap()
        .unwrap();
    assert_eq!(id, "s-old");
    assert_eq!(session.session_id().as_deref(), Some("s-old"));
    assert!(
        has_notice(&app, "Rolled back to before: second question"),
        "{:?}",
        notice_texts(&app)
    );
    let logged = read_log(&log);
    let truncate = logged
        .iter()
        .find(|m| m["method"] == "_goose/unstable/session/conversation/truncate")
        .expect("truncate request sent");
    assert_eq!(truncate["params"]["sessionId"], "s-old");
    assert_eq!(truncate["params"]["truncateFrom"], 1767261570i64);
    assert!(
        logged
            .iter()
            .any(|m| m["method"] == "session/load" && m["params"]["sessionId"] == "s-old"),
        "the rolled-back session is loaded afterwards: {logged:?}"
    );
    assert!(!logged.iter().any(|m| m["method"] == "session/new"));

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn startup_pick_delete_removes_the_chosen_session_and_reopens_the_picker() {
    let work = tempfile::tempdir().unwrap();
    let db_dir = tempfile::tempdir().unwrap();
    let db = db_dir.path().join("sessions.db");
    let cwd = work.path().to_string_lossy().into_owned();
    create_sessions_db(&db, &cwd);

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone()).with_sessions_db(db.clone()),
    );
    let connector = tokio::spawn({
        let session = session.clone();
        let cwd = cwd.clone();
        async move { session.connect_with_mode(&cwd, StartupMode::PickSession).await }
    });

    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .is_some_and(|menu| menu.title() == "Select Session")
    })
    .await;
    session.answer_choice(Some("!delete".into()));

    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .is_some_and(|menu| menu.title() == "Delete sessions:")
    })
    .await;
    {
        let a = app.lock().unwrap();
        let values: Vec<String> = a
            .choice_menu()
            .unwrap()
            .matching()
            .iter()
            .map(|item| item.value.clone())
            .collect();
        assert_eq!(values, vec!["select", "empty", "all", "back"]);
    }
    session.answer_choice(Some("select".into()));

    wait_for(|| {
        app.lock().unwrap().choice_menu().is_some_and(|menu| {
            menu.is_multi() && menu.title().starts_with("Select sessions to delete")
        })
    })
    .await;
    session.answer_choice(Some("s-old".into()));

    // s-old was the only session of this project, so the reopened picker finds
    // nothing and falls back to a new session.
    let id = tokio::time::timeout(Duration::from_secs(3), connector)
        .await
        .expect("picker reopens and resolves")
        .unwrap()
        .unwrap();
    assert_eq!(id, "s1");
    assert!(
        has_notice(&app, "Done: 1 deleted"),
        "{:?}",
        notice_texts(&app)
    );
    let conn = rusqlite::Connection::open(&db).unwrap();
    let remaining: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sessions WHERE id = 's-old'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(remaining, 0, "session row deleted from goose's DB");
    let logged = read_log(&log);
    assert!(
        !logged
            .iter()
            .any(|m| m["method"] == "session/load" && m["params"]["sessionId"] == "s-old"),
        "the deleted session is never loaded: {logged:?}"
    );
    assert!(logged.iter().any(|m| m["method"] == "session/new"));

    client.stop(Duration::from_millis(200)).await;
}

// ─── Session sets ───────────────────────────────────────────────────────────

fn write_set(config_dir: &std::path::Path, name: &str, body: &str) {
    let sets = config_dir.join("sets");
    std::fs::create_dir_all(&sets).unwrap();
    std::fs::write(sets.join(format!("{name}.yaml")), body).unwrap();
}

fn write_goose_config(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("config.yaml");
    std::fs::write(
        &path,
        "extensions:\n\
         \x20 developer:\n\
         \x20   enabled: true\n\
         \x20   type: builtin\n\
         \x20   name: developer\n\
         \x20 fetch:\n\
         \x20   enabled: true\n\
         \x20   type: stdio\n\
         \x20   cmd: uvx\n\
         \x20   args:\n\
         \x20     - mcp-server-fetch\n",
    )
    .unwrap();
    path
}

fn write_project_set_history(projects: &std::path::Path, cwd: &std::path::Path, key: &str) {
    let path = rossii::project::project_meta_path(projects, cwd);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, format!(r#"{{"setHistory":[{}]}}"#, serde_json::json!(key))).unwrap();
}

#[tokio::test]
async fn startup_applies_the_projects_last_set() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let cfg = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();
    write_project_set_history(projects.path(), work.path(), "main");
    write_set(
        cfg.path(),
        "main",
        "name: main\n\
         title: Main\n\
         builtins:\n\
         \x20 - developer\n\
         extensions:\n\
         \x20 - fetch\n\
         stdioExtensions:\n\
         \x20 - godot:godot-mcp-server\n\
         systemPrompt: |\n\
         \x20 Be helpful.\n",
    );
    let goose_config = write_goose_config(goose_dir.path());

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = ChatSession::new(client.clone(), app.clone())
        .with_projects_dir(projects.path().to_path_buf())
        .with_config_dir(cfg.path().to_path_buf())
        .with_goose_config_path(goose_config);
    session.connect(&cwd).await.unwrap();

    assert!(
        app.lock().unwrap().status_text().contains("set: Main"),
        "{}",
        app.lock().unwrap().header_text()
    );
    let logged = read_log(&log);
    let new_session = logged.iter().find(|m| m["method"] == "session/new").unwrap();
    let names: Vec<String> = new_session["params"]["_meta"]["enabledExtensions"]
        .as_array()
        .expect("exact set sends enabledExtensions")
        .iter()
        .map(rossii::acp::extensions::extension_name)
        .collect();
    assert_eq!(names, vec!["developer", "godot", "fetch"]);
    let servers: Vec<&str> = new_session["params"]["mcpServers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|server| server["name"].as_str().unwrap())
        .collect();
    assert_eq!(servers, vec!["godot", "fetch"]);

    let prompts: Vec<&Value> = logged
        .iter()
        .filter(|m| m["method"] == "_goose/unstable/session/system-prompt/set")
        .collect();
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    assert_eq!(prompts[0]["params"]["mode"], json!("set"));
    assert_eq!(prompts[0]["params"]["key"], json!("rossii"));
    assert_eq!(prompts[0]["params"]["text"], json!("Be helpful.\n"));
    assert_eq!(prompts[1]["params"]["mode"], json!("append"));
    assert_eq!(prompts[1]["params"]["key"], json!("cgoose"));
    assert_eq!(prompts[1]["params"]["text"], json!(""));
    assert!(
        logged
            .iter()
            .any(|m| m["method"] == "_goose/unstable/session/extensions/list")
    );

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn startup_default_set_lets_goose_load_its_profile() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let cfg = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();
    write_project_set_history(projects.path(), work.path(), "__default__");
    let goose_config = write_goose_config(goose_dir.path());

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = ChatSession::new(client.clone(), app.clone())
        .with_projects_dir(projects.path().to_path_buf())
        .with_config_dir(cfg.path().to_path_buf())
        .with_goose_config_path(goose_config);
    session.connect(&cwd).await.unwrap();

    assert!(app.lock().unwrap().status_text().contains("set: Default"));
    let logged = read_log(&log);
    let new_session = logged.iter().find(|m| m["method"] == "session/new").unwrap();
    assert!(
        new_session["params"]["_meta"].get("enabledExtensions").is_none(),
        "default profile is loaded by goose itself: {}",
        new_session["params"]["_meta"]
    );
    assert_eq!(new_session["params"]["mcpServers"], json!([]));
    assert!(
        !logged
            .iter()
            .any(|m| m["method"] == "_goose/unstable/session/extensions/list")
    );
    let prompt = logged
        .iter()
        .find(|m| m["method"] == "_goose/unstable/session/system-prompt/set")
        .unwrap();
    assert_eq!(prompt["params"]["text"], json!(""));

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn set_command_applies_prompt_extensions_persists_and_updates_timeouts() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let cfg = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();
    write_set(
        cfg.path(),
        "dev",
        "name: dev\n\
         title: Dev\n\
         builtins:\n\
         \x20 - developer\n\
         extensions:\n\
         \x20 - fetch\n\
         systemPrompt: Dev prompt\n\
         idleTimeoutMs: 900000\n",
    );
    let goose_config = write_goose_config(goose_dir.path());

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = ChatSession::new(client.clone(), app.clone())
        .with_projects_dir(projects.path().to_path_buf())
        .with_config_dir(cfg.path().to_path_buf())
        .with_goose_config_path(goose_config);
    session.connect(&cwd).await.unwrap();

    session.submit("/set dev").await;
    let texts = notice_texts(&app);
    assert!(
        texts
            .iter()
            .any(|text| text == "⚙ Set changed to Dev (system prompt applied)"),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text == "set applied to the running session: added developer, fetch"),
        "{texts:?}"
    );
    assert!(app.lock().unwrap().status_text().contains("set: Dev"));

    let logged = read_log(&log);
    let prompt = logged
        .iter()
        .rev()
        .find(|m| {
            m["method"] == "_goose/unstable/session/system-prompt/set"
                && m["params"]["mode"] == json!("set")
        })
        .unwrap();
    assert_eq!(prompt["params"]["text"], json!("Dev prompt"));
    let added: Vec<&Value> = logged
        .iter()
        .filter(|m| m["method"] == "_goose/unstable/session/extensions/add")
        .map(|m| &m["params"]["extension"])
        .collect();
    assert_eq!(added.len(), 2, "{added:?}");
    assert_eq!(added[0], &json!({"type": "builtin", "name": "developer"}));
    assert_eq!(added[1]["type"], json!("mcp"));
    assert_eq!(added[1]["server"]["name"], json!("fetch"));

    let meta_path = rossii::project::project_meta_path(projects.path(), work.path());
    let meta = rossii::project::read_project_meta(&meta_path).unwrap();
    assert_eq!(meta.set_history.first().map(String::as_str), Some("dev"));

    session.submit("/timeout").await;
    assert!(
        notice_texts(&app)
            .iter()
            .any(|text| text == "idle     15m (set)"),
        "{:?}",
        notice_texts(&app)
    );

    // A missing set is reported and changes nothing.
    session.submit("/set nope").await;
    assert!(
        notice_texts(&app)
            .iter()
            .any(|text| text == "⚠ Set \"nope\" not found."),
        "{:?}",
        notice_texts(&app)
    );
    assert!(app.lock().unwrap().status_text().contains("set: Dev"));

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn set_to_none_clears_the_system_prompt() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let cfg = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();
    write_set(
        cfg.path(),
        "dev",
        "name: dev\ntitle: Dev\nsystemPrompt: Dev prompt\n",
    );
    let goose_config = write_goose_config(goose_dir.path());

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = ChatSession::new(client.clone(), app.clone())
        .with_projects_dir(projects.path().to_path_buf())
        .with_config_dir(cfg.path().to_path_buf())
        .with_goose_config_path(goose_config);
    session.connect(&cwd).await.unwrap();
    session.submit("/set dev").await;
    session.submit("/set none").await;
    let texts = notice_texts(&app);
    assert!(
        texts
            .iter()
            .any(|text| text == "⚙ Set changed to None (system prompt cleared)"),
        "{texts:?}"
    );
    let logged = read_log(&log);
    let prompt = logged
        .iter()
        .rev()
        .find(|m| {
            m["method"] == "_goose/unstable/session/system-prompt/set"
                && m["params"]["mode"] == json!("set")
        })
        .unwrap();
    assert_eq!(prompt["params"]["text"], json!(""));
    assert!(app.lock().unwrap().status_text().contains("set: None"));

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn set_command_is_refused_while_a_turn_runs() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let cfg = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();
    write_set(cfg.path(), "dev", "name: dev\ntitle: Dev\n");

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(projects.path().to_path_buf())
            .with_config_dir(cfg.path().to_path_buf()),
    );
    session.connect(&cwd).await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("slow").await }
    });
    wait_for(|| app.lock().unwrap().transcript().is_busy()).await;
    session.submit("/set dev").await;
    assert!(
        has_notice(&app, "⚠ Cannot change the set while a turn is in progress."),
        "{:?}",
        notice_texts(&app)
    );
    assert!(!app.lock().unwrap().status_text().contains("set: Dev"));
    session.cancel().await;
    let _ = tokio::time::timeout(Duration::from_secs(3), submitter).await;

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn set_menu_lists_sets_history_order_and_current_marker() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let cfg = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();
    write_set(cfg.path(), "alpha", "name: alpha\ntitle: Alpha\n");
    write_set(cfg.path(), "beta", "name: beta\ntitle: Beta\n");
    write_project_set_history(projects.path(), work.path(), "beta");
    let goose_config = write_goose_config(goose_dir.path());

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(projects.path().to_path_buf())
            .with_config_dir(cfg.path().to_path_buf())
            .with_goose_config_path(goose_config),
    );
    session.connect(&cwd).await.unwrap();

    let opener = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/set").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let app_guard = app.lock().unwrap();
        let menu = app_guard.choice_menu().unwrap();
        assert_eq!(menu.title(), "Select Set");
        let items = menu.matching();
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, vec!["Beta", "Alpha", "Default (goose config.yaml)", "None", "Cancel"]);
        assert_eq!(items[0].description.as_deref(), Some("current"));
        assert!(items[1].description.is_none());
    }
    session.answer_choice(Some("alpha".into()));
    let _ = tokio::time::timeout(Duration::from_secs(3), opener).await;
    assert!(app.lock().unwrap().status_text().contains("set: Alpha"));
    let logged = read_log(&log);
    let prompt = logged
        .iter()
        .rev()
        .find(|m| m["method"] == "_goose/unstable/session/system-prompt/set")
        .unwrap();
    assert_eq!(prompt["params"]["text"], json!(""));

    client.stop(Duration::from_millis(200)).await;
}

fn spawn_models_server(body: &str) -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let body = body.to_string();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut request = Vec::new();
        let mut buffer = [0u8; 1024];
        loop {
            let Ok(read) = stream.read(&mut buffer) else {
                break;
            };
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes());
    });
    format!("http://{addr}/v1")
}

#[tokio::test]
async fn fetch_models_lists_provider_models_and_adds_picked_to_custom_provider_json() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let goose_config = goose_dir.path().join("config.yaml");
    let custom_dir = goose_dir.path().join("custom_providers");
    std::fs::create_dir_all(&custom_dir).unwrap();

    let base_url = spawn_models_server(
        r#"{"data": [
            {"id": "local/other"},
            {"id": "local/new-model", "context_limit": 32768, "supports_vision": true}
        ]}"#,
    );
    std::fs::write(
        &goose_config,
        "providers:\n  custom_localai:\n    enabled: true\n    model: old-model\n",
    )
    .unwrap();
    std::fs::write(
        custom_dir.join("custom_localai.json"),
        serde_json::to_string_pretty(&json!({
            "name": "custom_localai",
            "engine": "openai",
            "base_url": base_url,
            "api_key_env": "",
            "models": []
        }))
        .unwrap(),
    )
    .unwrap();

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let cwd = work.path().to_string_lossy().into_owned();
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(projects.path().to_path_buf())
            .with_goose_config_path(goose_config.clone()),
    );
    session.connect(&cwd).await.unwrap();

    session.submit("/provider custom_localai").await;
    assert_eq!(app.lock().unwrap().provider(), "custom_localai");

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/fetch").await }
    });
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Models from custom_localai")
            .unwrap_or(false)
    })
    .await;
    {
        let a = app.lock().unwrap();
        let menu = a.choice_menu().unwrap();
        let items = menu.matching();
        let picked = items
            .iter()
            .find(|item| item.value == "local/new-model")
            .expect("fetched model in menu");
        assert_eq!(
            picked.description.as_deref(),
            Some("context: 32 768 · vision")
        );
        let other = items
            .iter()
            .find(|item| item.value == "local/other")
            .expect("second fetched model in menu");
        assert_eq!(other.description.as_deref(), Some("context: 128k default"));
        // Like the bun main branch, the fetched list has no Cancel entry;
        // Esc closes the chooser.
        assert!(!items.iter().any(|item| item.value == "cancel"));
    }
    let notices = notice_texts(&app);
    assert!(
        notices
            .iter()
            .any(|text| text.contains("🔄 Fetching models from http://127.0.0.1")),
        "{notices:?}"
    );
    assert!(
        notices
            .iter()
            .any(|text| text.contains("Found 2 model(s) at custom_localai.")),
        "{notices:?}"
    );
    session.answer_choice(Some("local/new-model".into()));
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("fetch menu selection applies")
        .unwrap();

    let notices = notice_texts(&app);
    assert!(
        notices
            .iter()
            .any(|text| text.contains("⚙ Model changed to local/new-model")),
        "{notices:?}"
    );
    assert!(
        notices.iter().any(|text| text.contains(
            "⚙ Added \"local/new-model\" to custom_localai (context_limit: 32 768, supports_vision: true)"
        )),
        "{notices:?}"
    );
    assert_eq!(app.lock().unwrap().model(), "local/new-model");

    let stored: Value = serde_json::from_str(
        &std::fs::read_to_string(custom_dir.join("custom_localai.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(stored["models"][0]["name"], json!("local/new-model"));
    assert_eq!(stored["models"][0]["context_limit"], json!(32_768));
    assert_eq!(stored["models"][0]["supports_vision"], json!(true));

    client.stop(Duration::from_millis(200)).await;
}

fn write_project_history(projects: &std::path::Path, cwd: &std::path::Path, json: &str) {
    let path = rossii::project::project_meta_path(projects, cwd);
    std::fs::write(path, json).unwrap();
}

#[tokio::test]
async fn picker_menus_order_by_project_history() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let (_dir, path, log) = spawn_agent();
    let cwd = work.path().to_string_lossy().into_owned();
    write_project_history(
        projects.path(),
        work.path(),
        r#"{"modelHistory":{"openai":["deepseek-v4-flash","gpt-5"],"anthropic":["claude-x"]},"providerHistory":["anthropic","openai"],"setHistory":[],"worktrees":{}}"#,
    );
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(projects.path().to_path_buf()),
    );
    // The remembered pair wins over goose's default (openai/gpt-5) here:
    // anthropic is the project's last provider even though the agent does not
    // list claude-x in its model options.
    session.connect(&cwd).await.unwrap();
    assert!(
        app.lock().unwrap().status_text().contains("anthropic/claude-x"),
        "{}",
        app.lock().unwrap().status_text()
    );

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/provider").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        let menu = a.choice_menu().unwrap();
        assert_eq!(menu.title(), "Select Provider");
        let values: Vec<&str> = menu.matching().iter().map(|item| item.value.as_str()).collect();
        assert_eq!(values, vec!["anthropic", "openai", "nomodel", "cancel"]);
    }
    session.answer_choice(None);
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("provider menu closes")
        .unwrap();

    // Switch back to openai so the model menu reads openai's history.
    session.submit("/provider openai").await;
    wait_for(|| app.lock().unwrap().status_text().contains("openai/")).await;
    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/model").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        let menu = a.choice_menu().unwrap();
        assert_eq!(menu.title(), "Select Model");
        let values: Vec<&str> = menu.matching().iter().map(|item| item.value.as_str()).collect();
        assert_eq!(
            values,
            vec!["deepseek-v4-flash", "gpt-5", "!fetch", "cancel"]
        );
    }
    session.answer_choice(None);
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("model menu closes")
        .unwrap();

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn provider_switch_prefers_remembered_model_for_that_provider() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let (_dir, path, log) = spawn_agent();
    let cwd = work.path().to_string_lossy().into_owned();
    write_project_history(
        projects.path(),
        work.path(),
        r#"{"modelHistory":{"openai":["gpt-5"],"anthropic":["deepseek-v4-flash"]},"providerHistory":["openai"],"setHistory":[],"worktrees":{}}"#,
    );
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(projects.path().to_path_buf()),
    );
    session.connect(&cwd).await.unwrap();
    assert!(app.lock().unwrap().status_text().contains("openai/gpt-5"));

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/provider").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("anthropic".into()));
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("provider selection applies")
        .unwrap();

    assert!(
        app.lock().unwrap().status_text().contains("anthropic/deepseek-v4-flash"),
        "{}",
        app.lock().unwrap().status_text()
    );
    let logged = read_log(&log);
    assert!(
        logged.iter().any(|m| m["method"] == "session/set_config_option"
            && m["params"]["configId"] == "model"
            && m["params"]["value"] == "deepseek-v4-flash"),
        "{logged:?}"
    );
    let meta_path = rossii::project::project_meta_path(projects.path(), work.path());
    let meta = rossii::project::read_project_meta(&meta_path).unwrap();
    assert_eq!(
        meta.model_history.get("anthropic").map(|list| list[0].as_str()),
        Some("deepseek-v4-flash"),
        "switching to the provider must not clobber its remembered model"
    );

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn startup_resume_applies_remembered_provider_and_model() {
    let work = tempfile::tempdir().unwrap();
    let db_dir = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let db = db_dir.path().join("sessions.db");
    let cwd = work.path().to_string_lossy().into_owned();
    create_sessions_db(&db, &cwd);
    write_project_history(
        projects.path(),
        work.path(),
        r#"{"modelHistory":{"anthropic":["deepseek-v4-flash"]},"providerHistory":["anthropic"],"setHistory":[],"worktrees":{}}"#,
    );
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_sessions_db(db.clone())
            .with_projects_dir(projects.path().to_path_buf()),
    );
    let id = session
        .connect_with_mode(&cwd, StartupMode::ResumeLast)
        .await
        .unwrap();
    assert_eq!(id, "s-old");
    assert!(
        app.lock().unwrap().status_text().contains("anthropic/deepseek-v4-flash"),
        "{}",
        app.lock().unwrap().status_text()
    );
    let logged = read_log(&log);
    assert!(
        logged.iter().any(|m| m["method"] == "session/load" && m["params"]["sessionId"] == "s-old"),
        "{logged:?}"
    );
    assert!(
        logged.iter().any(|m| m["method"] == "session/set_config_option"
            && m["params"]["configId"] == "provider"
            && m["params"]["value"] == "anthropic"),
        "{logged:?}"
    );
    assert!(
        logged.iter().any(|m| m["method"] == "session/set_config_option"
            && m["params"]["configId"] == "model"
            && m["params"]["value"] == "deepseek-v4-flash"),
        "{logged:?}"
    );

    client.stop(Duration::from_millis(200)).await;
}

// ─── Context limit in the status bar ────────────────────────────────────────

const AGENT_CONTEXT_LIMIT: &str = r#"
import sys, json

log = sys.argv[1]
def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

def record(msg):
    with open(log, "a") as f:
        f.write(json.dumps(msg) + "\n")

config_options = [
    {"id": "provider", "name": "Provider", "currentValue": "custom_localai", "options": [
        {"value": "custom_localai", "name": "localai"},
    ]},
    {"id": "model", "name": "Model", "currentValue": "old-model", "options": [
        {"value": "old-model", "name": "old-model"},
        {"value": "new-model", "name": "new-model"},
    ]},
]

for line in sys.stdin:
    msg = json.loads(line)
    record(msg)
    method = msg.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {
            "protocolVersion": 1,
            "agentCapabilities": {},
        }})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {
            "sessionId": "s1",
            "configOptions": config_options,
        }})
        # goose sends session setup notifications after the response, with the
        # context limit of the session's initial model.
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "s1",
            "update": {"sessionUpdate": "usage_update", "used": 0, "size": 65536},
        }})
    elif method == "session/set_config_option":
        cid = msg["params"]["configId"]
        val = msg["params"]["value"]
        for option in config_options:
            if option["id"] == cid:
                option["currentValue"] = val
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"configOptions": config_options}})
    elif method in ("_goose/unstable/session/system-prompt/set",
                    "_goose/unstable/session/extensions/list"):
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"extensions": []}})
"#;

fn spawn_context_agent() -> (TempDir, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("agent.py");
    let log_path = dir.path().join("requests.log");
    std::fs::write(&script_path, AGENT_CONTEXT_LIMIT).unwrap();
    (
        dir,
        script_path.to_string_lossy().into_owned(),
        log_path.to_string_lossy().into_owned(),
    )
}

fn write_context_provider(goose_dir: &std::path::Path) -> std::path::PathBuf {
    let custom_dir = goose_dir.join("custom_providers");
    std::fs::create_dir_all(&custom_dir).unwrap();
    std::fs::write(
        custom_dir.join("custom_localai.json"),
        json!({
            "name": "custom_localai",
            "models": [
                {"name": "old-model", "context_limit": 65536},
                {"name": "new-model", "context_limit": 262144}
            ]
        })
        .to_string(),
    )
    .unwrap();
    let config = goose_dir.join("config.yaml");
    std::fs::write(&config, "extensions: {}\n").unwrap();
    config
}

#[tokio::test]
async fn new_session_context_limit_matches_selected_model() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();
    let goose_config = write_context_provider(goose_dir.path());
    write_project_history(
        projects.path(),
        work.path(),
        r#"{"modelHistory":{"custom_localai":["new-model"]},"providerHistory":["custom_localai"],"setHistory":[],"worktrees":{}}"#,
    );
    let (_dir, path, log) = spawn_context_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = ChatSession::new(client.clone(), app.clone())
        .with_projects_dir(projects.path().to_path_buf())
        .with_goose_config_path(goose_config);
    session.connect(&cwd).await.unwrap();

    let status = app.lock().unwrap().status_text();
    assert!(status.contains("custom_localai/new-model"), "{status}");
    assert!(status.contains("tokens 0/262144"), "{status}");
    assert!(!status.contains("65536"), "{status}");

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn new_session_hides_stale_context_limit_when_limit_is_unknown() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();
    // Provider JSON knows only old-model; new-model's limit is unknown.
    let custom_dir = goose_dir.path().join("custom_providers");
    std::fs::create_dir_all(&custom_dir).unwrap();
    std::fs::write(
        custom_dir.join("custom_localai.json"),
        json!({
            "name": "custom_localai",
            "models": [{"name": "old-model", "context_limit": 65536}]
        })
        .to_string(),
    )
    .unwrap();
    let goose_config = goose_dir.path().join("config.yaml");
    std::fs::write(&goose_config, "extensions: {}\n").unwrap();
    write_project_history(
        projects.path(),
        work.path(),
        r#"{"modelHistory":{"custom_localai":["new-model"]},"providerHistory":["custom_localai"],"setHistory":[],"worktrees":{}}"#,
    );
    let (_dir, path, log) = spawn_context_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = ChatSession::new(client.clone(), app.clone())
        .with_projects_dir(projects.path().to_path_buf())
        .with_goose_config_path(goose_config);
    session.connect(&cwd).await.unwrap();

    let status = app.lock().unwrap().status_text();
    assert!(status.contains("custom_localai/new-model"), "{status}");
    assert!(!status.contains("65536"), "{status}");
    assert!(!status.contains("tokens"), "{status}");

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn model_switch_updates_status_context_limit() {
    let work = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();
    let goose_config = write_context_provider(goose_dir.path());
    write_project_history(
        projects.path(),
        work.path(),
        r#"{"modelHistory":{"custom_localai":["old-model"]},"providerHistory":["custom_localai"],"setHistory":[],"worktrees":{}}"#,
    );
    let (_dir, path, log) = spawn_context_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = ChatSession::new(client.clone(), app.clone())
        .with_projects_dir(projects.path().to_path_buf())
        .with_goose_config_path(goose_config);
    session.connect(&cwd).await.unwrap();
    assert!(
        app.lock().unwrap().status_text().contains("tokens 0/65536"),
        "{}",
        app.lock().unwrap().status_text()
    );

    session.submit("/model new-model").await;
    let status = app.lock().unwrap().status_text();
    assert!(status.contains("custom_localai/new-model"), "{status}");
    assert!(status.contains("tokens 0/262144"), "{status}");
    assert!(!status.contains("65536"), "{status}");

    client.stop(Duration::from_millis(200)).await;
}

fn custom_json_dir(goose_dir: &std::path::Path, models: serde_json::Value) {
    let custom_dir = goose_dir.join("custom_providers");
    std::fs::create_dir_all(&custom_dir).unwrap();
    let mut entry = serde_json::Map::new();
    entry.insert("name".into(), serde_json::json!("openai"));
    entry.insert("engine".into(), serde_json::json!("openai"));
    entry.insert("base_url".into(), serde_json::json!("http://127.0.0.1:9090/v1"));
    entry.insert("api_key_env".into(), serde_json::json!(""));
    entry.insert("models".into(), models);
    std::fs::write(
        custom_dir.join("openai.json"),
        serde_json::to_string_pretty(&entry).unwrap(),
    )
    .unwrap();
}

fn goose_config_with_provider(goose_dir: &std::path::Path) -> std::path::PathBuf {
    let config = goose_dir.join("config.yaml");
    std::fs::write(
        &config,
        "providers:\n  openai:\n    enabled: true\n    model: gpt-5\n",
    )
    .unwrap();
    config
}

#[tokio::test]
async fn model_menu_shows_edit_entry_and_custom_model_modalities() {
    let work = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let custom_json = goose_config_with_provider(goose_dir.path());
    custom_json_dir(
        goose_dir.path(),
        serde_json::json!([{
            "name": "local/qwen-tweaked",
            "context_limit": 65536,
            "modalities": ["text", "image"],
            "reasoning": true
        }]),
    );

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(work.path().to_path_buf())
            .with_goose_config_path(custom_json),
    );
    session.connect(work.path().to_string_lossy().as_ref()).await.unwrap();
    assert_eq!(app.lock().unwrap().provider(), "openai");

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/model").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        let items = a.choice_menu().unwrap().matching();
        assert!(items.iter().any(|item| item.value == "!edit"), "{items:?}");
        assert!(
            items.iter().any(|item| item.value == "local/qwen-tweaked"
                && item.description.as_deref() == Some("context: 65 536 · vision · reasoning · modalities: text,image")),
            "{items:?}"
        );
    }
    session.answer_choice(None);
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("model menu closes")
        .unwrap();

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn model_editor_context_preset_updates_provider_json() {
    let work = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let custom_json = goose_config_with_provider(goose_dir.path());
    custom_json_dir(
        goose_dir.path(),
        serde_json::json!([{
            "name": "local/qwen-tweaked",
            "context_limit": 65536,
            "modalities": ["text", "image"],
            "reasoning": true
        }]),
    );

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(work.path().to_path_buf())
            .with_goose_config_path(custom_json.clone()),
    );
    session.connect(work.path().to_string_lossy().as_ref()).await.unwrap();

    let json_path = goose_dir.path().join("custom_providers/openai.json");
    let read_json = || {
        serde_json::from_str::<serde_json::Value>(
            &std::fs::read_to_string(&json_path).unwrap(),
        )
        .unwrap()
    };

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/model").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("!edit".into()));

    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        let items = a.choice_menu().unwrap().matching();
        assert_eq!(a.choice_menu().unwrap().title(), "Edit model");
        assert!(items.iter().any(|item| item.value == "local/qwen-tweaked"), "{items:?}");
    }
    session.answer_choice(Some("local/qwen-tweaked".into()));

    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        assert_eq!(a.choice_menu().unwrap().title(), "Edit local/qwen-tweaked");
        let items = a.choice_menu().unwrap().matching();
        assert!(items.iter().any(|item| item.value == "context"), "{items:?}");
        assert!(items.iter().any(|item| item.value == "modalities"), "{items:?}");
        assert!(
            items.iter().any(|item| item.value == "reasoning" && item.label == "Reasoning: on"),
            "{items:?}"
        );
    }
    session.answer_choice(Some("context".into()));

    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        assert_eq!(a.choice_menu().unwrap().title(), "Context window");
        let items = a.choice_menu().unwrap().matching();
        // The stored value leads the list and is marked current.
        assert_eq!(items[0].value, "65536");
        assert!(items[0].label.contains("current"), "{}", items[0].label);
        assert!(items.iter().any(|item| item.value == "128000"), "{items:?}");
        assert!(items.iter().any(|item| item.value == "custom"), "{items:?}");
    }
    session.answer_choice(Some("128000".into()));

    wait_for(|| has_notice(&app, "context_limit: 128 000")).await;
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("edit flow completes")
        .unwrap();

    let models_value = read_json();
    let models_array = models_value["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "local/qwen-tweaked")
        .unwrap();
    assert_eq!(models_array["context_limit"], serde_json::json!(128000));
    assert_eq!(models_array["modalities"], serde_json::json!(["text", "image"]));
    assert_eq!(models_array["reasoning"], serde_json::json!(true));
    assert!(!has_notice(&app, "Could not update"));

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn model_editor_modalities_multiselect_updates_provider_json() {
    let work = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let custom_json = goose_config_with_provider(goose_dir.path());
    custom_json_dir(
        goose_dir.path(),
        serde_json::json!([{"name": "local/qwen-tweaked", "context_limit": 65536}]),
    );

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(work.path().to_path_buf())
            .with_goose_config_path(custom_json.clone()),
    );
    session.connect(work.path().to_string_lossy().as_ref()).await.unwrap();

    let json_path = goose_dir.path().join("custom_providers/openai.json");
    let read_json = || {
        serde_json::from_str::<serde_json::Value>(
            &std::fs::read_to_string(&json_path).unwrap(),
        )
        .unwrap()
    };

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/model").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("!edit".into()));
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("local/qwen-tweaked".into()));
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("modalities".into()));

    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        assert_eq!(a.choice_menu().unwrap().title(), "Modalities");
        assert!(a.choice_menu().unwrap().is_multi());
        let items = a.choice_menu().unwrap().matching();
        let values: Vec<&str> = items.iter().map(|item| item.value.as_str()).collect();
        assert_eq!(
            values,
            vec!["text", "image", "audio", "video", "documents"]
        );
    }
    // The multi chooser returns the checked values joined by newline.
    session.answer_choice(Some("text\nimage\naudio".into()));

    wait_for(|| has_notice(&app, "modalities: text, image, audio")).await;
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("modalities edit completes")
        .unwrap();

    let models_value = read_json();
    let models_array = models_value["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "local/qwen-tweaked")
        .unwrap();
    assert_eq!(
        models_array["modalities"],
        serde_json::json!(["text", "image", "audio"])
    );
    assert_eq!(models_array["supports_vision"], serde_json::json!(true));

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn model_editor_context_custom_prompt_overlay_updates_provider_json() {
    let work = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let custom_json = goose_config_with_provider(goose_dir.path());
    custom_json_dir(
        goose_dir.path(),
        serde_json::json!([{"name": "local/qwen-tweaked", "context_limit": 65536}]),
    );

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(work.path().to_path_buf())
            .with_goose_config_path(custom_json.clone()),
    );
    session.connect(work.path().to_string_lossy().as_ref()).await.unwrap();

    let json_path = goose_dir.path().join("custom_providers/openai.json");
    let read_json = || {
        serde_json::from_str::<serde_json::Value>(
            &std::fs::read_to_string(&json_path).unwrap(),
        )
        .unwrap()
    };

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/model").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("!edit".into()));
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("local/qwen-tweaked".into()));
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("context".into()));

    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("custom".into()));

    // The chooser closed and the free-text overlay is now awaiting the composer.
    wait_for(|| app.lock().unwrap().text_prompt_active()).await;
    session.answer_text_prompt(Some("200000"));

    wait_for(|| has_notice(&app, "context_limit: 200 000")).await;
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("custom context edit completes")
        .unwrap();

    let models_value = read_json();
    let models_array = models_value["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "local/qwen-tweaked")
        .unwrap();
    assert_eq!(models_array["context_limit"], serde_json::json!(200000));
    assert!(!app.lock().unwrap().text_prompt_active());

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn model_editor_text_prompt_cancel_does_not_change_provider_json() {
    let work = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let custom_json = goose_config_with_provider(goose_dir.path());
    custom_json_dir(
        goose_dir.path(),
        serde_json::json!([{"name": "local/qwen-tweaked", "context_limit": 65536}]),
    );

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(work.path().to_path_buf())
            .with_goose_config_path(custom_json.clone()),
    );
    session.connect(work.path().to_string_lossy().as_ref()).await.unwrap();

    let json_path = goose_dir.path().join("custom_providers/openai.json");
    let before = std::fs::read_to_string(&json_path).unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/model").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("!edit".into()));
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("local/qwen-tweaked".into()));
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("context".into()));

    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("custom".into()));

    wait_for(|| app.lock().unwrap().text_prompt_active()).await;
    session.cancel_text_prompt();

    wait_for(|| has_notice(&app, "Cancelled")).await;
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("cancelled context edit completes")
        .unwrap();
    assert_eq!(std::fs::read_to_string(&json_path).unwrap(), before);

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn model_editor_reasoning_toggle_updates_provider_json() {
    let work = tempfile::tempdir().unwrap();
    let goose_dir = tempfile::tempdir().unwrap();
    let custom_json = goose_config_with_provider(goose_dir.path());
    custom_json_dir(
        goose_dir.path(),
        serde_json::json!([{"name": "local/qwen-tweaked", "context_limit": 65536, "reasoning": true}]),
    );

    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(work.path().to_path_buf())
            .with_goose_config_path(custom_json.clone()),
    );
    session.connect(work.path().to_string_lossy().as_ref()).await.unwrap();

    let json_path = goose_dir.path().join("custom_providers/openai.json");
    let read_json = || {
        serde_json::from_str::<serde_json::Value>(
            &std::fs::read_to_string(&json_path).unwrap(),
        )
        .unwrap()
    };

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/model").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("!edit".into()));
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("local/qwen-tweaked".into()));
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    session.answer_choice(Some("reasoning".into()));

    wait_for(|| has_notice(&app, "reasoning: off")).await;
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("reasoning toggle completes")
        .unwrap();

    let models_value = read_json();
    let models_array = models_value["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "local/qwen-tweaked")
        .unwrap();
    assert!(models_array.get("reasoning").is_none());

    client.stop(Duration::from_millis(200)).await;
}

// ─── Local settings + Settings menu ─────────────────────────────────────────

#[tokio::test]
async fn initialize_capability_follows_tool_labels_setting() {
    let config_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        config_dir.path().join("config.json"),
        r#"{"tool_call_label_enrichment": false}"#,
    )
    .unwrap();
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = ChatSession::new(client.clone(), app.clone())
        .with_config_dir(config_dir.path().to_path_buf());
    session.connect("/tmp/work").await.unwrap();

    let log = read_log(&log);
    let init = log.iter().find(|m| m["method"] == "initialize").unwrap();
    assert_eq!(
        init["params"]["clientCapabilities"]["_meta"]["goose"]["toolCallLabelEnrichment"],
        false
    );
    assert_eq!(
        init["params"]["clientCapabilities"]["_meta"]["goose"]["customNotifications"],
        true
    );
    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn settings_menu_edits_local_settings_and_persists() {
    let projects = tempfile::tempdir().unwrap();
    let config_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        config_dir.path().join("config.json"),
        r#"{"default_mode": "no-worktree"}"#,
    )
    .unwrap();
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_projects_dir(projects.path().to_path_buf())
            .with_config_dir(config_dir.path().to_path_buf()),
    );
    session.connect("/tmp/work").await.unwrap();

    // /config → Configuration menu offers Settings.
    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/config").await }
    });
    wait_for(|| app.lock().unwrap().choice_menu().is_some()).await;
    {
        let a = app.lock().unwrap();
        let values: Vec<String> = a
            .choice_menu()
            .unwrap()
            .matching()
            .iter()
            .map(|item| item.value.clone())
            .collect();
        assert!(values.contains(&"settings".to_string()), "{values:?}");
    }
    session.answer_choice(Some("settings".into()));
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Settings")
            .unwrap_or(false)
    })
    .await;
    {
        let a = app.lock().unwrap();
        let menu = a.choice_menu().unwrap();
        let values: Vec<String> = menu.matching().iter().map(|i| i.value.clone()).collect();
        assert_eq!(
            values,
            vec!["tool_labels", "blocks", "steer", "wheel", "shift_wheel", "page", "cancel"]
        );
        let labels = menu.matching().into_iter().find(|i| i.value == "tool_labels").unwrap();
        assert!(labels.label.contains("on"), "{labels:?}");
        let steer = menu.matching().into_iter().find(|i| i.value == "steer").unwrap();
        assert!(steer.label.contains("on"), "{steer:?}");
        let wheel = menu.matching().into_iter().find(|i| i.value == "wheel").unwrap();
        assert!(wheel.label.contains("1 line"), "{wheel:?}");
        let shift = menu.matching().into_iter().find(|i| i.value == "shift_wheel").unwrap();
        assert!(shift.label.contains("3×"), "{shift:?}");
        let page = menu.matching().into_iter().find(|i| i.value == "page").unwrap();
        assert!(page.label.contains("page"), "{page:?}");
    }
    session.answer_choice(Some("tool_labels".into()));
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Tool titles")
            .unwrap_or(false)
    })
    .await;
    session.answer_choice(Some("off".into()));
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("settings menu finishes")
        .unwrap();

    let read_config = || -> Value {
        serde_json::from_str(
            &std::fs::read_to_string(config_dir.path().join("config.json")).unwrap(),
        )
        .unwrap()
    };
    assert_eq!(read_config()["tool_call_label_enrichment"], false);
    assert_eq!(read_config()["default_mode"], "no-worktree");
    assert!(
        has_notice(&app, "Tool titles: off"),
        "{:?}",
        notice_texts(&app)
    );

    // /settings opens the Settings menu directly.
    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/settings").await }
    });
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Settings")
            .unwrap_or(false)
    })
    .await;
    session.answer_choice(Some("blocks".into()));
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Block mode")
            .unwrap_or(false)
    })
    .await;
    {
        let a = app.lock().unwrap();
        let values: Vec<String> = a
            .choice_menu()
            .unwrap()
            .matching()
            .iter()
            .map(|item| item.value.clone())
            .collect();
        assert!(
            values.contains(&"open-without-tools".to_string()),
            "{values:?}"
        );
    }
    session.answer_choice(Some("open-without-tools".into()));
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("block mode saved")
        .unwrap();
    assert_eq!(read_config()["acp_blocks"], "open-without-tools");

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/settings").await }
    });
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Settings")
            .unwrap_or(false)
    })
    .await;
    session.answer_choice(Some("steer".into()));
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Steering")
            .unwrap_or(false)
    })
    .await;
    session.answer_choice(Some("off".into()));
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("steering saved")
        .unwrap();
    assert_eq!(read_config()["acp_steer"], false);
    assert_eq!(read_config()["default_mode"], "no-worktree");

    // Wheel step: applies immediately and persists.
    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/settings").await }
    });
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Settings")
            .unwrap_or(false)
    })
    .await;
    session.answer_choice(Some("wheel".into()));
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Wheel step")
            .unwrap_or(false)
    })
    .await;
    {
        let a = app.lock().unwrap();
        let values: Vec<String> = a
            .choice_menu()
            .unwrap()
            .matching()
            .iter()
            .map(|item| item.value.clone())
            .collect();
        assert_eq!(values, vec!["1", "2", "3", "cancel"]);
    }
    session.answer_choice(Some("3".into()));
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("wheel step saved")
        .unwrap();
    assert_eq!(read_config()["scroll_wheel_lines"], 3);
    assert_eq!(app.lock().unwrap().scroll_wheel_lines(), 3);
    assert!(has_notice(&app, "Wheel step: 3 lines"), "{:?}", notice_texts(&app));

    // Shift+wheel multiplier: applies immediately and persists.
    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/settings").await }
    });
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Settings")
            .unwrap_or(false)
    })
    .await;
    session.answer_choice(Some("shift_wheel".into()));
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Shift+wheel")
            .unwrap_or(false)
    })
    .await;
    {
        let a = app.lock().unwrap();
        let values: Vec<String> = a
            .choice_menu()
            .unwrap()
            .matching()
            .iter()
            .map(|item| item.value.clone())
            .collect();
        assert_eq!(values, vec!["3", "5", "cancel"]);
    }
    session.answer_choice(Some("5".into()));
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("shift wheel step saved")
        .unwrap();
    assert_eq!(read_config()["scroll_shift_multiplier"], 5);
    assert_eq!(app.lock().unwrap().scroll_shift_multiplier(), 5);
    assert!(has_notice(&app, "Shift+wheel: 5×"), "{:?}", notice_texts(&app));

    // Page step: whole page (default) or fixed lines; applies immediately.
    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("/settings").await }
    });
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Settings")
            .unwrap_or(false)
    })
    .await;
    session.answer_choice(Some("page".into()));
    wait_for(|| {
        app.lock()
            .unwrap()
            .choice_menu()
            .map(|menu| menu.title() == "Page step")
            .unwrap_or(false)
    })
    .await;
    session.answer_choice(Some("10".into()));
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("page step saved")
        .unwrap();
    assert_eq!(read_config()["scroll_page"], 10);
    assert_eq!(
        app.lock().unwrap().scroll_page(),
        rossii::rossii_config::ScrollPage::Lines(10)
    );
    assert!(has_notice(&app, "Page step: 10 lines"), "{:?}", notice_texts(&app));

    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn scroll_settings_are_applied_on_connect() {
    let config_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        config_dir.path().join("config.json"),
        r#"{"scroll_wheel_lines":2,"scroll_shift_multiplier":5,"scroll_page":20}"#,
    )
    .unwrap();
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = ChatSession::new(client.clone(), app.clone())
        .with_config_dir(config_dir.path().to_path_buf());
    session.connect("/tmp/work").await.unwrap();

    let a = app.lock().unwrap();
    assert_eq!(a.scroll_wheel_lines(), 2);
    assert_eq!(a.scroll_shift_multiplier(), 5);
    assert_eq!(
        a.scroll_page(),
        rossii::rossii_config::ScrollPage::Lines(20)
    );
    drop(a);
    client.stop(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn steering_can_be_disabled_via_settings_file() {
    let config_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        config_dir.path().join("config.json"),
        r#"{"acp_steer": false}"#,
    )
    .unwrap();
    let (_dir, path, log) = spawn_agent();
    let client = Arc::new(AcpClient::spawn(options(&path, &log)).unwrap());
    let app = Arc::new(Mutex::new(ChatApp::new(BlockMode::Closed)));
    let session = Arc::new(
        ChatSession::new(client.clone(), app.clone())
            .with_config_dir(config_dir.path().to_path_buf()),
    );
    session.connect("/tmp/work").await.unwrap();

    let submitter = tokio::spawn({
        let session = session.clone();
        async move { session.submit("steerable prompt").await }
    });
    wait_for(|| {
        let a = app.lock().unwrap();
        a.transcript().is_busy() && a.transcript().active_run_id() == Some("run-1")
    })
    .await;

    session.submit("extra context").await;
    assert!(
        !app.lock()
            .unwrap()
            .transcript()
            .entries()
            .iter()
            .any(|entry| match entry {
                Entry::Steer { .. } => true,
                Entry::UserLine { text } => text == "extra context",
                _ => false,
            }),
        "no steer line when steering is off"
    );
    assert!(has_notice(&app, "Steering is off"), "{:?}", notice_texts(&app));
    assert_eq!(
        app.lock().unwrap().composer().text(),
        "extra context",
        "the draft goes back to the composer"
    );

    session.cancel().await;
    tokio::time::timeout(Duration::from_secs(3), submitter)
        .await
        .expect("turn should finish")
        .unwrap();
    let log = read_log(&log);
    assert!(
        !log.iter().any(|m| m["method"] == "_goose/unstable/session/steer"),
        "steering disabled: no steer request"
    );
    client.stop(Duration::from_millis(200)).await;
}
