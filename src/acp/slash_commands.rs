//! Slash commands: what the client knows itself about goose's `/…` commands.
//!
//! Everything that starts with `/` and is not a rossii UI command is goose's
//! and goes to the agent as an ordinary prompt. This module only normalizes
//! names, knows which commands rewrite goose's stored conversation, and parses
//! goose's announced command list for `/help`.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GooseCommand {
    pub name: String,
    pub description: Option<String>,
}

/// goose compares command names by trimming a leading `/` and lowercasing.
pub fn normalize_command_name(name: &str) -> String {
    name.trim().trim_start_matches('/').to_lowercase()
}

/// Commands that rewrite the conversation goose has stored.
pub const HISTORY_REWRITE_COMMANDS: &[&str] = &["compact", "summarize", "clear"];

/// Does this `/…` rewrite goose's stored conversation? (`text` may carry args.)
pub fn command_rewrites_history(text: &str) -> bool {
    let first = text.trim().split_whitespace().next().unwrap_or("");
    let name = normalize_command_name(first);
    HISTORY_REWRITE_COMMANDS.contains(&name.as_str())
}

/// Read goose's list out of an `available_commands_update` payload.
pub fn parse_available_commands(value: &Value) -> Vec<GooseCommand> {
    let Some(entries) = value.as_array() else {
        return Vec::new();
    };
    let mut commands = Vec::new();
    for entry in entries {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let Some(name) = object.get("name").and_then(Value::as_str) else {
            continue;
        };
        if name.trim().is_empty() {
            continue;
        }
        let description = object
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string);
        commands.push(GooseCommand {
            name: normalize_command_name(name),
            description,
        });
    }
    commands
}

/// One line listing goose's commands, for `/help`.
pub fn format_goose_command_names(announced: &[GooseCommand]) -> String {
    announced
        .iter()
        .map(|entry| entry.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}
