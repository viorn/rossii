//! Steering — handing the model extra context while its turn is still running.
//!
//! The wire dance:
//!
//!   session_info_update `_meta.goose.activeRunId`   → id of the running turn
//!   → `_goose/unstable/session/steer {sessionId, prompt, expectedRunId}`
//!   → `{runId, messageId}`                          → accepted, *not* delivered
//!   session_info_update `_meta.goose.queuedSteer`   → ack for that messageId
//!   user_message_chunk  `_meta.goose.steer: true`   → picked up at a turn
//!                                                     boundary, same messageId
//!
//! Everything in this module is pure — the chat owns the state, this file
//! owns the rules.

use serde_json::Value;

/// `_meta.goose.activeRunId`: a string while a turn runs, `null` once it ends,
/// absent when the update carries no such key at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunIdMeta {
    Absent,
    Cleared,
    Id(String),
}

pub fn active_run_id_from_meta(meta: &Value) -> RunIdMeta {
    let Some(goose) = meta.get("goose").and_then(Value::as_object) else {
        return RunIdMeta::Absent;
    };
    match goose.get("activeRunId") {
        None => RunIdMeta::Absent,
        Some(Value::Null) => RunIdMeta::Cleared,
        Some(Value::String(id)) => RunIdMeta::Id(id.clone()),
        _ => RunIdMeta::Absent,
    }
}

/// `_meta.goose.queuedSteer.messageId` — goose accepted the steer into the
/// running turn's queue.
pub fn queued_steer_id_from_meta(meta: &Value) -> Option<String> {
    let queued = meta.get("goose")?.get("queuedSteer")?;
    if !queued.is_object() {
        return None;
    }
    queued
        .get("messageId")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The messageId of a `user_message_chunk` that goose echoed back as a *steer*
/// — i.e. the running turn picked the message up at a turn boundary.
pub fn steer_chunk_id(update: &Value) -> Option<String> {
    let goose = update.get("_meta")?.get("goose")?;
    if !goose.is_object() {
        return None;
    }
    if goose.get("steer").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    goose
        .get("messageId")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Why a steer was refused, from the JSON-RPC error message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteerErrorKind {
    Unsupported,
    NoActiveRun,
    Other,
}

pub fn classify_steer_error(message: &str) -> SteerErrorKind {
    let lower = message.to_lowercase();
    if lower.contains("method not found") || lower.contains("code -32601") {
        return SteerErrorKind::Unsupported;
    }
    if lower.contains("no active run")
        || lower.contains("expectedrunid")
        || lower.contains("actualrunid")
        || lower.contains("already has active run")
    {
        return SteerErrorKind::NoActiveRun;
    }
    SteerErrorKind::Other
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueReason {
    NoActiveRun,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerPlan {
    /// Steer into the running turn, pinned to the run id we saw.
    Steer { expected_run_id: String },
    /// Cannot steer: send it as the next normal prompt instead.
    Queue { reason: QueueReason },
    /// A slash command — it belongs to the chat, not to the model.
    Command,
    /// No turn is running: an ordinary prompt.
    Idle,
}

pub struct SteerInput {
    /// A turn is running (`session/prompt` has not resolved yet).
    pub busy: bool,
    /// `activeRunId` of that turn, when goose has announced it yet.
    pub run_id: Option<String>,
    /// False once goose answered `-32601` to a steer (an older build).
    pub steer_supported: bool,
    pub text: String,
}

/// What Enter (or `/edit`) should do with `text` right now.
pub fn plan_steer(input: SteerInput) -> SteerPlan {
    if input.text.starts_with('/') {
        return SteerPlan::Command;
    }
    if !input.busy {
        return SteerPlan::Idle;
    }
    // A turn that has started but whose run id has not arrived yet is the same
    // race as a goose without steering: queue it, never drop it.
    if !input.steer_supported {
        return SteerPlan::Queue {
            reason: QueueReason::Unsupported,
        };
    }
    match input.run_id {
        Some(run_id) => SteerPlan::Steer {
            expected_run_id: run_id,
        },
        None => SteerPlan::Queue {
            reason: QueueReason::NoActiveRun,
        },
    }
}
