//! Goose custom ACP requests (`_goose/unstable/...`).
//!
//! These are version-sensitive — probe before relying on new ones.

use std::time::Duration;

use serde_json::{Map, Value, json};

use super::client::{AcpError, RequestClient};

const TIMEOUT: Duration = Duration::from_secs(30);

/// Goose custom method names (verified against goose 1.50/1.57/2.0-rc).
pub struct GooseMethods;

impl GooseMethods {
    pub const SET_SYSTEM_PROMPT: &'static str = "_goose/unstable/session/system-prompt/set";
    pub const ADD_SESSION_EXTENSION: &'static str = "_goose/unstable/session/extensions/add";
    pub const REMOVE_SESSION_EXTENSION: &'static str = "_goose/unstable/session/extensions/remove";
    pub const LIST_SESSION_EXTENSIONS: &'static str = "_goose/unstable/session/extensions/list";
    pub const LIST_CONFIG_EXTENSIONS: &'static str = "_goose/unstable/config/extensions/list";
    pub const RENAME_SESSION: &'static str = "_goose/unstable/session/rename";
    pub const ARCHIVE_SESSION: &'static str = "_goose/unstable/session/archive";
    pub const TRUNCATE_CONVERSATION: &'static str =
        "_goose/unstable/session/conversation/truncate";
    pub const SESSION_INFO: &'static str = "_goose/unstable/session/info";
    pub const EXPORT_SESSION: &'static str = "_goose/unstable/session/export";
    pub const UPDATE_WORKING_DIR: &'static str = "_goose/unstable/session/working-dir/update";
    pub const STEER: &'static str = "_goose/unstable/session/steer";
    pub const CONTEXT_REPORT: &'static str = "_goose/unstable/context/report";
    pub const LIST_PROVIDERS: &'static str = "_goose/unstable/providers/list";
    pub const LIST_PROVIDER_MODELS: &'static str =
        "_goose/unstable/providers/supported-models/list";
    pub const READ_DEFAULTS: &'static str = "_goose/unstable/defaults/read";
}

#[derive(Debug, Clone, Default)]
pub struct SystemPromptOptions {
    /// `"set"` or `"append"` (default).
    pub mode: Option<String>,
    pub key: Option<String>,
    pub text: String,
}

/// Set (mode="set") or append (mode="append") a system prompt for the session.
/// Empty `text` clears the entry for the given key/mode.
pub async fn set_session_system_prompt(
    client: &dyn RequestClient,
    session_id: &str,
    opts: SystemPromptOptions,
) -> Result<(), AcpError> {
    let mut params = Map::new();
    params.insert("sessionId".into(), json!(session_id));
    params.insert(
        "mode".into(),
        json!(opts.mode.unwrap_or_else(|| "append".into())),
    );
    if let Some(key) = opts.key {
        params.insert("key".into(), json!(key));
    }
    params.insert("text".into(), json!(opts.text));
    client
        .request(
            GooseMethods::SET_SYSTEM_PROMPT,
            Value::Object(params),
            Some(TIMEOUT),
        )
        .await?;
    Ok(())
}

pub async fn add_session_extension(
    client: &dyn RequestClient,
    session_id: &str,
    extension: &Value,
) -> Result<(), AcpError> {
    client
        .request(
            GooseMethods::ADD_SESSION_EXTENSION,
            json!({"sessionId": session_id, "extension": extension}),
            Some(TIMEOUT),
        )
        .await?;
    Ok(())
}

/// Goose versions disagree on the field name: 1.50 wants `extensionKey`,
/// 2.0-rc accepts `name`. Retry once on a parameter-shape error only.
pub async fn remove_session_extension(
    client: &dyn RequestClient,
    session_id: &str,
    extension_key: &str,
) -> Result<(), AcpError> {
    match client
        .request(
            GooseMethods::REMOVE_SESSION_EXTENSION,
            json!({"sessionId": session_id, "extensionKey": extension_key}),
            Some(TIMEOUT),
        )
        .await
    {
        Ok(_) => Ok(()),
        Err(error) => {
            let message = error.to_string();
            let lower = message.to_lowercase();
            if lower.contains("missing field") || lower.contains("invalid params") {
                client
                    .request(
                        GooseMethods::REMOVE_SESSION_EXTENSION,
                        json!({"sessionId": session_id, "name": extension_key}),
                        Some(TIMEOUT),
                    )
                    .await?;
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}

pub async fn list_session_extensions(
    client: &dyn RequestClient,
    session_id: &str,
) -> Result<Vec<Value>, AcpError> {
    let result = client
        .request(
            GooseMethods::LIST_SESSION_EXTENSIONS,
            json!({"sessionId": session_id}),
            Some(TIMEOUT),
        )
        .await?;
    Ok(result
        .get("extensions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

/// Add a user message to the turn that is already running (goose "steering").
/// The answer is only an *ack* (`{runId, messageId}`).
pub async fn steer_session(
    client: &dyn RequestClient,
    session_id: &str,
    text: &str,
    expected_run_id: &str,
) -> Result<Value, AcpError> {
    client
        .request(
            GooseMethods::STEER,
            json!({
                "sessionId": session_id,
                "prompt": [{"type": "text", "text": text}],
                "expectedRunId": expected_run_id,
            }),
            Some(TIMEOUT),
        )
        .await
}

pub async fn rename_session(
    client: &dyn RequestClient,
    session_id: &str,
    title: &str,
) -> Result<(), AcpError> {
    client
        .request(
            GooseMethods::RENAME_SESSION,
            json!({"sessionId": session_id, "title": title}),
            Some(TIMEOUT),
        )
        .await?;
    Ok(())
}

pub async fn truncate_session_conversation(
    client: &dyn RequestClient,
    session_id: &str,
    truncate_from: u64,
) -> Result<(), AcpError> {
    client
        .request(
            GooseMethods::TRUNCATE_CONVERSATION,
            json!({"sessionId": session_id, "truncateFrom": truncate_from}),
            Some(TIMEOUT),
        )
        .await?;
    Ok(())
}
