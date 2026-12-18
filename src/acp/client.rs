//! ACP client — JSON-RPC 2.0 over stdio (NDJSON), spawned `goose acp` agent.
//!
//! Responsibilities:
//!  - Framing: one JSON message per line on the agent's stdout, ours on stdin
//!  - Requests with ids and a pending-response map (optional per-request timeout)
//!  - Routing of agent→client requests (`fs/*`, `session/request_permission`)
//!    to registered handlers, agent→client notifications to `on_update`
//!  - Lifecycle: spawn → initialize → session/new|load → prompt ⇄ updates → cancel

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, RwLock as StdRwLock};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStderr, ChildStdout, Command};
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};

/// JSON-RPC error codes used by ACP.
const ERR_INTERNAL: i64 = -32603;

pub type UpdateCallback = Arc<dyn Fn(Value) + Send + Sync>;

#[derive(Debug, Clone, PartialEq)]
pub enum AcpError {
    Spawn(String),
    Io(String),
    Timeout(String),
    TransportClosed(String),
    Stopped,
    Rpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    Handler(String),
}

impl fmt::Display for AcpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AcpError::Spawn(m) => write!(f, "failed to spawn acp agent: {m}"),
            AcpError::Io(m) => write!(f, "acp io error: {m}"),
            AcpError::Timeout(m) => write!(f, "acp request timeout: {m}"),
            AcpError::TransportClosed(m) => write!(f, "acp transport closed: {m}"),
            AcpError::Stopped => write!(f, "acp client stopped"),
            AcpError::Rpc { code, message, data } => match data {
                Some(d) => write!(f, "{message} (code {code}): {d}"),
                None => write!(f, "{message} (code {code})"),
            },
            AcpError::Handler(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for AcpError {}

pub struct AcpClientOptions {
    /// Binary to run; default `goose`.
    pub bin: String,
    /// Full argument list after the binary; default `["acp"]`.
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Extra environment variables (the process inherits the current env).
    pub env: Vec<(String, String)>,
    /// Called for every complete line the agent prints on stderr.
    pub on_stderr: Option<Arc<dyn Fn(String) + Send + Sync>>,
    /// Called when the agent process exits (or fails to spawn).
    pub on_exit: Option<Arc<dyn Fn(Option<i32>) + Send + Sync>>,
}

impl Default for AcpClientOptions {
    fn default() -> Self {
        Self {
            bin: "goose".into(),
            args: vec!["acp".into()],
            cwd: None,
            env: Vec::new(),
            on_stderr: None,
            on_exit: None,
        }
    }
}

/// Agent → client request handlers. Register before `initialize` so capability
/// negotiation matches what we can actually serve.
#[async_trait]
pub trait PromptHandlers: Send + Sync {
    async fn request_permission(&self, _params: Value) -> Result<Value, AcpError> {
        Err(AcpError::Handler(
            "session/request_permission not supported".into(),
        ))
    }

    async fn read_text_file(&self, _params: Value) -> Result<Value, AcpError> {
        Err(AcpError::Handler(
            "fs.readTextFile not supported by client".into(),
        ))
    }

    async fn write_text_file(&self, _params: Value) -> Result<Value, AcpError> {
        Err(AcpError::Handler(
            "fs.writeTextFile not supported by client".into(),
        ))
    }

    async fn on_request(&self, method: &str, _params: Value) -> Result<Value, AcpError> {
        Err(AcpError::Handler(format!("method not found: {method}")))
    }
}

/// Minimal request interface used by higher-level modules and tests.
#[async_trait]
pub trait RequestClient: Send + Sync {
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
    ) -> Result<Value, AcpError>;
}

#[async_trait]
impl RequestClient for AcpClient {
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
    ) -> Result<Value, AcpError> {
        AcpClient::request(self, method, params, timeout).await
    }
}

struct PendingEntry {
    tx: oneshot::Sender<Result<Value, AcpError>>,
}

enum ChildCommand {
    Stop {
        timeout: Duration,
        done: oneshot::Sender<()>,
    },
}

struct Inner {
    next_id: AtomicU64,
    pending: StdMutex<HashMap<u64, PendingEntry>>,
    stdin: AsyncMutex<Option<ChildStdin>>,
    exiting: AtomicBool,
    exited: AtomicBool,
    update_cb: StdRwLock<Option<UpdateCallback>>,
    prompt_handlers: StdRwLock<Option<Arc<dyn PromptHandlers>>>,
    agent_info: StdMutex<Option<Value>>,
    on_stderr: StdRwLock<Option<Arc<dyn Fn(String) + Send + Sync>>>,
    on_exit: StdRwLock<Option<Arc<dyn Fn(Option<i32>) + Send + Sync>>>,
}

