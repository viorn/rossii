//! Chat session orchestration: wires the ACP transport (`AcpClient`) to the
//! application state (`ChatApp`) and drives one conversation turn.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tokio::sync::{Notify, oneshot};

use crate::acp::client::{AcpClient, AcpError, RequestClient};
use crate::acp::chat_extensions::{
    ExtensionPlan, apply_system_prompt, plan_for_set, reconcile_session_extensions,
    verify_session_extensions,
};
use crate::acp::custom::{rename_session, steer_session, truncate_session_conversation};
use crate::acp::extensions::McpServer;
use crate::goose_extensions::list_goose_extensions;
use crate::models::{ApiModelInfo, fetch_models};
use crate::provider_config::{
    ProviderInfo, add_model_to_custom_provider_json, current_provider_config,
    get_custom_provider_models, is_model_in_custom_provider_json, model_context_limit,
};
use crate::rossii_config::{
    DEFAULT_PROFILE_SENTINEL, SessionSet, get_session_set, list_session_sets, resolve_config_dir,
};
use crate::acp::handlers::{
    ChatPromptHandlers, PermissionBroker, permission_prompt_from_params,
    permission_response,
};
use crate::acp::model_options::{
    CustomProviderModelOption, GooseModelOption, merge_model_options, order_by_usage,
    order_model_menu,
};
use crate::acp::session_config::{SessionConfig, apply_session_config, option_value};
use crate::acp::session_meta::{NewSessionMetaOptions, new_session_meta};
use crate::acp::slash_commands::{command_rewrites_history, format_goose_command_names};
use crate::acp::timeout_command::run_timeout_command;
use crate::acp::timeout_state::{TimeoutsState, build_timeouts};
use crate::acp::timeouts::{
    IdleGuardDecision, IdleGuardInput, describe_timeout, plan_idle_action,
};
use crate::acp::steer::{
    SteerErrorKind, SteerInput, SteerPlan, classify_steer_error, plan_steer,
    queued_steer_id_from_meta, steer_chunk_id,
};
use crate::cli::StartupMode;
use crate::project::{
    ProjectMeta, project_meta_path, read_project_meta, read_project_timeouts, resolve_projects_dir,
    write_project_meta,
};
use crate::sessions::{
    GooseSession, default_sessions_db_path, delete_session_by_id, list_sessions,
    list_sessions_from_db, list_user_messages, project_session_dirs, working_dir_matches,
};
use crate::tui::app::{ChatApp, ChoiceItem, ChoiceMenu};
use crate::util::{ProcessEnv, env_value, format_number};

const CHAT_COMMANDS_LINE: &str = "The chat: /config /model /provider /set /session /rename /fork /think /tool /work /timeout /edit /fetch /help";

/// Project-meta set key (`""` = None, `__default__` = goose's profile) → the
/// set menu's own values (`none` / `default`).
fn to_menu_set_value(key: &str) -> &str {
    if key == DEFAULT_PROFILE_SENTINEL {
        "default"
    } else if key.is_empty() {
        "none"
    } else {
        key
    }
}

fn lock_app(app: &Mutex<ChatApp>) -> MutexGuard<'_, ChatApp> {
    app.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// One-line preview of a user message for the rollback picker.
fn message_preview(text: &str) -> String {
    let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 72 {
        format!("{}…", line.chars().take(72).collect::<String>())
    } else {
        line
    }
}

/// `created_timestamp` (seconds, or milliseconds in some goose builds) as a
/// local `YYYY-MM-DD HH:MM` label.
fn format_message_time(timestamp: i64) -> String {
    use chrono::{Local, TimeZone};
    let seconds = if timestamp > 10_000_000_000 {
        timestamp / 1000
    } else {
        timestamp
    };
    match Local.timestamp_opt(seconds, 0).single() {
        Some(time) => time.format("%Y-%m-%d %H:%M").to_string(),
        None => String::new(),
    }
}

struct PendingPermission {
    params: Value,
    responder: oneshot::Sender<Value>,
}

struct PermissionState {
    active: Option<PendingPermission>,
    queue: VecDeque<PendingPermission>,
}

/// Serializes permission requests: one overlay at a time, every request is
/// answered (the agent waits for each).
struct PermissionCoordinator {
    app: Arc<Mutex<ChatApp>>,
    wake: Arc<Notify>,
    state: Mutex<PermissionState>,
}

impl PermissionCoordinator {
    fn new(app: Arc<Mutex<ChatApp>>, wake: Arc<Notify>) -> Self {
        Self {
            app,
            wake,
            state: Mutex::new(PermissionState {
                active: None,
                queue: VecDeque::new(),
            }),
        }
    }

    fn lock_state(&self) -> MutexGuard<'_, PermissionState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn answer(&self, option_id: Option<String>) {
        let next_prompt = {
            let mut state = self.lock_state();
            match state.active.take() {
                Some(active) => {
                    let _ = active
                        .responder
                        .send(permission_response(option_id.as_deref()));
                    match state.queue.pop_front() {
                        Some(next) => {
                            let prompt = permission_prompt_from_params(&next.params);
                            state.active = Some(next);
                            Some(prompt)
                        }
                        None => None,
                    }
                }
                // No active request (already cancelled / agent gone): still
                // clear the overlay so a stale prompt cannot trap the UI.
                None => None,
            }
        };
        {
            let mut app = lock_app(&self.app);
            app.set_permission_prompt(next_prompt);
        }
        self.wake.notify_one();
    }

    fn cancel_all(&self) {
        let (active, pending) = {
            let mut state = self.lock_state();
            (
                state.active.take(),
                state.queue.drain(..).collect::<Vec<_>>(),
            )
        };
        {
            let mut app = lock_app(&self.app);
            app.set_permission_prompt(None);
        }
        if let Some(active) = active {
            let _ = active.responder.send(permission_response(None));
        }
        for entry in pending {
            let _ = entry.responder.send(permission_response(None));
        }
        self.wake.notify_one();
    }
}

impl PermissionBroker for PermissionCoordinator {
    fn request(&self, params: Value) -> oneshot::Receiver<Value> {
        let (tx, rx) = oneshot::channel();
        let mut state = self.lock_state();
        if state.active.is_none() {
            let prompt = permission_prompt_from_params(&params);
            state.active = Some(PendingPermission {
                params,
                responder: tx,
            });
            {
                let mut app = lock_app(&self.app);
                app.transcript_mut()
                    .set_loader_phase("waiting for permission…");
                app.set_permission_prompt(Some(prompt));
            }
            drop(state);
            self.wake.notify_one();
        } else {
            state.queue.push_back(PendingPermission {
                params,
                responder: tx,
            });
        }
        rx
    }
}

#[derive(Debug, Clone)]
struct PendingSteer {
    id: u64,
    text: String,
    message_id: Option<String>,
    acked: bool,
}

fn lock_steers(steers: &Mutex<Vec<PendingSteer>>) -> MutexGuard<'_, Vec<PendingSteer>> {
    steers
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn lock_ids(ids: &Mutex<HashSet<String>>) -> MutexGuard<'_, HashSet<String>> {
    ids.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn lock_optional<T>(slot: &Mutex<Option<T>>) -> MutexGuard<'_, Option<T>> {
    slot.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn lock_tail(tail: &Mutex<VecDeque<String>>) -> MutexGuard<'_, VecDeque<String>> {
    tail.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn config_option<'a>(options: &'a [Value], id: &str) -> Option<&'a Value> {
    options
        .iter()
        .find(|option| option.get("id").and_then(Value::as_str) == Some(id))
}

/// First `value` in the `model` config option's `options` list (what a fresh
/// provider switch should select), if goose reported any.
fn first_model_option_value(options: &[Value]) -> Option<String> {
    config_option(options, "model")?
        .get("options")?
        .as_array()?
        .first()?
        .get("value")?
        .as_str()
        .map(str::to_string)
}

