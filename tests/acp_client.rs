//! Integration tests for the ACP client transport (`src/acp/client.rs`).
//!
//! Each test spawns a tiny fake ACP agent written in python3: no goose, no
//! provider, no terminal. Real stdio/process lifecycle is exercised.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use rossii::acp::{AcpClient, AcpClientOptions, AcpError, PromptHandlers};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::mpsc;

fn script(source: &str) -> (TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent.py");
    std::fs::write(&path, source).unwrap();
    (dir, path.to_string_lossy().into_owned())
}

fn fake_options(path: &str) -> AcpClientOptions {
    AcpClientOptions {
        bin: "python3".into(),
        args: vec!["-u".into(), path.into()],
        ..Default::default()
    }
}

fn spawn_py(source: &str) -> (TempDir, AcpClient) {
    let (dir, path) = script(source);
    let client = AcpClient::spawn(fake_options(&path)).expect("fake agent should spawn");
    (dir, client)
}

// ─── 1. initialize handshake ────────────────────────────────────────────────

const AGENT_INIT: &str = r#"
import sys, json

def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": msg["id"],
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": True},
                "echo": msg,
            },
        })
"#;

#[tokio::test]
async fn initialize_handshake() {
    let (_dir, client) = spawn_py(AGENT_INIT);
    assert!(!client.closed());

    let caps = json!({"fs": {"readTextFile": true}});
    let info = client.initialize(caps.clone()).await.unwrap();

    assert_eq!(info["protocolVersion"], 1);
    assert_eq!(info["agentCapabilities"]["loadSession"], true);
    assert!(client.supports_load_session());

    // Wire shape of our request.
    let echo = &info["echo"];
    assert_eq!(echo["jsonrpc"], "2.0");
    assert_eq!(echo["params"]["protocolVersion"], 1);
    assert_eq!(echo["params"]["clientCapabilities"], caps);

    client.stop(Duration::from_millis(500)).await;
}

// ─── 2. out-of-order responses ──────────────────────────────────────────────

const AGENT_OUT_OF_ORDER: &str = r#"
import sys, json

def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

buf = []
for line in sys.stdin:
    msg = json.loads(line)
    if "id" in msg and "method" in msg:
        buf.append(msg)
        if len(buf) == 2:
            for m in reversed(buf):
                send({
                    "jsonrpc": "2.0",
                    "id": m["id"],
                    "result": {"method": m["method"], "n": m.get("params", {}).get("n")},
                })
            buf = []
"#;

#[tokio::test]
async fn responses_are_matched_by_id_not_order() {
    let (_dir, client) = spawn_py(AGENT_OUT_OF_ORDER);
    let (a, b) = tokio::join!(
        client.request("first", json!({"n": 1}), Some(Duration::from_secs(5))),
        client.request("second", json!({"n": 2}), Some(Duration::from_secs(5))),
    );
    let a = a.unwrap();
    let b = b.unwrap();
    assert_eq!(a["method"], "first");
    assert_eq!(a["n"], 1);
    assert_eq!(b["method"], "second");
    assert_eq!(b["n"], 2);
    assert_ne!(a["n"], b["n"]);
}

// ─── 3. notification routing ────────────────────────────────────────────────

const AGENT_NOTIFY: &str = r#"
import sys, json

def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "hi"},
                },
            },
        })
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"protocolVersion": 1}})
"#;

#[tokio::test]
async fn session_update_notifications_reach_callback() {
    let (_dir, client) = spawn_py(AGENT_NOTIFY);
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    client.on_update(Arc::new(move |params| {
        let _ = tx.send(params);
    }));

    client.initialize(json!({})).await.unwrap();
    let params = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("notification must arrive")
        .unwrap();
    assert_eq!(params["sessionId"], "s1");
    assert_eq!(params["update"]["sessionUpdate"], "agent_message_chunk");
    assert_eq!(params["update"]["content"]["text"], "hi");
}

// ─── 4. framing across chunk boundaries ─────────────────────────────────────

const AGENT_SPLIT_LINE: &str = r#"
import sys, json, time

def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

line = sys.stdin.readline()
msg = json.loads(line)
raw = json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": {"split": "ok"}}) + "\n"
sys.stdout.write(raw[:10])
sys.stdout.flush()
time.sleep(0.05)
sys.stdout.write(raw[10:])
sys.stdout.flush()
"#;

#[tokio::test]
async fn response_split_across_chunks_is_reassembled() {
    let (_dir, client) = spawn_py(AGENT_SPLIT_LINE);
    let result = client.initialize(json!({})).await.unwrap();
    assert_eq!(result["split"], "ok");
}

// ─── 5. agent → client request: permission ──────────────────────────────────

const AGENT_PERMISSION: &str = r#"
import sys, json

def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": 77,
            "method": "session/request_permission",
            "params": {
                "sessionId": "s1",
                "toolCall": {"title": "run"},
                "options": [{"optionId": "allow", "name": "Allow"}],
            },
        })
        response = json.loads(sys.stdin.readline())
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"permissionResponse": response}})
"#;