impl Inner {
    fn emit_stderr(&self, line: String) {
        let cb = self
            .on_stderr
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(cb) = cb {
            cb(line);
        }
    }

    fn fail_pending(&self, error: AcpError) {
        let entries: Vec<PendingEntry> = {
            let mut pending = self.pending.lock().unwrap();
            pending.drain().map(|(_, entry)| entry).collect()
        };
        for entry in entries {
            let _ = entry.tx.send(Err(error.clone()));
        }
    }

    fn handle_exit(&self, code: Option<i32>) {
        self.exited.store(true, Ordering::SeqCst);
        if !self.exiting.load(Ordering::SeqCst) {
            let cb = self
                .on_exit
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            if let Some(cb) = cb {
                cb(code);
            }
        }
        let code_str = code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "null".to_string());
        self.fail_pending(AcpError::TransportClosed(format!(
            "goose acp exited (code {code_str})"
        )));
    }

    async fn send_message(&self, msg: &Value) -> Result<(), AcpError> {
        if self.exiting.load(Ordering::SeqCst) {
            return Err(AcpError::Stopped);
        }
        if self.exited.load(Ordering::SeqCst) {
            return Err(AcpError::TransportClosed("agent exited".into()));
        }
        let line = serde_json::to_string(msg).map_err(|e| AcpError::Io(e.to_string()))?;
        let mut guard = self.stdin.lock().await;
        let Some(stdin) = guard.as_mut() else {
            return Err(AcpError::TransportClosed("stdin closed".into()));
        };
        let write = async {
            stdin.write_all(line.as_bytes()).await?;
            stdin.write_all(b"\n").await?;
            stdin.flush().await
        };
        write
            .await
            .map_err(|e| AcpError::TransportClosed(format!("write failed: {e}")))
    }

    async fn respond_ok(&self, id: Value, result: Value) -> Result<(), AcpError> {
        self.send_message(&json!({"jsonrpc": "2.0", "id": id, "result": result}))
            .await
    }

    async fn respond_error(&self, id: Value, code: i64, message: &str) -> Result<(), AcpError> {
        self.send_message(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": code, "message": message},
        }))
        .await
    }

    async fn route_server_request(&self, method: &str, params: Value) -> Result<Value, AcpError> {
        let handlers: Option<Arc<dyn PromptHandlers>> = {
            let guard = self.prompt_handlers.read().unwrap();
            guard.as_ref().map(Arc::clone)
        };
        let Some(handlers) = handlers else {
            return Err(AcpError::Handler("no handlers registered".into()));
        };
        match method {
            "session/request_permission" => handlers.request_permission(params).await,
            "fs/read_text_file" => handlers.read_text_file(params).await,
            "fs/write_text_file" => handlers.write_text_file(params).await,
            other => handlers.on_request(other, params).await,
        }
    }

    fn dispatch_line(self: &Arc<Self>, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let msg: Value = match serde_json::from_str(line) {
            Ok(msg) => msg,
            Err(_) => {
                let preview: String = line.chars().take(200).collect();
                self.emit_stderr(format!("[acp] non-JSON stdout line: {preview}"));
                return;
            }
        };

        let id = msg.get("id").cloned();
        let is_response = msg.get("result").is_some() || msg.get("error").is_some();
        if is_response && id.is_some() {
            let Some(id_num) = id.and_then(|v| v.as_u64()) else {
                return;
            };
            let entry = self.pending.lock().unwrap().remove(&id_num);
            if let Some(entry) = entry {
                if let Some(err) = msg.get("error") {
                    let code = err.get("code").and_then(Value::as_i64).unwrap_or(ERR_INTERNAL);
                    let message = err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown error")
                        .to_string();
                    let data = err.get("data").cloned();
                    let _ = entry.tx.send(Err(AcpError::Rpc {
                        code,
                        message,
                        data,
                    }));
                } else {
                    let result = msg.get("result").cloned().unwrap_or(Value::Null);
                    let _ = entry.tx.send(Ok(result));
                }
            }
            return;
        }

        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            return;
        };
        let method = method.to_string();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);

        if let Some(id) = id {
            // Agent → client request; must be answered.
            let inner = Arc::clone(self);
            tokio::spawn(async move {
                match inner.route_server_request(&method, params).await {
                    Ok(result) => {
                        if let Err(e) = inner.respond_ok(id, result).await {
                            inner.emit_stderr(format!("[acp] failed to answer {method}: {e}"));
                        }
                    }
                    Err(e) => {
                        if let Err(e2) = inner.respond_error(id, ERR_INTERNAL, &e.to_string()).await
                        {
                            inner.emit_stderr(format!("[acp] failed to answer {method}: {e2}"));
                        }
                    }
                }
            });
            return;
        }

        // Agent → client notification.
        if method == "session/update" {
            let cb = {
                let guard = self.update_cb.read().unwrap();
                guard.as_ref().map(Arc::clone)
            };
            if let Some(cb) = cb {
                cb(params);
            }
        }
    }
}

