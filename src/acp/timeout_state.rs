//! Effective watchdog values for a chat: which layer won, and what to say
//! about it (port of `timeout-state.ts`).

use crate::acp::timeouts::{
    DEFAULT_IDLE_TIMEOUT_MS, DEFAULT_TOOL_TIMEOUT_MS, DEFAULT_TURN_TIMEOUT_MS, IDLE_TIMEOUT_ENV,
    ResolvedTimeout, TOOL_TIMEOUT_ENV, TURN_TIMEOUT_ENV, TimeoutLayers, TimeoutSource,
    format_duration, resolve_timeout,
};
use crate::project::ProjectTimeouts;
use crate::rossii_config::SessionSet;
use crate::util::Environment;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeoutsState {
    pub idle: ResolvedTimeout,
    pub tool: ResolvedTimeout,
    pub turn: ResolvedTimeout,
}

fn resolve_layer(
    env: &dyn Environment,
    logical: &str,
    canonical: &str,
    project: Option<u64>,
    set: Option<u64>,
    fallback_ms: u64,
) -> ResolvedTimeout {
    let env_name = env.var_name(logical).unwrap_or_else(|| canonical.to_string());
    resolve_timeout(TimeoutLayers {
        env: env.get(logical),
        env_name,
        project,
        set,
        fallback_ms,
    })
}

/// Resolve the three values: environment > project file > set > default.
pub fn build_timeouts(
    set: Option<&SessionSet>,
    saved: &ProjectTimeouts,
    env: &dyn Environment,
) -> TimeoutsState {
    TimeoutsState {
        idle: resolve_layer(
            env,
            "ACP_IDLE_TIMEOUT_MS",
            IDLE_TIMEOUT_ENV,
            saved.idle_ms,
            set.and_then(|set| set.idle_timeout_ms),
            DEFAULT_IDLE_TIMEOUT_MS,
        ),
        tool: resolve_layer(
            env,
            "ACP_TOOL_TIMEOUT_MS",
            TOOL_TIMEOUT_ENV,
            saved.tool_ms,
            set.and_then(|set| set.tool_ms),
            DEFAULT_TOOL_TIMEOUT_MS,
        ),
        turn: resolve_layer(
            env,
            "ACP_PROMPT_TIMEOUT_MS",
            TURN_TIMEOUT_ENV,
            None,
            None,
            DEFAULT_TURN_TIMEOUT_MS,
        ),
    }
}

/// An environment value that wins over what the user (or the set) saved.
fn env_note(label: &str, resolved: &ResolvedTimeout) -> Option<String> {
    if resolved.source != TimeoutSource::Env {
        return None;
    }
    let env = resolved.env.as_deref()?;
    let ignored = match &resolved.overridden {
        Some(overridden) if overridden.ms != resolved.ms => format!(
            " (the {}'s {} is ignored)",
            overridden.source.as_str(),
            format_duration(overridden.ms)
        ),
        _ => String::new(),
    };
    Some(format!(
        "{label} timeout {} comes from {env} and overrides /timeout{ignored}",
        format_duration(resolved.ms)
    ))
}

/// Everything the chat and `rossii doctor` say about the watchdog settings: a
/// typo in one of the variables, and a variable that shadows a saved value.
pub fn timeout_warnings(state: &TimeoutsState) -> Vec<String> {
    let mut warnings = Vec::new();
    for resolved in [&state.idle, &state.tool, &state.turn] {
        if let Some(invalid) = &resolved.invalid {
            warnings.push(invalid.clone());
        }
    }
    if let Some(note) = env_note("idle", &state.idle) {
        warnings.push(note);
    }
    if let Some(note) = env_note("tool", &state.tool) {
        warnings.push(note);
    }
    warnings
}