struct PermissionHandler {
    seen: Mutex<Option<Value>>,
}

#[async_trait]
impl PromptHandlers for PermissionHandler {
    async fn request_permission(&self, params: Value) -> Result<Value, AcpError> {
        *self.seen.lock().unwrap() = Some(params);
        Ok(json!({"outcome": {"outcome": "selected", "optionId": "allow"}}))
    }
}

#[tokio::test]
async fn agent_request_permission_is_answered() {
    let (_dir, client) = spawn_py(AGENT_PERMISSION);
    let handler = Arc::new(PermissionHandler {
        seen: Mutex::new(None),
    });
    client.set_prompt_handlers(handler.clone());

    let result = client.initialize(json!({})).await.unwrap();
    let seen = handler.seen.lock().unwrap().clone().expect("handler called");
    assert_eq!(seen["toolCall"]["title"], "run");

    let response = &result["permissionResponse"];
    assert_eq!(response["jsonrpc"], "2.0");
    assert_eq!(response["id"], 77);
    assert_eq!(response["result"]["outcome"]["outcome"], "selected");
    assert_eq!(response["result"]["outcome"]["optionId"], "allow");
}

// ─── 6. handler errors become JSON-RPC errors ───────────────────────────────

const AGENT_WEIRD_REQUESTS: &str = r#"
import sys, json

def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        send({"jsonrpc": "2.0", "id": 55, "method": "weird/method", "params": {}})
        a = json.loads(sys.stdin.readline())
        send({"jsonrpc": "2.0", "id": 56, "method": "fs/read_text_file", "params": {"path": "/x"}})
        b = json.loads(sys.stdin.readline())
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"responses": [a, b]}})
"#;

struct BareHandlers;

#[async_trait]
impl PromptHandlers for BareHandlers {}

#[tokio::test]
async fn handler_error_is_sent_back_as_jsonrpc_error() {
    let (_dir, client) = spawn_py(AGENT_WEIRD_REQUESTS);
    client.set_prompt_handlers(Arc::new(BareHandlers));

    let result = client.initialize(json!({})).await.unwrap();
    let responses = result["responses"].as_array().unwrap();
    assert_eq!(responses.len(), 2);

    assert_eq!(responses[0]["id"], 55);
    assert_eq!(responses[0]["error"]["code"], -32603);
    assert!(
        responses[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("method not found: weird/method"),
        "unexpected message: {}",
        responses[0]["error"]["message"]
    );

    assert_eq!(responses[1]["id"], 56);
    assert_eq!(responses[1]["error"]["code"], -32603);
    assert!(
        responses[1]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("fs.readTextFile not supported"),
        "unexpected message: {}",
        responses[1]["error"]["message"]
    );
}

#[tokio::test]
async fn agent_request_without_handlers_gets_error() {
    let (_dir, client) = spawn_py(AGENT_WEIRD_REQUESTS);
    let result = client.initialize(json!({})).await.unwrap();
    let responses = result["responses"].as_array().unwrap();
    assert_eq!(responses[0]["error"]["code"], -32603);
    assert!(
        responses[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no handlers registered")
    );
}

// ─── 7. timeouts and session/cancel ─────────────────────────────────────────

const AGENT_TIMEOUTS: &str = r#"
import sys, json

def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

cancels = []
for line in sys.stdin:
    msg = json.loads(line)
    method = msg.get("method")
    if method == "session/prompt":
        continue
    if method == "session/cancel":
        cancels.append(msg.get("params"))
        continue
    if method == "slow":
        continue
    if method == "test/seen":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"cancels": cancels}})
"#;

#[tokio::test]
async fn prompt_timeout_sends_session_cancel() {
    let (_dir, client) = spawn_py(AGENT_TIMEOUTS);

    let err = client
        .prompt(
            "s1",
            json!([{"type": "text", "text": "hi"}]),
            Some(Duration::from_millis(100)),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AcpError::Timeout(ref m) if m == "session/prompt"), "{err}");

    let seen = client
        .request("test/seen", json!({}), Some(Duration::from_secs(2)))
        .await
        .unwrap();
    let cancels = seen["cancels"].as_array().unwrap();
    assert_eq!(cancels.len(), 1);
    assert_eq!(cancels[0], json!({"sessionId": "s1"}));

    // A generic request timeout must NOT send session/cancel.
    let err = client
        .request("slow", json!({}), Some(Duration::from_millis(100)))
        .await
        .unwrap_err();
    assert!(matches!(err, AcpError::Timeout(ref m) if m == "slow"), "{err}");

    let seen = client
        .request("test/seen", json!({}), Some(Duration::from_secs(2)))
        .await
        .unwrap();
    assert_eq!(seen["cancels"].as_array().unwrap().len(), 1);
}

// ─── 8. stderr line buffering ───────────────────────────────────────────────

const AGENT_STDERR: &str = r#"
import sys, json, time

def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

sys.stderr.write("part1")
sys.stderr.flush()
time.sleep(0.05)
sys.stderr.write("part2\nnext line\n\n")
sys.stderr.flush()