async fn read_stdout(inner: Arc<Inner>, stdout: ChildStdout) {
    let mut lines = BufReader::new(stdout).lines();
    loop {
        match lines.next_line().await {
            Ok(Some(line)) => inner.dispatch_line(&line),
            Ok(None) => break,
            Err(e) => {
                inner.emit_stderr(format!("[acp] stdout read error: {e}"));
                break;
            }
        }
    }
}

async fn read_stderr(inner: Arc<Inner>, stderr: ChildStderr) {
    let mut lines = BufReader::new(stderr).lines();
    loop {
        match lines.next_line().await {
            Ok(Some(line)) => {
                if !line.trim().is_empty() {
                    inner.emit_stderr(line);
                }
            }
            Ok(None) => break,
            Err(_) => break,
        }
    }
}

async fn watch_child(
    inner: Arc<Inner>,
    mut child: Child,
    mut commands: mpsc::UnboundedReceiver<ChildCommand>,
) {
    loop {
        tokio::select! {
            status = child.wait() => {
                let code = status.ok().and_then(|s| s.code());
                inner.handle_exit(code);
                return;
            }
            command = commands.recv() => {
                match command {
                    Some(ChildCommand::Stop { timeout, done }) => {
                        match tokio::time::timeout(timeout, child.wait()).await {
                            Ok(status) => {
                                let code = status.ok().and_then(|s| s.code());
                                inner.handle_exit(code);
                            }
                            Err(_) => {
                                let _ = child.start_kill();
                                let status = child.wait().await;
                                let code = status.ok().and_then(|s| s.code());
                                inner.handle_exit(code);
                            }
                        }
                        let _ = done.send(());
                        return;
                    }
                    None => {
                        // The client handle was dropped without stop(): do not
                        // leak the agent process.
                        let _ = child.start_kill();
                        let _ = child.wait().await;
                        return;
                    }
                }
            }
        }
    }
}

pub struct AcpClient {
    inner: Arc<Inner>,
    child_tx: mpsc::UnboundedSender<ChildCommand>,
}

impl fmt::Debug for AcpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcpClient").finish()
    }
}

impl AcpClient {
    /// Spawn the agent process and wire the transport. Does not send `initialize`.
    pub fn spawn(opts: AcpClientOptions) -> Result<AcpClient, AcpError> {
        let mut command = Command::new(&opts.bin);
        command
            .args(&opts.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(cwd) = &opts.cwd {
            command.current_dir(cwd);
        }
        for (key, value) in &opts.env {
            command.env(key, value);
        }

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(e) => {
                if let Some(cb) = &opts.on_exit {
                    cb(None);
                }
                return Err(AcpError::Spawn(format!(
                    "failed to start {} acp: {e}",
                    opts.bin
                )));
            }
        };

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AcpError::Spawn("agent stdout is not piped".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| AcpError::Spawn("agent stderr is not piped".into()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AcpError::Spawn("agent stdin is not piped".into()))?;

        let (child_tx, child_rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            next_id: AtomicU64::new(1),
            pending: StdMutex::new(HashMap::new()),
            stdin: AsyncMutex::new(Some(stdin)),
            exiting: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            update_cb: StdRwLock::new(None),
            prompt_handlers: StdRwLock::new(None),
            agent_info: StdMutex::new(None),
            on_stderr: StdRwLock::new(opts.on_stderr),
            on_exit: StdRwLock::new(opts.on_exit),
        });

        tokio::spawn(read_stdout(Arc::clone(&inner), stdout));
        tokio::spawn(read_stderr(Arc::clone(&inner), stderr));
        tokio::spawn(watch_child(Arc::clone(&inner), child, child_rx));

        Ok(AcpClient { inner, child_tx })
    }

    /// True once the transport cannot deliver anything (exit/stop/spawn error).
    pub fn closed(&self) -> bool {
        self.inner.exiting.load(Ordering::SeqCst) || self.inner.exited.load(Ordering::SeqCst)
    }

    pub fn on_update(&self, cb: UpdateCallback) {
        *self.inner.update_cb.write().unwrap() = Some(cb);
    }

    pub fn set_prompt_handlers(&self, handlers: Arc<dyn PromptHandlers>) {
        *self.inner.prompt_handlers.write().unwrap() = Some(handlers);
    }

