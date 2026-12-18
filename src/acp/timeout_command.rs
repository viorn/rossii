//! `/timeout` chat command: print, set or reset the watchdog values saved in
//! the project meta file (port of `runTimeoutCommand`, `printTimeouts`,
//! `changeTimeout` from `chat-config.ts`).

use std::path::Path;

use crate::project::{TimeoutsPatch, read_project_timeouts, write_project_timeouts};
use crate::rossii_config::SessionSet;
use crate::util::Environment;

use super::timeout_state::{TimeoutsState, build_timeouts};
use super::timeouts::{
    TimeoutAction, TimeoutKind, TimeoutSource, describe_timeout, format_duration,
    parse_timeout_command,
};

fn show_lines(state: &TimeoutsState) -> Vec<String> {
    vec![
        format!("idle     {}", describe_timeout(&state.idle)),
        format!("tool     {}", describe_timeout(&state.tool)),
        format!("hard cap {}", describe_timeout(&state.turn)),
        "/timeout 30m · /timeout tool 1h · /timeout reset [idle|tool] — `off` disables".to_string(),
    ]
}

fn change_timeout(
    kind: &str,
    ms: Option<u64>,
    meta_path: &Path,
    env: &dyn Environment,
    set: Option<&SessionSet>,
) -> String {
    let patch = if kind == "idle" {
        TimeoutsPatch {
            idle_ms: Some(ms),
            tool_ms: None,
        }
    } else {
        TimeoutsPatch {
            idle_ms: None,
            tool_ms: Some(ms),
        }
    };
    write_project_timeouts(meta_path, &patch);

    let state = build_timeouts(set, &read_project_timeouts(meta_path), env);
    let resolved = if kind == "idle" {
        &state.idle
    } else {
        &state.tool
    };
    let cleared = match ms {
        None => "project value cleared".to_string(),
        Some(ms) => format!("saved {} for this project", format_duration(ms)),
    };

    if resolved.source == TimeoutSource::Env {
        format!(
            "⚠ {kind} timeout stays {} — {} overrides /timeout ({cleared}; it applies once the variable is unset)",
            format_duration(resolved.ms),
            resolved.env.as_deref().unwrap_or("")
        )
    } else {
        let origin = match resolved.source {
            TimeoutSource::Set => "from the set",
            TimeoutSource::Project => "saved for this project",
            TimeoutSource::Default => "default",
            TimeoutSource::Env => "env",
        };
        let suffix = if ms.is_none() {
            format!(" — {cleared}")
        } else {
            String::new()
        };
        format!(
            "⚙ {kind} timeout → {} ({origin}){suffix}",
            format_duration(resolved.ms)
        )
    }
}

/// Run `/timeout <args>` against a project meta file; returns notice lines.
pub fn run_timeout_command(
    args: &[String],
    meta_path: &Path,
    env: &dyn Environment,
    set: Option<&SessionSet>,
) -> Vec<String> {
    let parsed = match parse_timeout_command(args) {
        Ok(parsed) => parsed,
        Err(error) => return vec![format!("⚠ {error}")],
    };
    match parsed.action {
        TimeoutAction::Show => {
            let state = build_timeouts(set, &read_project_timeouts(meta_path), env);
            show_lines(&state)
        }
        TimeoutAction::Reset => {
            let mut out = Vec::new();
            if parsed.kind != TimeoutKind::Tool {
                out.push(change_timeout("idle", None, meta_path, env, set));
            }
            if parsed.kind != TimeoutKind::Idle {
                out.push(change_timeout("tool", None, meta_path, env, set));
            }
            out
        }
        TimeoutAction::Set => {
            let kind = if parsed.kind == TimeoutKind::Tool {
                "tool"
            } else {
                "idle"
            };
            vec![change_timeout(kind, parsed.ms, meta_path, env, set)]
        }
    }
}