for line in sys.stdin:
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"protocolVersion": 1}})
"#;

#[tokio::test]
async fn stderr_partial_chunks_are_joined_into_lines() {
    let (dir, path) = script(AGENT_STDERR);
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let options = AcpClientOptions {
        on_stderr: Some(Arc::new(move |line| {
            let _ = tx.send(line);
        })),
        ..fake_options(&path)
    };
    let client = AcpClient::spawn(options).unwrap();
    let _dir = dir;

    client.initialize(json!({})).await.unwrap();

    let mut lines = vec![];
    for _ in 0..2 {
        let line = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("stderr line must arrive")
            .unwrap();
        lines.push(line);
    }
    assert_eq!(lines, vec!["part1part2".to_string(), "next line".to_string()]);
}

// ─── 9. non-JSON stdout line ────────────────────────────────────────────────

const AGENT_GARBAGE_STDOUT: &str = r#"
import sys, json

def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

sys.stdout.write("not json at all\n")
sys.stdout.flush()

for line in sys.stdin:
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"protocolVersion": 1}})
"#;

#[tokio::test]
async fn non_json_stdout_line_is_reported_but_not_fatal() {
    let (dir, path) = script(AGENT_GARBAGE_STDOUT);
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let options = AcpClientOptions {
        on_stderr: Some(Arc::new(move |line| {
            let _ = tx.send(line);
        })),
        ..fake_options(&path)
    };
    let client = AcpClient::spawn(options).unwrap();
    let _dir = dir;

    let result = client.initialize(json!({})).await.unwrap();
    assert_eq!(result["protocolVersion"], 1);

    let line = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("diagnostic must arrive")
        .unwrap();
    assert!(line.starts_with("[acp] non-JSON stdout line: "), "{line}");
    assert!(line.contains("not json at all"), "{line}");
}

// ─── 10. agent exit fails pending requests ──────────────────────────────────

const AGENT_EXITS: &str = r#"
import sys
sys.stdin.readline()
sys.exit(3)
"#;

#[tokio::test]
async fn agent_exit_fails_pending_requests_and_calls_on_exit() {
    let (dir, path) = script(AGENT_EXITS);
    let (tx, mut rx) = mpsc::unbounded_channel::<Option<i32>>();
    let options = AcpClientOptions {
        on_exit: Some(Arc::new(move |code| {
            let _ = tx.send(code);
        })),
        ..fake_options(&path)
    };
    let client = AcpClient::spawn(options).unwrap();
    let _dir = dir;

    let err = client.initialize(json!({})).await.unwrap_err();
    match err {
        AcpError::TransportClosed(msg) => assert!(msg.contains("exited (code 3)"), "{msg}"),
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(client.closed());

    let code = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("on_exit must be called")
        .unwrap();
    assert_eq!(code, Some(3));

    // Subsequent requests fail fast instead of hanging.
    let err = client
        .request("initialize", json!({}), Some(Duration::from_millis(200)))
        .await
        .unwrap_err();
    assert!(matches!(err, AcpError::TransportClosed(_)), "{err:?}");
}

// ─── 11. spawn failure ──────────────────────────────────────────────────────

#[tokio::test]
async fn spawn_failure_is_an_error() {
    let options = AcpClientOptions {
        bin: "/nonexistent/rossii-agent-xyz".into(),
        args: vec![],
        ..Default::default()
    };
    let err = AcpClient::spawn(options).unwrap_err();
    assert!(matches!(err, AcpError::Spawn(_)), "{err:?}");
}

// ─── 12. stop(): graceful and forced ────────────────────────────────────────

const AGENT_GRACEFUL_STOP: &str = r#"
import sys, json

def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"protocolVersion": 1}})
"#;

#[tokio::test]
async fn stop_closes_stdin_and_rejects_later_requests() {
    let (_dir, client) = spawn_py(AGENT_GRACEFUL_STOP);
    client.initialize(json!({})).await.unwrap();

    let started = Instant::now();
    client.stop(Duration::from_secs(2)).await;
    assert!(started.elapsed() < Duration::from_secs(1), "graceful stop should be fast");
    assert!(client.closed());

    let err = client
        .request("initialize", json!({}), Some(Duration::from_millis(200)))
        .await
        .unwrap_err();
    assert!(matches!(err, AcpError::Stopped), "{err:?}");
}

const AGENT_IGNORES_EOF: &str = r#"
import sys, json, time

def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"protocolVersion": 1}})
        break

time.sleep(60)
"#;

#[tokio::test]
async fn stop_kills_an_agent_that_ignores_stdin_close() {
    let (_dir, client) = spawn_py(AGENT_IGNORES_EOF);
    client.initialize(json!({})).await.unwrap();

    let started = Instant::now();
    client.stop(Duration::from_millis(150)).await;
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(140), "should wait before killing: {elapsed:?}");
    assert!(elapsed < Duration::from_secs(2), "should not hang: {elapsed:?}");
    assert!(client.closed());
}