    /// Register or replace the stderr line callback after spawn.
    pub fn set_on_stderr(&self, cb: Arc<dyn Fn(String) + Send + Sync>) {
        *self
            .inner
            .on_stderr
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(cb);
    }

    /// Register or replace the unexpected-exit callback after spawn.
    pub fn set_on_exit(&self, cb: Arc<dyn Fn(Option<i32>) + Send + Sync>) {
        *self
            .inner
            .on_exit
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(cb);
    }

    /// Send a JSON-RPC request. `timeout == None` means wait forever.
    ///
    /// A timed-out `session/prompt` also sends `session/cancel` — otherwise the
    /// agent keeps working on a request nobody is waiting for.
    pub async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
    ) -> Result<Value, AcpError> {
        if self.inner.exiting.load(Ordering::SeqCst) {
            return Err(AcpError::Stopped);
        }
        if self.inner.exited.load(Ordering::SeqCst) {
            return Err(AcpError::TransportClosed("agent exited".into()));
        }

        let cancel_session = if method == "session/prompt" {
            params
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::to_string)
        } else {
            None
        };

        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.inner
            .pending
            .lock()
            .unwrap()
            .insert(id, PendingEntry { tx });

        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if let Err(e) = self.inner.send_message(&msg).await {
            self.inner.pending.lock().unwrap().remove(&id);
            return Err(e);
        }

        let outcome = match timeout {
            Some(limit) => match tokio::time::timeout(limit, rx).await {
                Ok(result) => result,
                Err(_) => {
                    self.inner.pending.lock().unwrap().remove(&id);
                    if let Some(session_id) = cancel_session {
                        let _ = self
                            .notify("session/cancel", json!({ "sessionId": session_id }))
                            .await;
                    }
                    return Err(AcpError::Timeout(method.to_string()));
                }
            },
            None => rx.await,
        };

        match outcome {
            Ok(result) => result,
            Err(_) => Err(AcpError::TransportClosed(
                "response channel closed".into(),
            )),
        }
    }

    pub async fn notify(&self, method: &str, params: Value) -> Result<(), AcpError> {
        self.inner
            .send_message(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .await
    }

    pub async fn initialize(&self, client_capabilities: Value) -> Result<Value, AcpError> {
        let result = self
            .request(
                "initialize",
                json!({"protocolVersion": 1, "clientCapabilities": client_capabilities}),
                Some(Duration::from_secs(30)),
            )
            .await?;
        *self.inner.agent_info.lock().unwrap() = Some(result.clone());
        Ok(result)
    }

    pub fn supports_load_session(&self) -> bool {
        self.inner
            .agent_info
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|info| info.get("agentCapabilities"))
            .and_then(|caps| caps.get("loadSession"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub async fn new_session(&self, req: Value) -> Result<Value, AcpError> {
        // MCP servers may need to download packages (npx/uvx) before answering.
        self.request("session/new", req, Some(Duration::from_secs(120)))
            .await
    }

    pub async fn load_session(&self, req: Value) -> Result<Value, AcpError> {
        // Session updates (history replay) arrive via on_update while awaiting.
        self.request("session/load", req, Some(Duration::from_secs(120)))
            .await
    }

    pub async fn fork_session(&self, req: Value) -> Result<Value, AcpError> {
        self.request("session/fork", req, Some(Duration::from_secs(120)))
            .await
    }

    pub async fn prompt(
        &self,
        session_id: &str,
        prompt: Value,
        timeout: Option<Duration>,
    ) -> Result<Value, AcpError> {
        self.request(
            "session/prompt",
            json!({"sessionId": session_id, "prompt": prompt}),
            timeout,
        )
        .await
    }

    pub async fn cancel(&self, session_id: &str) {
        let _ = self
            .notify("session/cancel", json!({ "sessionId": session_id }))
            .await;
    }

    /// Graceful shutdown: close stdin, give the agent a moment, then SIGKILL.
    pub async fn stop(&self, timeout: Duration) {
        if self.inner.exiting.swap(true, Ordering::SeqCst) {
            return;
        }
        self.inner.fail_pending(AcpError::Stopped);

        // Close stdin (EOF for the agent).
        {
            let mut guard = self.inner.stdin.lock().await;
            let stdin = guard.take();
            drop(stdin);
        }

        let (tx, rx) = oneshot::channel();
        if self
            .child_tx
            .send(ChildCommand::Stop { timeout, done: tx })
            .is_ok()
        {
            let _ = rx.await;
        }
        self.inner.exited.store(true, Ordering::SeqCst);
    }
}