/// goose's `configOptions.model.options` entries, as the model menu sees them.
fn goose_model_options(options: &[Value]) -> Vec<GooseModelOption> {
    config_option(options, "model")
        .and_then(|option| option.get("options"))
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    let value = entry.get("value").and_then(Value::as_str)?;
                    Some(GooseModelOption {
                        value: value.to_string(),
                        name: entry
                            .get("name")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Whether goose's provider option still lists `provider`. A missing or empty
/// option list is not treated as "absent": the agent may simply not report
/// providers, and applying the remembered pair is still worth a try.
fn provider_option_available(options: &[Value], provider: &str) -> bool {
    let Some(entries) = config_option(options, "provider")
        .and_then(|option| option.get("options"))
        .and_then(Value::as_array)
    else {
        return true;
    };
    entries.is_empty()
        || entries
            .iter()
            .any(|entry| entry.get("value").and_then(Value::as_str) == Some(provider))
}

fn option_choices(option: &Value) -> Vec<ChoiceItem> {
    let current = option.get("currentValue").and_then(Value::as_str);
    option
        .get("options")
        .and_then(Value::as_array)
        .map(|options| {
            options
                .iter()
                .filter_map(|entry| {
                    let value = entry.get("value").and_then(Value::as_str)?;
                    let label = entry
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(value);
                    Some(ChoiceItem {
                        value: value.to_string(),
                        label: label.to_string(),
                        description: (current == Some(value)).then(|| "current".to_string()),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn restore_draft(app: &mut ChatApp, text: &str) -> bool {
    if !app.composer().text().trim().is_empty() {
        return false;
    }
    app.composer_mut().set_text(text);
    true
}

#[derive(Debug, Clone, Default)]
struct CurrentSet {
    set: Option<SessionSet>,
    use_default_profile: bool,
    key: String,
    plan: ExtensionPlan,
}

pub struct ChatSession {
    client: Arc<AcpClient>,
    app: Arc<Mutex<ChatApp>>,
    session_id: Mutex<Option<String>>,
    wake: Arc<Notify>,
    permissions: Arc<PermissionCoordinator>,
    projects_dir: Option<PathBuf>,
    sessions_db: Option<PathBuf>,
    pending_prompt: Mutex<Option<String>>,
    pending_steers: Arc<Mutex<Vec<PendingSteer>>>,
    steer_ack_ids: Arc<Mutex<HashSet<String>>>,
    steer_delivered_ids: Arc<Mutex<HashSet<String>>>,
    steer_disabled_hint_shown: AtomicBool,
    steer_unsupported_warned: AtomicBool,
    choice: Mutex<Option<oneshot::Sender<Option<String>>>>,
    awaiting_rename: AtomicBool,
    agent_dead: Arc<AtomicBool>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    current_set: Mutex<CurrentSet>,
    rossii_config_dir: Option<PathBuf>,
    goose_config_path: Option<PathBuf>,
}

impl ChatSession {
    pub fn new(client: Arc<AcpClient>, app: Arc<Mutex<ChatApp>>) -> Self {
        let wake = Arc::new(Notify::new());
        let permissions = Arc::new(PermissionCoordinator::new(Arc::clone(&app), Arc::clone(&wake)));
        let session = Self {
            client: Arc::clone(&client),
            app,
            session_id: Mutex::new(None),
            wake,
            permissions: Arc::clone(&permissions),
            projects_dir: None,
            sessions_db: None,
            pending_prompt: Mutex::new(None),
            pending_steers: Arc::new(Mutex::new(Vec::new())),
            steer_ack_ids: Arc::new(Mutex::new(HashSet::new())),
            steer_delivered_ids: Arc::new(Mutex::new(HashSet::new())),
            steer_disabled_hint_shown: AtomicBool::new(false),
            steer_unsupported_warned: AtomicBool::new(false),
            choice: Mutex::new(None),
            awaiting_rename: AtomicBool::new(false),
            agent_dead: Arc::new(AtomicBool::new(false)),
            stderr_tail: Arc::new(Mutex::new(VecDeque::new())),
            current_set: Mutex::new(CurrentSet::default()),
            rossii_config_dir: None,
            goose_config_path: None,
        };
        session.register_updates();
        session.install_agent_callbacks();
        let broker: Arc<dyn PermissionBroker> = permissions;
        client.set_prompt_handlers(Arc::new(ChatPromptHandlers { permissions: broker }));
        session
    }

    fn install_agent_callbacks(&self) {
        let tail = Arc::clone(&self.stderr_tail);
        self.client.set_on_stderr(Arc::new(move |line| {
            let mut guard = lock_tail(&tail);
            if guard.len() >= 20 {
                guard.pop_front();
            }
            guard.push_back(line);
        }));

        let app = Arc::clone(&self.app);
        let wake = Arc::clone(&self.wake);
        let permissions = Arc::clone(&self.permissions);
        let pending_steers = Arc::clone(&self.pending_steers);
        let ack_ids = Arc::clone(&self.steer_ack_ids);
        let delivered_ids = Arc::clone(&self.steer_delivered_ids);
        let stderr_tail = Arc::clone(&self.stderr_tail);
        let agent_dead = Arc::clone(&self.agent_dead);
        self.client.set_on_exit(Arc::new(move |_code| {
            if agent_dead.swap(true, Ordering::SeqCst) {
                return;
            }
            permissions.cancel_all();
            let taken: Vec<PendingSteer> = {
                let mut pending = lock_steers(&pending_steers);
                pending.drain(..).collect()
            };
            lock_ids(&ack_ids).clear();
            lock_ids(&delivered_ids).clear();
            {
                let mut state = lock_app(&app);
                state.set_agent_dead(true);
                {
                    let transcript = state.transcript_mut();
                    transcript.finish_prompt();
                    transcript.notice("⚠ goose acp exited unexpectedly");
                    let tail = lock_tail(&stderr_tail);
                    let lines: Vec<String> = tail.iter().rev().take(5).rev().cloned().collect();
                    drop(tail);
                    for line in lines {
                        transcript.notice(line);
                    }
                    transcript.notice("Press Esc to exit.");
                }
                if !taken.is_empty() {
                    for entry in &taken {
                        state.transcript_mut().remove_steer_line(entry.id);
                    }
                    let text = taken
                        .iter()
                        .map(|entry| entry.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    let restored = restore_draft(&mut state, &text);
                    let suffix = if restored {
                        " — the text is back in the composer"
                    } else {
                        ""
                    };
                    state.transcript_mut().notice(format!(
                        "⚠ goose exited before the steer was delivered{suffix}"
                    ));
                }
            }
            wake.notify_one();
        }));
    }

    /// Override the projects directory (tests / launches without `$HOME`).
    pub fn with_projects_dir(mut self, dir: PathBuf) -> Self {
        self.projects_dir = Some(dir);
        self
    }

    /// Override the goose sessions database (tests).
    pub fn with_sessions_db(mut self, path: PathBuf) -> Self {
        self.sessions_db = Some(path);
        self
    }

    /// Override the rossii config directory (sets live in `<dir>/sets`).
    pub fn with_config_dir(mut self, dir: PathBuf) -> Self {
        self.rossii_config_dir = Some(dir);
        self
    }

    /// Override goose's `config.yaml` (profile extensions).
    pub fn with_goose_config_path(mut self, path: PathBuf) -> Self {
        self.goose_config_path = Some(path);
        self
    }

    fn all_sessions(&self) -> Vec<GooseSession> {
        if let Some(path) = &self.sessions_db {
            return list_sessions_from_db(path).unwrap_or_default();
        }
        list_sessions()
    }

    /// Answer the active permission prompt (`None` = cancelled).
    pub fn answer_permission(&self, option_id: Option<String>) {
        self.permissions.answer(option_id);
    }

    /// Show a searchable chooser menu and wait for the picked value
    /// (`None` = cancelled).
    pub async fn choose(&self, title: &str, items: Vec<ChoiceItem>) -> Option<String> {
        self.choose_menu(ChoiceMenu::new(title, items)).await
    }

    /// Multi-select chooser: Space toggles items, Enter confirms the checked
    /// ones. Returns the checked values (`None` = cancelled, `Some(vec![])` =
    /// confirmed with nothing checked).
    async fn choose_multi(&self, title: &str, items: Vec<ChoiceItem>) -> Option<Vec<String>> {
        let joined = self.choose_menu(ChoiceMenu::multi(title, items)).await?;
        Some(
            joined
                .split('\n')
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .collect(),
        )
    }

    async fn choose_menu(&self, menu: ChoiceMenu) -> Option<String> {
        if menu.matching().is_empty() {
            return None;
        }
        let (tx, rx) = oneshot::channel();
        {
            let previous = lock_optional(&self.choice).replace(tx);
            if let Some(previous) = previous {
                let _ = previous.send(None);
            }
        }
        {
            let mut app = lock_app(&self.app);
            app.set_choice_menu(Some(menu));
        }
        self.wake.notify_one();
        rx.await.ok().flatten()
    }

    /// Answer the open chooser menu (`None` = cancelled).
    pub fn answer_choice(&self, value: Option<String>) {
        let tx = lock_optional(&self.choice).take();
        {
            let mut app = lock_app(&self.app);
            app.set_choice_menu(None);
        }
        if let Some(tx) = tx {
            let _ = tx.send(value);
        }
        self.wake.notify_one();
    }

    fn register_updates(&self) {
        let app = Arc::clone(&self.app);
        let wake = Arc::clone(&self.wake);
        let pending_steers = Arc::clone(&self.pending_steers);
        let ack_ids = Arc::clone(&self.steer_ack_ids);
        let delivered_ids = Arc::clone(&self.steer_delivered_ids);
        self.client.on_update(Arc::new(move |update: Value| {
            {
                let mut state = lock_app(&app);
                state.transcript_mut().set_now(now_ms());
                state.transcript_mut().handle_session_update(&update);
                // goose announces its own slash commands (`compact`, `clear`,
                // `/status`, recipes, skills) right after session/new, load and
                // fork. The composer's `/…` menu has to offer them too, so the
                // list the transcript keeps is copied into the app's items.
                let announced = update
                    .get("update")
                    .and_then(|inner| inner.get("sessionUpdate"))
                    .and_then(Value::as_str)
                    == Some("available_commands_update");
                if announced {
                    let commands = state.transcript().goose_commands().to_vec();
                    state.set_goose_commands(&commands);
                }
                if let Some(inner) = update.get("update") {
                    match inner.get("sessionUpdate").and_then(Value::as_str) {
                        Some("session_info_update") => {
                            if let Some(meta) = inner.get("_meta") {
                                if let Some(acked_id) = queued_steer_id_from_meta(meta) {
                                    lock_ids(&ack_ids).insert(acked_id.clone());
                                    let mut pending = lock_steers(&pending_steers);
                                    if let Some(entry) = pending.iter_mut().find(|entry| {
                                        entry.message_id.as_deref() == Some(acked_id.as_str())
                                    }) {
                                        if !entry.acked {
                                            entry.acked = true;
                                            state.transcript_mut().mark_steer_acked(entry.id);
                                        }
                                    }
                                }
                            }
                        }
                        Some("user_message_chunk") => {
                            if let Some(delivered_id) = steer_chunk_id(inner) {
                                let mut pending = lock_steers(&pending_steers);
                                if let Some(pos) = pending.iter().position(|entry| {
                                    entry.message_id.as_deref() == Some(delivered_id.as_str())
                                }) {
                                    let entry = pending.remove(pos);
                                    state.transcript_mut().remove_steer_line(entry.id);
                                } else {
                                    lock_ids(&delivered_ids).insert(delivered_id);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            wake.notify_one();
        }));
    }

    pub fn client(&self) -> &Arc<AcpClient> {
        &self.client
    }

    pub fn app(&self) -> Arc<Mutex<ChatApp>> {
        Arc::clone(&self.app)
    }

    /// Handle used by the terminal loop to wait for state changes.
    pub fn notifier(&self) -> Arc<Notify> {
        Arc::clone(&self.wake)
    }

    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Advance the loader spinner while a turn is running; wakes the UI when
    /// the frame changed.
    pub fn tick_spinner(&self) -> bool {
        let changed = {
            let mut app = lock_app(&self.app);
            let spinning = app.tick_spinner();
            let flashing = app.tick_flash();
            let scrolling = app.tick_selection_autoscroll();
            spinning || flashing || scrolling
        };
        if changed {
            self.wake.notify_one();
        }
        changed
    }

    pub fn session_id(&self) -> Option<String> {
        self.session_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// `initialize` → `session/new`, applying the returned config options.
    pub async fn connect(&self, cwd: &str) -> Result<String, AcpError> {
        self.connect_with_mode(cwd, StartupMode::New).await
    }

    /// Connect according to the CLI launch mode: a new session, resuming the
    /// latest project session (`rossii a`) or picking one (`rossii s`).
    pub async fn connect_with_mode(
        &self,
        cwd: &str,
        mode: StartupMode,
    ) -> Result<String, AcpError> {
        lock_app(&self.app).set_cwd(cwd);
        self.client
            .initialize(json!({
                "fs": {"readTextFile": true, "writeTextFile": true},
                "_meta": {"goose": {"customNotifications": true}}
            }))
            .await?;
        self.configure_startup_set(cwd);

        match mode {
            StartupMode::New => self.start_new_session(cwd).await,
            StartupMode::ResumeLast => {
                let Some(target) = self.last_project_session(cwd) else {
                    {
                        let mut app = lock_app(&self.app);
                        app.transcript_mut().notice(
                            "No sessions found for this project — starting a new one.",
                        );
                    }
                    self.wake.notify_one();
                    return self.start_new_session(cwd).await;
                };
                self.load_startup_session(cwd, &target).await
            }
            StartupMode::PickSession => {
                loop {
                    let sessions = self.project_sessions(cwd);
                    if sessions.is_empty() {
                        self.notice_plain(
                            "No sessions found for this project — starting a new one.",
                        );
                        return self.start_new_session(cwd).await;
                    }
                    let mut items: Vec<ChoiceItem> = vec![ChoiceItem {
                        value: "new".into(),
                        label: "＋ New Session".into(),
                        description: None,
                    }];
                    items.extend(Self::session_choice_items(&sessions));
                    items.push(ChoiceItem {
                        value: "!delete".into(),
                        label: "🗑 Delete sessions…".into(),
                        description: Some(format!("{} available", sessions.len())),
                    });
                    items.push(ChoiceItem {
                        value: "cancel".into(),
                        label: "Cancel".into(),
                        description: None,
                    });
                    let Some(value) = self.choose("Select Session", items).await else {
                        self.notice_plain("No session selected — starting a new one.");
                        return self.start_new_session(cwd).await;
                    };
                    match value.as_str() {
                        "cancel" => {
                            self.notice_plain("No session selected — starting a new one.");
                            return self.start_new_session(cwd).await;
                        }
                        "new" => return self.start_new_session(cwd).await,
                        "!delete" => {
                            self.delete_sessions_menu(&sessions).await;
                            continue;
                        }
                        id => {
                            let Some(target) = sessions.into_iter().find(|session| session.id == id)
                            else {
                                return self.start_new_session(cwd).await;
                            };
                            return self.load_startup_session(cwd, &target).await;
                        }
                    }
                }
            }
            StartupMode::Edit => self.edit_project_session(cwd).await,
        }
    }

    /// Session choice items shared by the `s` picker and the `e` flow.
    fn session_choice_items(sessions: &[GooseSession]) -> Vec<ChoiceItem> {
        sessions
            .iter()
            .map(|session| {
                let label = if session.name.is_empty() {
                    session.id.clone()
                } else {
                    session.name.clone()
                };
                let kind = session.session_type.as_deref().unwrap_or("user");
                ChoiceItem {
                    value: session.id.clone(),
                    label,
                    description: Some(format!("{} msg · {kind}", session.message_count)),
                }
            })
            .collect()
    }

    /// Sessions DB used for listing user messages and deleting sessions.
    fn sessions_db_path(&self) -> Option<PathBuf> {
        self.sessions_db.clone().or_else(default_sessions_db_path)
    }

    /// The "Delete sessions..." dialog from the original wizard: select
    /// individually (multi-select), clean empty sessions, or clean all
    /// sessions of this project. Returns true when something was deleted.
    async fn delete_sessions_menu(&self, sessions: &[GooseSession]) {
        if sessions.is_empty() {
            self.notice_plain("No sessions in this directory.");
            return;
        }
        let empty_count = sessions.iter().filter(|s| s.message_count == 0).count();
        let items = vec![
            ChoiceItem {
                value: "select".into(),
                label: "Select individually".into(),
                description: None,
            },
            ChoiceItem {
                value: "empty".into(),
                label: "Clean empty sessions".into(),
                description: Some(format!("({empty_count} sessions)")),
            },
            ChoiceItem {
                value: "all".into(),
                label: "Clean all sessions in this directory".into(),
                description: Some(format!("({} sessions)", sessions.len())),
            },
            ChoiceItem {
                value: "back".into(),
                label: "← Go back".into(),
                description: None,
            },
        ];
        let Some(mode) = self.choose("Delete sessions:", items).await else {
            return;
        };
        match mode.as_str() {
            "empty" => {
                let targets: Vec<GooseSession> = sessions
                    .iter()
                    .filter(|session| session.message_count == 0)
                    .cloned()
                    .collect();
                if targets.is_empty() {
                    self.notice_plain("No empty sessions in this directory.");
                    return;
                }
                let question =
                    format!("Delete {empty_count} empty sessions in this directory?");
                self.confirm_and_delete(targets, question).await;
            }
            "all" => {
                let question =
                    format!("Delete all {} sessions in this directory?", sessions.len());
                self.confirm_and_delete(sessions.to_vec(), question).await;
            }
            "select" => {
                let items: Vec<ChoiceItem> = Self::session_choice_items(sessions);
                let picked = self
                    .choose_multi(
                        "Select sessions to delete (Space to toggle, Enter to confirm)",
                        items,
                    )
                    .await;
                let Some(picked) = picked.filter(|picked| !picked.is_empty()) else {
                    return;
                };
                let targets: Vec<GooseSession> = sessions
                    .iter()
                    .filter(|session| picked.contains(&session.id))
                    .cloned()
                    .collect();
                self.delete_sessions(&targets).await;
            }
            _ => {}
        }
    }

    async fn confirm_and_delete(&self, targets: Vec<GooseSession>, question: String) {
        let items = vec![
            ChoiceItem {
                value: "delete".into(),
                label: "Delete".into(),
                description: None,
            },
            ChoiceItem {
                value: "cancel".into(),
                label: "Cancel".into(),
                description: None,
            },
        ];
        if self.choose(&question, items).await.as_deref() == Some("delete") {
            self.delete_sessions(&targets).await;
        }
    }

    async fn delete_sessions(&self, targets: &[GooseSession]) {
        let Some(db_path) = self.sessions_db_path() else {
            self.notice_warning("Sessions database not found — nothing deleted.");
            return;
        };
        let mut ok = 0usize;
        let mut failed = 0usize;
        for session in targets {
            if delete_session_by_id(&db_path, &session.id) {
                ok += 1;
            } else {
                failed += 1;
            }
        }
        let mut parts = vec![format!("{ok} deleted")];
        if failed > 0 {
            parts.push(format!("{failed} failed"));
        }
        self.notice_plain(&format!("Done: {}", parts.join(", ")));
    }

    /// `rossii e`: pick a project session, pick one of its user messages, then
    /// truncate the conversation from that message's timestamp
    /// (`_goose/unstable/session/conversation/truncate`) and open the session
    /// at that point. Cancelling anywhere opens the picked session as is.
    async fn edit_project_session(&self, cwd: &str) -> Result<String, AcpError> {
        let sessions = self.project_sessions(cwd);
        if sessions.is_empty() {
            self.notice_plain("No sessions found for this project — starting a new one.");
            return self.start_new_session(cwd).await;
        }
        let mut items = Self::session_choice_items(&sessions);
        items.push(ChoiceItem {
            value: "cancel".into(),
            label: "Cancel".into(),
            description: None,
        });
        let picked_session = self.choose("Edit Session — pick one to roll back", items).await;
        let Some(value) = picked_session.filter(|value| value != "cancel") else {
            self.notice_plain("No session selected — starting a new one.");
            return self.start_new_session(cwd).await;
        };
        let Some(target) = sessions.into_iter().find(|session| session.id == value) else {
            return self.start_new_session(cwd).await;
        };

        let Some(db_path) = self.sessions_db_path() else {
            self.notice_warning("Sessions database not found — opening the session as is.");
            return self.load_startup_session(cwd, &target).await;
        };
        let messages = list_user_messages(&db_path, &target.id).unwrap_or_default();
        if messages.is_empty() {
            self.notice_warning("No user messages to roll back to — opening the session as is.");
            return self.load_startup_session(cwd, &target).await;
        }

        let items: Vec<ChoiceItem> = messages
            .iter()
            .enumerate()
            .map(|(index, message)| ChoiceItem {
                value: index.to_string(),
                label: message_preview(&message.text),
                description: Some(format!(
                    "message {} · {}",
                    index + 1,
                    format_message_time(message.created_timestamp)
                )),
            })
            .collect();
        let picked = self.choose("Select Message to Roll Back To", items).await;
        let Some(index) = picked.and_then(|value| value.parse::<usize>().ok()) else {
            self.notice_plain("Rollback cancelled — opening the session as is.");
            return self.load_startup_session(cwd, &target).await;
        };
        let Some(message) = messages.get(index) else {
            self.notice_plain("Rollback cancelled — opening the session as is.");
            return self.load_startup_session(cwd, &target).await;
        };

        let client: &dyn RequestClient = self.client.as_ref();
        let truncate_from = u64::try_from(message.created_timestamp).unwrap_or(0);
        match truncate_session_conversation(client, &target.id, truncate_from).await {
            Ok(()) => self.notice_plain(&format!(
                "Rolled back to before: {}",
                message_preview(&message.text)
            )),
            Err(error) => self.notice_warning(&format!("Rollback failed: {error}")),
        }
        self.load_startup_session(cwd, &target).await
    }

    /// Sessions that belong to the current project: `cwd`, its git repo root
    /// and rossii-managed worktrees, ordered newest first.
    fn project_sessions(&self, cwd: &str) -> Vec<GooseSession> {
        let dirs = project_session_dirs(Path::new(cwd));
        let mut sessions: Vec<GooseSession> = self
            .all_sessions()
            .into_iter()
            .filter(|session| working_dir_matches(&session.working_dir, &dirs))
            .collect();
        sessions.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        sessions
    }

    fn last_project_session(&self, cwd: &str) -> Option<GooseSession> {
        self.project_sessions(cwd).into_iter().next()
    }

    /// `session/new` after `initialize`: apply the options, remember the id.
    async fn start_new_session(&self, cwd: &str) -> Result<String, AcpError> {
        let current = self.current_set_snapshot();
        let mcp_servers: Vec<Value> = current
            .plan
            .mcp_servers
            .iter()
            .map(McpServer::to_json)
            .collect();
        let enabled = if current.plan.exact_set {
            Some(current.plan.plan.extensions.clone())
        } else {
            None
        };
        let response = self
            .client
            .new_session(json!({
                "cwd": cwd,
                "mcpServers": mcp_servers,
                "_meta": new_session_meta(NewSessionMetaOptions {
                    enabled_extensions: enabled,
                    ..Default::default()
                }),
            }))
            .await?;

        let session_id = response
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| AcpError::Handler("session/new response has no sessionId".into()))?
            .to_string();

        if let Some(options) = response.get("configOptions").and_then(Value::as_array) {
            let provider = option_value(&Value::Array(options.clone()), "provider");
            let model = option_value(&Value::Array(options.clone()), "model");
            let mut app = lock_app(&self.app);
            app.set_provider_model(
                provider.as_deref().unwrap_or(""),
                model.as_deref().unwrap_or(""),
            );
            app.transcript_mut().set_config_options(options);
        }

        *self
            .session_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(session_id.clone());

        let client: &dyn RequestClient = self.client.as_ref();
        // A fresh `session/new` resolves goose's own default provider/model;
        // this project's last picked pair wins, like the wizard does in TS.
        if let Some(options) = response.get("configOptions").and_then(Value::as_array) {
            if let Some(desired) = self.remembered_config(cwd).filter(|desired| {
                desired
                    .provider
                    .as_deref()
                    .map(|provider| provider_option_available(options, provider))
                    .unwrap_or(false)
            }) {
                let current_config = SessionConfig {
                    provider: option_value(&Value::Array(options.clone()), "provider"),
                    model: option_value(&Value::Array(options.clone()), "model"),
                    thinking_effort: None,
                };
                let outcome =
                    apply_session_config(client, &session_id, &desired, &current_config).await;
                self.apply_config_outcome(outcome, &current_config);
            }
        }
        if current.plan.exact_set {
            let warnings =
                verify_session_extensions(client, &session_id, &current.plan.desired_extensions)
                    .await;
            for warning in warnings {
                self.notice_warning(&warning);
            }
        } else if !current.use_default_profile && !current.plan.plan.unsupported.is_empty() {
            self.notice_warning(
                "This set has extensions with inline env values, which goose cannot load through ACP: the default profile is loaded too, and those servers come from `mcpServers`.",
            );
        }
        let prompt = self.current_set_system_prompt();
        if let Err(error) = apply_system_prompt(client, &session_id, &prompt).await {
            self.notice_warning(&format!("System prompt not applied: {error}"));
        }
        self.wake.notify_one();
        Ok(session_id)
    }

    /// goose sends `usage_update` at session setup (with the session's initial
    /// model) and after a turn; a provider/model switch sends only
    /// `config_option_update`. Keep the status bar's max context in sync with
    /// the model we applied: prefer the provider JSON's `context_limit`, and
    /// drop the stale usage when the limit is unknown.
    fn refresh_usage_context_limit(&self) {
        let (provider, model) = {
            let app = lock_app(&self.app);
            (app.provider().to_string(), app.model().to_string())
        };
        let limit = model_context_limit(&self.goose_custom_providers_dir(), &provider, &model);
        {
            let mut app = lock_app(&self.app);
            match limit {
                Some(limit) if limit > 0 => app.transcript_mut().set_usage_size(limit),
                _ => app.transcript_mut().clear_usage(),
            }
        }
        self.wake.notify_one();
    }

    /// `session/load` for a startup resume/pick: no `session/new`, the
    /// replayed history lands directly in the fresh transcript.
    async fn load_startup_session(
        &self,
        cwd: &str,
        target: &GooseSession,
    ) -> Result<String, AcpError> {
        if !self.client.supports_load_session() {
            return Err(AcpError::Handler(
                "this goose version cannot resume via ACP (no loadSession capability)".into(),
            ));
        }
        let loaded = self
            .client
            .load_session(json!({
                "cwd": cwd,
                "sessionId": target.id,
                "mcpServers": [],
            }))
            .await?;
        let options = loaded
            .get("configOptions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        *self
            .session_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(target.id.clone());
        self.apply_resumed_extensions(&target.id, "resumed session").await;
        let client: &dyn RequestClient = self.client.as_ref();
        let prompt = self.current_set_system_prompt();
        if let Err(error) = apply_system_prompt(client, &target.id, &prompt).await {
            self.notice_warning(&format!("System prompt not applied: {error}"));
        }
        let title = if target.name.is_empty() {
            target.id.clone()
        } else {
            target.name.clone()
        };
        {
            let mut app = lock_app(&self.app);
            app.transcript_mut().set_session_title(&title);
            if !options.is_empty() {
                let provider = option_value(&Value::Array(options.clone()), "provider");
                let model = option_value(&Value::Array(options.clone()), "model");
                if provider.is_some() || model.is_some() {
                    app.set_provider_model(
                        provider.as_deref().unwrap_or(""),
                        model.as_deref().unwrap_or(""),
                    );
                }
                app.transcript_mut().set_config_options(&options);
            }
        }
        // `session/load` keeps the pair stored in the session row; the
        // project's last picked pair is re-applied over it, as in TS.
        if let Some(desired) = self.remembered_config(cwd).filter(|desired| {
            desired
                .provider
                .as_deref()
                .map(|provider| provider_option_available(&options, provider))
                .unwrap_or(false)
        }) {
            let current_config = SessionConfig {
                provider: option_value(&Value::Array(options.clone()), "provider"),
                model: option_value(&Value::Array(options.clone()), "model"),
                thinking_effort: None,
            };
            let outcome =
                apply_session_config(client, &target.id, &desired, &current_config).await;
            self.apply_config_outcome(outcome, &current_config);
        }
        self.wake.notify_one();
        Ok(target.id.clone())
    }

    /// Submit one composer entry: local commands stay local, a prompt while
    /// a turn runs steers or queues, everything else runs a turn.
    pub async fn submit(&self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if self.agent_dead.load(Ordering::SeqCst) {
            let mut app = lock_app(&self.app);
            app.transcript_mut()
                .notice("⚠ goose acp is not running — press Esc to exit.");
            self.wake.notify_one();
            return;
        }
        if self.awaiting_rename.swap(false, Ordering::SeqCst) {
            lock_app(&self.app).set_awaiting_rename(false);
            if !text.starts_with('/') {
                self.rename_current_session(text).await;
                self.wake.notify_one();
                return;
            }
        }
        if text.starts_with('/') && self.handle_local_command(text).await {
            self.wake.notify_one();
            return;
        }

        let Some(session_id) = self.session_id() else {
            let mut app = lock_app(&self.app);
            app.transcript_mut()
                .notice("⚠ No ACP session — press Esc to exit.");
            self.wake.notify_one();
            return;
        };

        let busy = lock_app(&self.app).transcript().is_busy();
        if text.starts_with('/') {
            // Not a rossii command → goose's (`/compact`, `/clear`, `/status`…).
            // goose only looks for a command in a turn's prompt, so it is
            // queued, never steered, and a command that rewrites goose's
            // stored conversation says the transcript here will not refresh.
            if command_rewrites_history(text) {
                let mut app = lock_app(&self.app);
                app.transcript_mut().notice(format!(
                    "🪿 {} runs on goose's side — the agent's conversation is rewritten, this transcript is not.",
                    text.trim()
                ));
            }
            if busy {
                self.queue_prompt(text);
            } else {
                self.run_prompt(&session_id, text).await;
            }
            self.wake.notify_one();
            return;
        }
        if !busy {
            self.run_prompt(&session_id, text).await;
            return;
        }

        let steering_enabled = env_value("ACP_STEER")
            .map(|value| value != "0")
            .unwrap_or(true);
        if !steering_enabled {
            let mut app = lock_app(&self.app);
            let _ = restore_draft(&mut app, text);
            if !self.steer_disabled_hint_shown.swap(true, Ordering::SeqCst) {
                app.transcript_mut().notice(
                    "Steering is off (ROSSII_ACP_STEER=0): press Esc to cancel the turn before sending.",
                );
            }
            drop(app);
            self.wake.notify_one();
            return;
        }

        let (run_id, steer_supported) = {
            let app = lock_app(&self.app);
            let transcript = app.transcript();
            (
                transcript.active_run_id().map(str::to_string),
                transcript.steer_supported(),
            )
        };
        match plan_steer(SteerInput {
            busy: true,
            run_id,
            steer_supported,
            text: text.to_string(),
        }) {
            SteerPlan::Command => {}
            SteerPlan::Idle => self.run_prompt(&session_id, text).await,
            SteerPlan::Queue { .. } => self.queue_prompt(text),
            SteerPlan::Steer { expected_run_id } => {
                self.submit_steer(&session_id, text, &expected_run_id).await;
            }
        }
        self.wake.notify_one();
    }

    async fn run_prompt(&self, session_id: &str, first_text: &str) {
        let mut text = first_text.to_string();
        loop {
            {
                let mut app = lock_app(&self.app);
                if app.transcript().is_busy() {
                    return;
                }
                app.transcript_mut().set_now(now_ms());
                app.transcript_mut().begin_prompt(&text);
            }
            self.wake.notify_one();

            let turn_ms = self.current_timeouts().turn.ms.max(1);
            let result = self
                .client
                .prompt(
                    session_id,
                    json!([{"type": "text", "text": text}]),
                    Some(Duration::from_millis(turn_ms)),
                )
                .await;

            self.permissions.cancel_all();
            {
                let mut app = lock_app(&self.app);
                app.transcript_mut().finish_prompt();
                match &result {
                    Ok(response) => {
                        let stop = response
                            .get("stopReason")
                            .and_then(Value::as_str)
                            .unwrap_or("end_turn");
                        if stop != "end_turn" && stop != "cancelled" {
                            app.transcript_mut()
                                .notice(format!("⚠ turn ended: {stop}"));
                        }
                    }
                    Err(err) => {
                        if !matches!(err, AcpError::Stopped) {
                            app.transcript_mut().notice(format!("⚠ {err}"));
                        }
                    }
                }
            }
            self.abandon_pending_steers("steer not delivered (the turn ended)");
            self.wake.notify_one();

            let next = lock_optional(&self.pending_prompt).take();
            match next {
                Some(next_text) => text = next_text,
                None => break,
            }
        }
    }

    fn queue_prompt(&self, text: &str) {
        let stored = {
            let mut pending = lock_optional(&self.pending_prompt);
            if pending.is_some() {
                false
            } else {
                *pending = Some(text.to_string());
                true
            }
        };
        let mut app = lock_app(&self.app);
        if stored {
            app.transcript_mut()
                .notice(format!("⧗ queued for after this turn: {text}"));
        } else {
            let restored = restore_draft(&mut app, text);
            let suffix = if restored {
                " — this one is back in the composer"
            } else {
                ""
            };
            app.transcript_mut().notice(format!(
                "⚠ a prompt is already queued for after this turn{suffix}"
            ));
        }
        drop(app);
        self.wake.notify_one();
    }

    async fn submit_steer(&self, session_id: &str, text: &str, expected_run_id: &str) {
        let steer_id = {
            let mut app = lock_app(&self.app);
            let id = app.transcript_mut().add_steer_line(text);
            drop(app);
            lock_steers(&self.pending_steers).push(PendingSteer {
                id,
                text: text.to_string(),
                message_id: None,
                acked: false,
            });
            id
        };
        self.wake.notify_one();

        let client: &dyn RequestClient = self.client.as_ref();
        match steer_session(client, session_id, text, expected_run_id).await {
            Ok(response) => {
                let message_id = response
                    .get("messageId")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let delivered = message_id
                    .as_ref()
                    .map(|id| lock_ids(&self.steer_delivered_ids).contains(id))
                    .unwrap_or(false);
                let acked = message_id
                    .as_ref()
                    .map(|id| lock_ids(&self.steer_ack_ids).contains(id))
                    .unwrap_or(false);
                let mut app = lock_app(&self.app);
                let mut pending = lock_steers(&self.pending_steers);
                if delivered {
                    if let Some(pos) = pending.iter().position(|entry| entry.id == steer_id) {
                        let entry = pending.remove(pos);
                        app.transcript_mut().remove_steer_line(entry.id);
                    }
                    if let Some(id) = &message_id {
                        lock_ids(&self.steer_delivered_ids).remove(id);
                    }
                } else if let Some(entry) = pending.iter_mut().find(|entry| entry.id == steer_id) {
                    entry.message_id = message_id;
                    if acked && !entry.acked {
                        entry.acked = true;
                        app.transcript_mut().mark_steer_acked(steer_id);
                    }
                }
            }
            Err(err) => {
                let message = err.to_string();
                let removed = {
                    let mut app = lock_app(&self.app);
                    let mut pending = lock_steers(&self.pending_steers);
                    match pending.iter().position(|entry| entry.id == steer_id) {
                        Some(pos) => {
                            let entry = pending.remove(pos);
                            app.transcript_mut().remove_steer_line(entry.id);
                            true
                        }
                        None => false,
                    }
                };
                if !removed {
                    return;
                }
                match classify_steer_error(&message) {
                    SteerErrorKind::Unsupported => {
                        {
                            let mut app = lock_app(&self.app);
                            app.transcript_mut().set_steer_supported(false);
                            if !self.steer_unsupported_warned.swap(true, Ordering::SeqCst) {
                                app.transcript_mut().notice(
                                    "⚠ This goose cannot steer a running turn — Enter during a turn now queues the text for after it.",
                                );
                            }
                        }
                        self.queue_prompt(text);
                    }
                    SteerErrorKind::NoActiveRun => self.queue_prompt(text),
                    SteerErrorKind::Other => {
                        let mut app = lock_app(&self.app);
                        let restored = restore_draft(&mut app, text);
                        let suffix = if restored {
                            " — the text is back in the composer"
                        } else {
                            ""
                        };
                        app.transcript_mut()
                            .notice(format!("⚠ steer rejected: {message}{suffix}"));
                    }
                }
            }
        }
        self.wake.notify_one();
    }

    fn abandon_pending_steers(&self, reason: &str) {
        let mut app = lock_app(&self.app);
        let taken: Vec<PendingSteer> = {
            let mut pending = lock_steers(&self.pending_steers);
            pending.drain(..).collect()
        };
        lock_ids(&self.steer_ack_ids).clear();
        lock_ids(&self.steer_delivered_ids).clear();
        if taken.is_empty() {
            return;
        }
        for entry in &taken {
            app.transcript_mut().remove_steer_line(entry.id);
        }
        let text = taken
            .iter()
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let restored = restore_draft(&mut app, &text);
        let suffix = if restored {
            " — the text is back in the composer"
        } else {
            ""
        };
        app.transcript_mut()
            .notice(format!("⚠ {reason}{suffix}"));
    }

    /// One watchdog tick: cancel a silent turn when the idle/tool threshold
    /// (resolved from env > project > default on every tick) is exceeded.
    pub async fn watchdog_tick(&self) {
        let Some(session_id) = self.session_id() else {
            return;
        };
        let (busy, awaiting_user, cancel_requested, last_activity, running_tool) = {
            let app = lock_app(&self.app);
            let transcript = app.transcript();
            (
                transcript.is_busy(),
                app.permission_prompt().is_some() || app.choice_menu().is_some(),
                transcript.cancel_requested(),
                transcript.last_agent_activity(),
                transcript.running_tool_name(),
            )
        };
        if !busy {
            return;
        }
        let timeouts = self.current_timeouts();
        let decision = plan_idle_action(&IdleGuardInput {
            now: now_ms().max(0) as u64,
            last_activity: last_activity.max(0) as u64,
            busy,
            has_session: true,
            exiting: false,
            agent_dead: self.agent_dead.load(Ordering::SeqCst),
            cancel_requested,
            awaiting_user,
            running_tool,
            idle_ms: timeouts.idle.ms,
            tool_ms: timeouts.tool.ms,
        });
        let IdleGuardDecision::Cancel { reason } = decision else {
            return;
        };
        {
            let mut app = lock_app(&self.app);
            let transcript = app.transcript_mut();
            if !transcript.is_busy() || transcript.cancel_requested() {
                return;
            }
            transcript.set_cancel_requested(true);
            transcript.set_loader_cancelling();
            transcript.notice(format!("⚠ {reason}"));
        }
        self.wake.notify_one();
        self.client.cancel(&session_id).await;
    }

    /// Ask the agent to cancel the running turn.
    pub async fn cancel(&self) {
        let Some(session_id) = self.session_id() else {
            return;
        };
        {
            let mut app = lock_app(&self.app);
            if app.transcript().is_busy() {
                app.transcript_mut().set_cancel_requested(true);
                app.transcript_mut().set_loader_cancelling();
            }
        }
        self.permissions.cancel_all();
        self.wake.notify_one();
        self.client.cancel(&session_id).await;
    }

    /// Commands the chat answers itself. Returns `true` when handled.
    async fn handle_local_command(&self, text: &str) -> bool {
        let mut parts = text.trim_start_matches('/').split_whitespace();
        let command = parts.next().unwrap_or("");
        let args: Vec<&str> = parts.collect();
        match command {
            "help" => {
                let mut app = lock_app(&self.app);
                let transcript = app.transcript_mut();
                transcript.notice(CHAT_COMMANDS_LINE);
                let goose = if transcript.goose_commands().is_empty() {
                    "goose also has its own commands (/compact, /clear, /status…) — its list is not here yet, try /help again.".to_string()
                } else {
                    format!(
                        "goose:    {}  (any other /command goes to the agent too)",
                        format_goose_command_names(transcript.goose_commands())
                    )
                };
                transcript.notice(goose);
                transcript.notice(
                    "Tab (or just `/`) opens the same list in the composer · ↑/↓ pick · Enter applies · Esc closes",
                );
                true
            }
            "timeout" => {
                let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
                self.apply_timeout_command(&args);
                true
            }
            "config" | "settings" | "setting" => {
                self.show_config_menu().await;
                true
            }
            "model" => {
                match args.first().copied() {
                    Some("fetch") => self.fetch_models_for_current_provider().await,
                    Some(_) => {
                        self.apply_config_change(ConfigChange::Model, &args.join(" "))
                            .await;
                    }
                    None => self.show_model_menu().await,
                }
                true
            }
            "provider" => {
                match args.first().copied() {
                    Some(_) => {
                        self.apply_config_change(ConfigChange::Provider, &args.join(" "))
                            .await;
                    }
                    None => self.show_provider_menu().await,
                }
                true
            }
            "effort" | "thinking" => {
                match args.first().copied() {
                    Some(_) => {
                        self.apply_config_change(ConfigChange::Effort, &args.join(" "))
                            .await;
                    }
                    None => self.show_effort_menu().await,
                }
                true
            }
            "session" => {
                match args.first().copied() {
                    None => self.show_session_menu().await,
                    Some("new") => self.new_session().await,
                    Some("rename") => {
                        if args.len() > 1 {
                            self.rename_current_session(&args[1..].join(" ")).await;
                        } else {
                            self.prompt_rename();
                        }
                    }
                    Some("fork") => self.fork_session().await,
                    Some(_) => {
                        self.change_session(&args.join(" ")).await;
                    }
                }
                true
            }
            "rename" => {
                if args.is_empty() {
                    self.prompt_rename();
                } else {
                    self.rename_current_session(&args.join(" ")).await;
                }
                true
            }
            "fork" => {
                self.fork_session().await;
                true
            }
            "set" => {
                if args.is_empty() {
                    self.show_set_menu().await;
                } else {
                    self.change_set(&args.join(" ")).await;
                }
                true
            }
            "fetch" => {
                self.fetch_models_for_current_provider().await;
                true
            }
            "edit" => {
                let mut app = lock_app(&self.app);
                app.transcript_mut()
                    .notice("⚠ Use Ctrl+E (or /edit in the composer) to compose the prompt in $EDITOR.");
                true
            }
            _ => false,
        }
    }

    fn prompt_rename(&self) {
        self.awaiting_rename.store(true, Ordering::SeqCst);
        let mut app = lock_app(&self.app);
        app.set_awaiting_rename(true);
        app.transcript_mut()
            .notice("✎ Type the new session title and press Enter (a /command still works)");
        self.wake.notify_one();
    }

    /// Esc during the session-title prompt.
    pub fn cancel_rename(&self) {
        self.awaiting_rename.store(false, Ordering::SeqCst);
        let mut app = lock_app(&self.app);
        app.set_awaiting_rename(false);
        app.transcript_mut().notice("Rename cancelled.");
        self.wake.notify_one();
    }

    // ─── Overlay menus ──────────────────────────────────────────────────────

    async fn show_config_menu(&self) {
        let items = [
            ("provider", "Change Provider"),
            ("model", "Change Model"),
            ("effort", "Change Thinking Effort"),
            ("timeouts", "Change Timeouts"),
            ("set", "Change Set"),
            ("session", "Change Session"),
        ]
        .into_iter()
        .map(|(value, label)| ChoiceItem {
            value: value.to_string(),
            label: label.to_string(),
            description: None,
        })
        .collect();
        let Some(value) = self.choose("Configuration", items).await else {
            return;
        };
        match value.as_str() {
            "provider" => self.show_provider_menu().await,
            "model" => self.show_model_menu().await,
            "effort" => self.show_effort_menu().await,
            "timeouts" => self.show_timeouts_menu().await,
            "set" => self.show_set_menu().await,
            "session" => self.show_session_menu().await,
            _ => {}
        }
    }

    async fn show_provider_menu(&self) {
        let (options, current) = {
            let app = lock_app(&self.app);
            (
                app.transcript()
                    .config_options()
                    .map(|options| options.to_vec())
                    .unwrap_or_default(),
                app.provider().to_string(),
            )
        };
        let choices = config_option(&options, "provider")
            .map(option_choices)
            .unwrap_or_default();
        if choices.is_empty() {
            let mut app = lock_app(&self.app);
            app.transcript_mut().notice(
                "⚠ No provider list available (config options missing). Use /provider <name> or restart.",
            );
            return;
        }
        let history = self
            .read_project_meta()
            .map(|meta| meta.provider_history)
            .unwrap_or_default();
        let mut items = order_by_usage(&choices, &history, |item| item.value.as_str());
        for item in &mut items {
            if item.value == current && item.description.is_none() {
                item.description = Some("current".into());
            }
        }
        items.push(ChoiceItem {
            value: "cancel".into(),
            label: "Cancel".into(),
            description: None,
        });
        if let Some(value) = self.choose("Select Provider", items).await {
            if value != "cancel" {
                self.apply_config_change(ConfigChange::Provider, &value)
                    .await;
            }
        }
    }

    async fn show_model_menu(&self) {
        let (options, current_provider, current_model) = {
            let app = lock_app(&self.app);
            (
                app.transcript()
                    .config_options()
                    .map(|options| options.to_vec())
                    .unwrap_or_default(),
                app.provider().to_string(),
                app.model().to_string(),
            )
        };
        let goose_options = goose_model_options(&options);
        // Only `custom_*` providers keep a JSON model list.
        let custom_models: Vec<CustomProviderModelOption> = if current_provider.starts_with("custom_") {
            get_custom_provider_models(&self.goose_custom_providers_dir(), &current_provider)
        } else {
            Vec::new()
        };
        let history = self
            .read_project_meta()
            .and_then(|meta| meta.model_history.get(&current_provider).cloned())
            .unwrap_or_default();
        let mut items: Vec<ChoiceItem> = order_model_menu(
            &merge_model_options(&goose_options, &custom_models),
            &history,
        )
        .into_iter()
        .map(|item| {
            if item.value == current_model {
                ChoiceItem {
                    value: item.value,
                    label: format!("✦ {}", item.label),
                    description: Some(item.description.unwrap_or_else(|| "current".into())),
                }
            } else {
                ChoiceItem {
                    value: item.value,
                    label: item.label,
                    description: item.description,
                }
            }
        })
        .collect();
        if items.is_empty() {
            let mut app = lock_app(&self.app);
            app.transcript_mut().notice(
                "goose reported no model list for this session — fetch it from the provider, or use /model <name>.",
            );
        }
        items.push(ChoiceItem {
            value: "!fetch".into(),
            label: "🔄 Fetch models from API".into(),
            description: Some(current_provider),
        });
        items.push(ChoiceItem {
            value: "cancel".into(),
            label: "Cancel".into(),
            description: None,
        });
        let Some(value) = self.choose("Select Model", items).await else {
            return;
        };
        match value.as_str() {
            "cancel" => {}
            "!fetch" => self.fetch_models_for_current_provider().await,
            model => {
                self.apply_config_change(ConfigChange::Model, model).await;
            }
        }
    }

    async fn show_effort_menu(&self) {
        let option = {
            let app = lock_app(&self.app);
            app.transcript()
                .config_options()
                .and_then(|options| config_option(options, "thinking_effort").cloned())
        };
        let Some(option) = option else {
            let mut app = lock_app(&self.app);
            app.transcript_mut().notice(
                "⚠ goose did not report a thinking_effort option for this session — it is not offered here.",
            );
            return;
        };
        let mut items = option_choices(&option);
        if items.is_empty() {
            let mut app = lock_app(&self.app);
            app.transcript_mut().notice(
                "⚠ goose did not report a thinking_effort option for this session — it is not offered here.",
            );
            return;
        }
        items.push(ChoiceItem {
            value: "cancel".into(),
            label: "Cancel".into(),
            description: None,
        });
        if let Some(value) = self.choose("Select Thinking Effort", items).await {
            if value != "cancel" {
                self.apply_config_change(ConfigChange::Effort, &value).await;
            }
        }
    }

    async fn show_session_menu(&self) {
        let current_id = self.session_id();
        let cwd = {
            let app = lock_app(&self.app);
            app.cwd().to_string()
        };
        let dirs = project_session_dirs(Path::new(&cwd));
        let sessions: Vec<ChoiceItem> = self
            .all_sessions()
            .into_iter()
            .filter(|session| Some(&session.id) != current_id.as_ref())
            .filter(|session| working_dir_matches(&session.working_dir, &dirs))
            .map(|session| {
                let label = if session.name.is_empty() {
                    session.id.clone()
                } else {
                    session.name.clone()
                };
                let kind = session.session_type.as_deref().unwrap_or("user");
                ChoiceItem {
                    value: session.id,
                    label,
                    description: Some(format!("{} msg · {kind}", session.message_count)),
                }
            })
            .collect();
        let mut items = vec![
            ChoiceItem {
                value: "!rename".into(),
                label: "✎ Rename current session".into(),
                description: None,
            },
            ChoiceItem {
                value: "!fork".into(),
                label: "⑂ Fork current session".into(),
                description: None,
            },
        ];
        items.extend(sessions);
        items.push(ChoiceItem {
            value: "new".into(),
            label: "＋ New Session".into(),
            description: None,
        });
        items.push(ChoiceItem {
            value: "cancel".into(),
            label: "Cancel".into(),
            description: None,
        });
        let Some(value) = self.choose("Select Session", items).await else {
            return;
        };
        match value.as_str() {
            "new" => self.new_session().await,
            "!rename" => self.prompt_rename(),
            "!fork" => self.fork_session().await,
            "cancel" => {}
            id => self.change_session(id).await,
        }
    }

    async fn change_session(&self, name_or_id: &str) {
        if lock_app(&self.app).transcript().is_busy() {
            let mut app = lock_app(&self.app);
            app.transcript_mut()
                .notice("⚠ Cannot switch sessions while a turn is in progress.");
            self.wake.notify_one();
            return;
        }
        if self.session_id().is_none() {
            return;
        }
        let target = self
            .all_sessions()
            .into_iter()
            .find(|session| session.id == name_or_id || session.name == name_or_id);
        let Some(target) = target else {
            let mut app = lock_app(&self.app);
            app.transcript_mut()
                .notice(format!("⚠ Session \"{name_or_id}\" not found."));
            self.wake.notify_one();
            return;
        };
        let cwd = {
            let app = lock_app(&self.app);
            app.cwd().to_string()
        };
        // goose replays the loaded conversation as `session/update`
        // notifications *before* answering `session/load`, so the old
        // transcript must be cleared before the request — clearing after the
        // response would wipe the replayed history.
        {
            let mut app = lock_app(&self.app);
            app.transcript_mut().reset();
            app.reset_scroll();
            app.clear_selection();
        }
        self.wake.notify_one();
        let loaded = self
            .client
            .load_session(json!({
                "cwd": cwd,
                "sessionId": target.id,
                "mcpServers": [],
            }))
            .await;
        let loaded = match loaded {
            Ok(loaded) => loaded,
            Err(err) => {
                let mut app = lock_app(&self.app);
                app.transcript_mut()
                    .notice(format!("⚠ Failed to switch session: {err}"));
                self.wake.notify_one();
                return;
            }
        };
        let title = if target.name.is_empty() {
            target.id.clone()
        } else {
            target.name.clone()
        };
        let options = loaded
            .get("configOptions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        *lock_optional(&self.session_id) = Some(target.id.clone());
        {
            let mut app = lock_app(&self.app);
            app.transcript_mut().set_session_title(&title);
            app.transcript_mut().notice(format!(
                "─── Switched to session: {title} ({}) ───",
                target.id
            ));
            if !options.is_empty() {
                app.transcript_mut().set_config_options(&options);
            }
        }
        let before = SessionConfig {
            provider: option_value(&Value::Array(options.clone()), "provider"),
            model: option_value(&Value::Array(options.clone()), "model"),
            thinking_effort: None,
        };
        let desired = self.desired_current_config();
        let client: &dyn RequestClient = self.client.as_ref();
        let outcome =
            apply_session_config(client, &target.id, &desired, &SessionConfig::default()).await;
        self.apply_config_outcome(outcome, &before);
        self.apply_resumed_extensions(&target.id, "switched session").await;
        self.wake.notify_one();
    }

    async fn show_set_menu(&self) {
        let sets = list_session_sets(&self.sets_dir());
        let history: Vec<String> = self
            .read_project_meta()
            .map(|meta| meta.set_history)
            .unwrap_or_default()
            .into_iter()
            .map(|key| to_menu_set_value(&key).to_string())
            .collect();
        let current = self.current_set_snapshot();
        let current_value = to_menu_set_value(&current.key).to_string();
        let mut items: Vec<ChoiceItem> = sets
            .values()
            .map(|set| ChoiceItem {
                value: set.name.clone(),
                label: set.title.clone(),
                description: None,
            })
            .collect();
        items.push(ChoiceItem {
            value: "default".into(),
            label: "Default (goose config.yaml)".into(),
            description: None,
        });
        items.push(ChoiceItem {
            value: "none".into(),
            label: "None".into(),
            description: None,
        });
        let mut items = order_by_usage(&items, &history, |item| item.value.as_str());
        for item in &mut items {
            if item.value == current_value {
                item.description = Some("current".into());
            }
        }
        items.push(ChoiceItem {
            value: "cancel".into(),
            label: "Cancel".into(),
            description: None,
        });
        let Some(value) = self.choose("Select Set", items).await else {
            return;
        };
        if value != "cancel" {
            self.change_set(&value).await;
        }
    }

    /// `/set <name|default|none>` and the set menu: apply a set live.
    async fn change_set(&self, name: &str) {
        if lock_optional(&self.session_id).is_none() {
            return;
        }
        if lock_app(&self.app).transcript().is_busy() {
            self.notice_warning("Cannot change the set while a turn is in progress.");
            return;
        }
        let (new_set, use_default, key, label, notice_label) = if name == "default" {
            (
                None,
                true,
                DEFAULT_PROFILE_SENTINEL.to_string(),
                "Default".to_string(),
                "Default (goose config.yaml)".to_string(),
            )
        } else if name == "none" {
            (
                None,
                false,
                String::new(),
                "None".to_string(),
                "None".to_string(),
            )
        } else {
            match get_session_set(&self.sets_dir(), name) {
                Some(set) => {
                    let title = set.title.clone();
                    let key = set.name.clone();
                    (Some(set), false, key, title.clone(), title)
                }
                None => {
                    self.notice_warning(&format!("Set \"{name}\" not found."));
                    return;
                }
            }
        };

        // Resolve the new plan before touching the session: a bad extension
        // reference must be reported, not half-applied.
        let (plan, warnings) = self.build_set_plan(&new_set, use_default);
        for warning in warnings {
            self.notice_warning(&warning);
        }

        let session_id = lock_optional(&self.session_id).clone().unwrap_or_default();
        let client: &dyn RequestClient = self.client.as_ref();
        let prompt = new_set
            .as_ref()
            .map(|set| set.system_prompt.as_str())
            .unwrap_or("");
        match apply_system_prompt(client, &session_id, prompt).await {
            Ok(()) => {
                let suffix = if prompt.is_empty() {
                    "(system prompt cleared)"
                } else {
                    "(system prompt applied)"
                };
                self.notice_plain(&format!("⚙ Set changed to {notice_label} {suffix}"));
            }
            Err(error) => {
                self.notice_warning(&format!("System prompt not applied: {error}"));
            }
        }

        let unsupported = plan
            .profile_plan
            .as_ref()
            .map(|profile_plan| profile_plan.unsupported.clone())
            .unwrap_or_default();
        self.store_current_set(new_set, use_default, key, plan);
        self.apply_resumed_extensions(&session_id, "running session").await;
        if !unsupported.is_empty() {
            let parts: Vec<String> = unsupported
                .iter()
                .map(|entry| format!("{} ({})", entry.name, entry.reason))
                .collect();
            self.notice_warning(&format!(
                "cannot apply through ACP, left as-is: {}",
                parts.join(", ")
            ));
        }
        {
            let mut app = lock_app(&self.app);
            app.set_set_label(Some(&label));
        }
        self.persist_selection();
        self.wake.notify_one();
    }

    /// Fetch the current provider's model list from its own API, let the user
    /// pick one and apply it (port of `fetchModelsForCurrentProvider`).
    async fn fetch_models_for_current_provider(&self) {
        let provider_name = lock_app(&self.app).provider().to_string();
        let provider = current_provider_config(
            &self.goose_config_path(),
            &self.goose_custom_providers_dir(),
            &provider_name,
        );
        let Some(provider) = provider.filter(|provider| provider.http_base_url().is_some()) else {
            self.notice_warning(&format!(
                "\"{provider_name}\" is not an HTTP provider with a base_url — cannot fetch models. Use /model <name>."
            ));
            return;
        };
        let base_url = provider.http_base_url().unwrap_or_default().to_string();
        if !provider.has_auth_token() {
            self.notice_plain(&format!(
                "(no key for \"{}\" — asking without Authorization)",
                provider.name
            ));
        }
        self.notice_plain(&format!("🔄 Fetching models from {base_url}…"));
        match fetch_models(&provider).await {
            Ok(models) if models.is_empty() => {
                self.notice_warning("The API returned no models.");
            }
            Ok(models) => {
                self.notice_plain(&format!(
                    "Found {} model(s) at {}.",
                    models.len(),
                    provider.name
                ));
                let history = self
                    .read_project_meta()
                    .and_then(|meta| meta.model_history.get(&provider.name).cloned())
                    .unwrap_or_default();
                let items: Vec<ChoiceItem> = models
                    .iter()
                    .map(|model| {
                        let mut details = vec![match model.context_limit {
                            Some(limit) => format!("context: {}", format_number(limit)),
                            None => "context: 128k default".to_string(),
                        }];
                        if model.supports_vision == Some(true) {
                            details.push("vision".into());
                        }
                        if model.supports_reasoning == Some(true) {
                            details.push("reasoning".into());
                        }
                        ChoiceItem {
                            value: model.id.clone(),
                            label: model.id.clone(),
                            description: Some(details.join(" · ")),
                        }
                    })
                    .collect();
                let items: Vec<ChoiceItem> =
                    order_by_usage(&items, &history, |item| item.value.as_str());
                let title = format!("Models from {}", provider.name);
                if let Some(value) = self.choose(&title, items).await {
                    if let Some(picked) = models.iter().find(|model| model.id == value) {
                        self.apply_fetched_model(picked, &provider).await;
                    }
                }
            }
            Err(error) => {
                self.notice_warning(&format!("Failed to fetch models: {error}"));
            }
        }
    }

    /// Apply a fetched model and, for `custom_*` providers, record a model the
    /// provider JSON does not list yet (so both wizards see the same list).
    async fn apply_fetched_model(&self, model: &ApiModelInfo, provider: &ProviderInfo) {
        self.apply_config_change(ConfigChange::Model, &model.id).await;
        if provider.name.starts_with("custom_") {
            let custom_dir = self.goose_custom_providers_dir();
            if !is_model_in_custom_provider_json(&custom_dir, &provider.name, &model.id) {
                let context_limit = model.context_limit.unwrap_or(128_000);
                if add_model_to_custom_provider_json(
                    &custom_dir,
                    &provider.name,
                    &model.id,
                    Some(context_limit),
                    model.supports_vision,
                    model.supports_reasoning,
                ) {
                    let mut extra = String::new();
                    if model.supports_vision == Some(true) {
                        extra.push_str(", supports_vision: true");
                    }
                    if model.supports_reasoning == Some(true) {
                        extra.push_str(", reasoning: true");
                    }
                    self.notice_plain(&format!(
                        "⚙ Added \"{}\" to {} (context_limit: {}{})",
                        model.id,
                        provider.name,
                        format_number(context_limit),
                        extra
                    ));
                    self.refresh_usage_context_limit();
                }
            }
        }
    }

    async fn show_timeouts_menu(&self) {
        let state = self.current_timeouts();
        let items = vec![
            ChoiceItem {
                value: "idle".into(),
                label: format!("Idle timeout — {}", describe_timeout(&state.idle)),
                description: None,
            },
            ChoiceItem {
                value: "tool".into(),
                label: format!("Tool timeout — {}", describe_timeout(&state.tool)),
                description: None,
            },
            ChoiceItem {
                value: "hard".into(),
                label: format!("Hard cap — {}", describe_timeout(&state.turn)),
                description: None,
            },
            ChoiceItem {
                value: "cancel".into(),
                label: "Cancel".into(),
                description: None,
            },
        ];
        if let Some(value) = self.choose("Timeouts", items).await {
            if value == "idle" || value == "tool" {
                self.show_timeout_presets(&value).await;
            }
        }
    }

    async fn show_timeout_presets(&self, kind: &str) {
        const PRESETS: &[&str] = &["30s", "5m", "15m", "30m", "1h", "2h", "off"];
        let mut items: Vec<ChoiceItem> = PRESETS
            .iter()
            .map(|value| ChoiceItem {
                value: (*value).to_string(),
                label: (*value).to_string(),
                description: None,
            })
            .collect();
        items.push(ChoiceItem {
            value: "reset".into(),
            label: "Reset (back to the set / default)".into(),
            description: None,
        });
        items.push(ChoiceItem {
            value: "cancel".into(),
            label: "Cancel".into(),
            description: None,
        });
        let title = if kind == "idle" {
            "Idle timeout"
        } else {
            "Tool timeout"
        };
        let Some(value) = self.choose(title, items).await else {
            return;
        };
        if value == "cancel" {
            return;
        }
        let args = if value == "reset" {
            vec!["reset".to_string(), kind.to_string()]
        } else if kind == "idle" {
            vec![value]
        } else {
            vec!["tool".to_string(), value]
        };
        self.apply_timeout_command(&args);
    }

    fn current_timeouts(&self) -> TimeoutsState {
        let cwd = lock_app(&self.app).cwd().to_string();
        let saved = self
            .project_meta_path(&cwd)
            .map(|path| read_project_timeouts(&path))
            .unwrap_or_default();
        let set = self.current_set_timeouts();
        build_timeouts(set.as_ref(), &saved, &ProcessEnv)
    }

    fn read_project_meta(&self) -> Option<ProjectMeta> {
        let cwd = lock_app(&self.app).cwd().to_string();
        let path = self.project_meta_path(&cwd)?;
        read_project_meta(&path)
    }

    /// The project's last used provider/model pair (`providerHistory[0]` and
    /// `modelHistory[provider][0]`), the same pair the TS wizard/launcher
    /// applies to a new or resumed session.
    fn remembered_config(&self, cwd: &str) -> Option<SessionConfig> {
        let path = self.project_meta_path(cwd)?;
        let meta = read_project_meta(&path)?;
        let provider = meta.provider_history.first()?.clone();
        let model = meta
            .model_history
            .get(&provider)?
            .first()?
            .clone();
        Some(SessionConfig {
            provider: Some(provider),
            model: Some(model),
            thinking_effort: None,
        })
    }

    fn persist_selection(&self) {
        let cwd = lock_app(&self.app).cwd().to_string();
        let Some(path) = self.project_meta_path(&cwd) else {
            return;
        };
        let (provider, model) = {
            let app = lock_app(&self.app);
            (app.provider().to_string(), app.model().to_string())
        };
        if provider.is_empty() || model.is_empty() {
            return;
        }
        let key = self.current_set_snapshot().key;
        write_project_meta(&path, &provider, &model, Some(&key));
    }

    /// Sets live in `<rossii config dir>/sets`.
    fn sets_dir(&self) -> PathBuf {
        if let Some(dir) = &self.rossii_config_dir {
            return dir.join("sets");
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        resolve_config_dir(&home, &ProcessEnv).join("sets")
    }

    /// Goose's profile (`~/.config/goose/config.yaml`).
    fn goose_config_path(&self) -> PathBuf {
        if let Some(path) = &self.goose_config_path {
            return path.clone();
        }
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(".config/goose/config.yaml")
    }

    /// Goose's custom provider JSONs (`~/.config/goose/custom_providers`,
    /// next to the config.yaml path).
    fn goose_custom_providers_dir(&self) -> PathBuf {
        let config_path = self.goose_config_path();
        config_path
            .parent()
            .map(|dir| dir.join("custom_providers"))
            .unwrap_or_else(|| PathBuf::from("custom_providers"))
    }

    fn current_set_snapshot(&self) -> CurrentSet {
        self.current_set
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn store_current_set(&self, set: Option<SessionSet>, use_default: bool, key: String, plan: ExtensionPlan) {
        let mut current = self
            .current_set
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        current.set = set;
        current.use_default_profile = use_default;
        current.key = key;
        current.plan = plan;
    }

    fn current_set_system_prompt(&self) -> String {
        self.current_set_snapshot()
            .set
            .map(|set| set.system_prompt)
            .unwrap_or_default()
    }

    fn current_set_timeouts(&self) -> Option<SessionSet> {
        self.current_set_snapshot().set
    }

    fn notice_warning(&self, text: &str) {
        self.notice_plain(&format!("⚠ {text}"));
    }

    fn notice_plain(&self, text: &str) {
        let mut app = lock_app(&self.app);
        app.transcript_mut().notice(text.to_string());
        self.wake.notify_one();
    }

    fn build_set_plan(&self, set: &Option<SessionSet>, use_default: bool) -> (ExtensionPlan, Vec<String>) {
        let config_path = self.goose_config_path();
        let profile = list_goose_extensions(&config_path);
        plan_for_set(set.as_ref(), use_default, &profile, &config_path)
    }

    fn set_label(set: &Option<SessionSet>, use_default: bool) -> Option<String> {
        if use_default {
            Some("Default".into())
        } else {
            set.as_ref().map(|set| set.title.clone())
        }
    }

    /// Resolve a stored set key (`""` = None, `__default__` = goose's profile,
    /// else a set name).
    fn resolve_set_key(&self, raw: &str) -> (Option<SessionSet>, bool, String) {
        if raw == DEFAULT_PROFILE_SENTINEL {
            return (None, true, DEFAULT_PROFILE_SENTINEL.to_string());
        }
        if raw.is_empty() {
            return (None, false, String::new());
        }
        match get_session_set(&self.sets_dir(), raw) {
            Some(set) => {
                let key = set.name.clone();
                (Some(set), false, key)
            }
            None => (None, false, String::new()),
        }
    }

    /// Pick the project's last set (as the wizard does) and build its plan
    /// before the session is created.
    fn configure_startup_set(&self, cwd: &str) {
        let key = self
            .project_meta_path(cwd)
            .and_then(|path| read_project_meta(&path))
            .and_then(|meta| meta.set_history.into_iter().next())
            .unwrap_or_default();
        let (set, use_default, key) = self.resolve_set_key(&key);
        let (plan, warnings) = self.build_set_plan(&set, use_default);
        let label = Self::set_label(&set, use_default);
        self.store_current_set(set, use_default, key, plan);
        {
            let mut app = lock_app(&self.app);
            app.set_set_label(label.as_deref());
        }
        for warning in warnings {
            self.notice_warning(&warning);
        }
        self.wake.notify_one();
    }

    /// `session/load` restores the stored extension set: bring it in line with
    /// the selected plan by diffing.
    async fn apply_resumed_extensions(&self, session_id: &str, context: &str) {
        let current = self.current_set_snapshot();
        if !(current.plan.exact_set || current.plan.profile_plan.is_some()) {
            return;
        }
        let client: &dyn RequestClient = self.client.as_ref();
        let outcome =
            reconcile_session_extensions(client, session_id, &current.plan, context).await;
        for warning in outcome.warnings {
            self.notice_warning(&warning);
        }
        if let Some(notice) = outcome.notice {
            self.notice_plain(&notice);
        }
        if let Some(profile_plan) = &current.plan.profile_plan {
            if !profile_plan.unsupported.is_empty() {
                let parts: Vec<String> = profile_plan
                    .unsupported
                    .iter()
                    .map(|entry| format!("{} ({})", entry.name, entry.reason))
                    .collect();
                self.notice_warning(&format!(
                    "the default profile has extensions ACP cannot load, so they were left untouched: {}",
                    parts.join(", ")
                ));
            }
        }
    }

    fn project_meta_path(&self, cwd: &str) -> Option<PathBuf> {
        if cwd.is_empty() {
            return None;
        }
        let dir = match &self.projects_dir {
            Some(dir) => dir.clone(),
            None => {
                let home = std::env::var_os("HOME")?;
                resolve_projects_dir(Path::new(&home), &ProcessEnv)
            }
        };
        Some(project_meta_path(&dir, Path::new(cwd)))
    }

    /// `/timeout [show|30m|tool 1h|reset [idle|tool]]`.
    fn apply_timeout_command(&self, args: &[String]) {
        let cwd = lock_app(&self.app).cwd().to_string();
        let Some(meta_path) = self.project_meta_path(&cwd) else {
            let mut app = lock_app(&self.app);
            app.transcript_mut().notice(
                "⚠ Could not save the timeout for this project: cannot resolve the project meta path",
            );
            return;
        };
        let set = self.current_set_timeouts();
        let notices = run_timeout_command(args, &meta_path, &ProcessEnv, set.as_ref());
        let mut app = lock_app(&self.app);
        for notice in notices {
            app.transcript_mut().notice(notice);
        }
    }

    fn desired_current_config(&self) -> SessionConfig {
        let app = lock_app(&self.app);
        let nonempty = |value: &str| {
            if value.is_empty() {
                None
            } else {
                Some(value.to_string())
            }
        };
        SessionConfig {
            provider: nonempty(app.provider()),
            model: nonempty(app.model()),
            thinking_effort: None,
        }
    }

    async fn new_session(&self) {
        if lock_app(&self.app).transcript().is_busy() {
            let mut app = lock_app(&self.app);
            app.transcript_mut()
                .notice("⚠ Cannot start a new session while a turn is in progress.");
            return;
        }
        let cwd = lock_app(&self.app).cwd().to_string();
        let desired = self.desired_current_config();
        let current = self.current_set_snapshot();
        let enabled = if current.set.is_some() && !current.use_default_profile {
            Some(current.plan.plan.extensions.clone())
        } else {
            None
        };
        let response = self
            .client
            .new_session(json!({
                "cwd": cwd,
                "mcpServers": [],
                "_meta": new_session_meta(NewSessionMetaOptions {
                    session_title: Some("New Chat".into()),
                    enabled_extensions: enabled,
                    ..Default::default()
                }),
            }))
            .await;
        let response = match response {
            Ok(response) => response,
            Err(err) => {
                let mut app = lock_app(&self.app);
                app.transcript_mut()
                    .notice(format!("⚠ Failed to create new session: {err}"));
                return;
            }
        };
        let Some(session_id) = response
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            let mut app = lock_app(&self.app);
            app.transcript_mut()
                .notice("⚠ Failed to create new session: session/new response has no sessionId");
            return;
        };
        let options = response
            .get("configOptions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        *lock_optional(&self.session_id) = Some(session_id.clone());
        {
            let mut app = lock_app(&self.app);
            app.transcript_mut().reset();
            app.clear_selection();
            app.transcript_mut().set_session_title("New Chat");
            app.transcript_mut()
                .notice(format!("─── New session started: {session_id} ───"));
            if !options.is_empty() {
                app.transcript_mut().set_config_options(&options);
            }
        }
        let before = SessionConfig {
            provider: option_value(&Value::Array(options.clone()), "provider"),
            model: option_value(&Value::Array(options.clone()), "model"),
            thinking_effort: None,
        };
        let client: &dyn RequestClient = self.client.as_ref();
        let outcome =
            apply_session_config(client, &session_id, &desired, &SessionConfig::default()).await;
        self.apply_config_outcome(outcome, &before);
        let prompt = self.current_set_system_prompt();
        if let Err(error) = apply_system_prompt(client, &session_id, &prompt).await {
            self.notice_warning(&format!("System prompt not applied: {error}"));
        }
        self.wake.notify_one();
    }

    async fn fork_session(&self) {
        let Some(current_id) = self.session_id() else {
            return;
        };
        if lock_app(&self.app).transcript().is_busy() {
            let mut app = lock_app(&self.app);
            app.transcript_mut()
                .notice("⚠ Cannot fork while a turn is in progress.");
            return;
        }
        let cwd = lock_app(&self.app).cwd().to_string();
        let previous_title = {
            let app = lock_app(&self.app);
            app.transcript()
                .session_title()
                .unwrap_or("Session")
                .to_string()
        };
        let desired = self.desired_current_config();
        let response = self
            .client
            .fork_session(json!({
                "sessionId": current_id,
                "cwd": cwd,
                "mcpServers": [],
            }))
            .await;
        let response = match response {
            Ok(response) => response,
            Err(err) => {
                let mut app = lock_app(&self.app);
                app.transcript_mut()
                    .notice(format!("⚠ Fork failed: {err}"));
                return;
            }
        };
        let Some(new_id) = response
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            let mut app = lock_app(&self.app);
            app.transcript_mut()
                .notice("⚠ Fork failed: session/fork response has no sessionId");
            return;
        };
        let title = format!("{previous_title} (fork)");
        let client: &dyn RequestClient = self.client.as_ref();
        let _ = rename_session(client, &new_id, &title).await;
        let options = response
            .get("configOptions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        *lock_optional(&self.session_id) = Some(new_id.clone());
        {
            let mut app = lock_app(&self.app);
            app.transcript_mut().set_session_title(&title);
            if !options.is_empty() {
                app.transcript_mut().set_config_options(&options);
            }
            app.transcript_mut().notice(format!(
                "─── Forked into a new session: {title} ({new_id}) ───"
            ));
        }
        let before = SessionConfig {
            provider: option_value(&Value::Array(options.clone()), "provider"),
            model: option_value(&Value::Array(options.clone()), "model"),
            thinking_effort: None,
        };
        let outcome =
            apply_session_config(client, &new_id, &desired, &SessionConfig::default()).await;
        self.apply_config_outcome(outcome, &before);
        self.apply_resumed_extensions(&new_id, "forked session").await;
        self.wake.notify_one();
    }

    fn apply_config_outcome(
        &self,
        outcome: crate::acp::session_config::SessionConfigOutcome,
        before: &SessionConfig,
    ) {
        let changed = outcome.provider != before.provider || outcome.model != before.model;
        let clean = outcome.warning.is_none();
        {
            let mut app = lock_app(&self.app);
            if let Some(Value::Array(options)) = outcome.config_options.as_ref() {
                app.transcript_mut().set_config_options(options);
            }
            if let Some(warning) = outcome.warning {
                app.transcript_mut().notice(format!("⚠ {warning}"));
                return;
            }
            let provider = outcome
                .provider
                .or_else(|| Some(app.provider().to_string()).filter(|value| !value.is_empty()));
            let model = outcome
                .model
                .or_else(|| Some(app.model().to_string()).filter(|value| !value.is_empty()));
            if let (Some(provider), Some(model)) = (provider, model) {
                app.set_provider_model(&provider, &model);
            }
        }
        if changed && clean {
            self.refresh_usage_context_limit();
        }
    }

    async fn rename_current_session(&self, title: &str) {
        let Some(session_id) = self.session_id() else {
            return;
        };
        let next = title.trim();
        if next.is_empty() {
            let mut app = lock_app(&self.app);
            app.transcript_mut()
                .notice("⚠ Usage: /session rename <title>");
            return;
        }
        let client: &dyn RequestClient = self.client.as_ref();
        match rename_session(client, &session_id, next).await {
            Ok(()) => {
                let mut app = lock_app(&self.app);
                app.transcript_mut().set_session_title(next);
                app.transcript_mut()
                    .notice(format!("⚙ Session renamed to \"{next}\""));
            }
            Err(err) => {
                let mut app = lock_app(&self.app);
                app.transcript_mut()
                    .notice(format!("⚠ Rename failed: {err}"));
            }
        }
        self.wake.notify_one();
    }

    /// `/model <id>`, `/provider <name>`, `/effort <value>` via
    /// `session/set_config_option`.
    async fn apply_config_change(&self, change: ConfigChange, value: &str) {
        let Some(session_id) = self.session_id() else {
            let mut app = lock_app(&self.app);
            app.transcript_mut()
                .notice("⚠ No ACP session — press Esc to exit.");
            return;
        };
        let current = {
            let app = lock_app(&self.app);
            let options = app
                .transcript()
                .config_options()
                .map(|options| Value::Array(options.to_vec()))
                .unwrap_or(Value::Null);
            let provider = option_value(&options, "provider")
                .or_else(|| Some(app.provider().to_string()))
                .filter(|value| !value.is_empty());
            let model = option_value(&options, "model")
                .or_else(|| Some(app.model().to_string()))
                .filter(|value| !value.is_empty());
            let thinking_effort = option_value(&options, "thinking_effort");
            SessionConfig {
                provider,
                model,
                thinking_effort,
            }
        };
        let desired = match change {
            ConfigChange::Model => SessionConfig {
                provider: current.provider.clone(),
                model: Some(value.to_string()),
                thinking_effort: None,
            },
            // A provider switch resolves the model afterwards: either the
            // first model the new provider reports, or the model picker when
            // it reports none. Re-applying the old provider's model is wrong.
            ConfigChange::Provider => SessionConfig {
                provider: Some(value.to_string()),
                model: None,
                thinking_effort: None,
            },
            ConfigChange::Effort => SessionConfig {
                provider: current.provider.clone(),
                model: current.model.clone(),
                thinking_effort: Some(value.to_string()),
            },
        };
        let client: &dyn RequestClient = self.client.as_ref();
        let outcome = apply_session_config(client, &session_id, &desired, &current).await;
        let applied_provider = outcome
            .applied
            .iter()
            .any(|step| step.config_id == "provider");
        let applied_model = outcome.applied.iter().any(|step| step.config_id == "model");
        {
            let mut app = lock_app(&self.app);
            if let Some(Value::Array(options)) = outcome.config_options.as_ref() {
                app.transcript_mut().set_config_options(options);
            }
            if let Some(warning) = outcome.warning {
                app.transcript_mut().notice(format!("⚠ {warning}"));
                return;
            }
            match change {
                ConfigChange::Model => {
                    let provider = outcome
                        .provider
                        .clone()
                        .or(current.provider)
                        .unwrap_or_default();
                    let model = outcome.model.clone().or(current.model).unwrap_or_default();
                    app.set_provider_model(&provider, &model);
                    app.transcript_mut().notice(format!(
                        "⚙ Model changed to {}",
                        outcome.model.unwrap_or_else(|| value.to_string())
                    ));
                }
                ConfigChange::Effort => {
                    let provider = outcome
                        .provider
                        .clone()
                        .or(current.provider)
                        .unwrap_or_default();
                    let model = outcome.model.clone().or(current.model).unwrap_or_default();
                    app.set_provider_model(&provider, &model);
                    app.transcript_mut().notice(format!(
                        "⚙ Thinking effort changed to {}",
                        outcome.thinking_effort.unwrap_or_else(|| value.to_string())
                    ));
                }
                ConfigChange::Provider => {}
            }
        }
        if matches!(change, ConfigChange::Effort) {
            return;
        }
        if !matches!(change, ConfigChange::Provider) {
            if applied_model {
                self.refresh_usage_context_limit();
            }
            self.persist_selection();
            return;
        }

        // Provider changed: pick the first model of the new provider's list,
        // or open the model picker when goose reported no models (the user can
        // fetch them there).
        let new_provider = outcome
            .provider
            .clone()
            .unwrap_or_else(|| value.to_string());
        let (options, reported_model) = {
            let app = lock_app(&self.app);
            let options = app
                .transcript()
                .config_options()
                .map(|options| options.to_vec())
                .unwrap_or_default();
            // Only what goose reports for the new provider counts here: falling
            // back to `app.model()` would resurrect the previous provider's
            // model, which is exactly what a provider switch must not keep.
            let reported = option_value(&Value::Array(options.clone()), "model")
                .filter(|value| !value.is_empty());
            (options, reported)
        };
        // goose reports no model list at all for the new provider: open the
        // model picker so the user can pick or fetch one.
        if first_model_option_value(&options).is_none() {
            {
                let mut app = lock_app(&self.app);
                app.set_provider_model(
                    &new_provider,
                    reported_model.as_deref().unwrap_or_default(),
                );
                app.transcript_mut()
                    .notice(format!("⚙ Provider changed to {new_provider}"));
            }
            if applied_provider {
                self.refresh_usage_context_limit();
            }
            self.persist_selection();
            // Boxed because provider change -> picker -> fetch -> apply model
            // -> apply_config_change forms an async recursion cycle.
            Box::pin(self.show_model_menu()).await;
            return;
        }

        // Prefer the model this project last used with the new provider, like
        // the wizard's model step does; fall back to goose's first option.
        let goose_models = goose_model_options(&options);
        let custom_models: Vec<CustomProviderModelOption> = if new_provider.starts_with("custom_") {
            get_custom_provider_models(&self.goose_custom_providers_dir(), &new_provider)
        } else {
            Vec::new()
        };
        let available: Vec<String> = merge_model_options(&goose_models, &custom_models)
            .into_iter()
            .map(|item| item.value)
            .collect();
        let history = self
            .read_project_meta()
            .and_then(|meta| meta.model_history.get(&new_provider).cloned())
            .unwrap_or_default();
        let chosen_model = history
            .iter()
            .find(|model| available.iter().any(|value| value == *model))
            .cloned()
            .or_else(|| first_model_option_value(&options))
            .unwrap_or_default();

        let current_after_provider = SessionConfig {
            provider: Some(new_provider.clone()),
            model: reported_model,
            thinking_effort: None,
        };
        let model_outcome = apply_session_config(
            client,
            &session_id,
            &SessionConfig {
                provider: Some(new_provider.clone()),
                model: Some(chosen_model.clone()),
                thinking_effort: None,
            },
            &current_after_provider,
        )
        .await;
        {
            let mut app = lock_app(&self.app);
            if let Some(Value::Array(options)) = model_outcome.config_options.as_ref() {
                app.transcript_mut().set_config_options(options);
            }
            if let Some(warning) = model_outcome.warning {
                app.set_provider_model(
                    &new_provider,
                    model_outcome
                        .model
                        .as_deref()
                        .unwrap_or(current_after_provider.model.as_deref().unwrap_or_default()),
                );
                app.transcript_mut()
                    .notice(format!("⚙ Provider changed to {new_provider}"));
                app.transcript_mut().notice(format!("⚠ {warning}"));
                drop(app);
                if applied_provider {
                    self.refresh_usage_context_limit();
                }
                return;
            }
            let model = model_outcome.model.unwrap_or(chosen_model);
            app.set_provider_model(&new_provider, &model);
            app.transcript_mut().notice(format!(
                "⚙ Provider changed to {new_provider}, model: {model}"
            ));
        }
        if applied_provider || !model_outcome.applied.is_empty() {
            self.refresh_usage_context_limit();
        }
        self.persist_selection();
    }
}

#[derive(Clone, Copy)]
enum ConfigChange {
    Model,
    Provider,
    Effort,
}
