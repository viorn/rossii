//! The composer's `/…` completion menu: what the chat answers itself plus
//! goose's announced commands.

use std::collections::HashSet;

use super::slash_commands::{GooseCommand, normalize_command_name};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutocompleteItem {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
}

pub struct ChatCommand {
    pub value: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

/// What `handleCommand` handles, in the order `/help` lists it.
pub const CHAT_COMMANDS: &[ChatCommand] = &[
    ChatCommand { value: "config", label: "config", description: "Change provider, model, effort, set or session" },
    ChatCommand { value: "settings", label: "settings", description: "Local rossii settings (tool titles, block mode, steering, scroll)" },
    ChatCommand { value: "model", label: "model", description: "Switch the model (`fetch` asks the provider's API)" },
    ChatCommand { value: "provider", label: "provider", description: "Switch the provider" },
    ChatCommand { value: "effort", label: "effort", description: "Thinking effort (how hard the model reasons)" },
    ChatCommand { value: "set", label: "set", description: "Switch the set (system prompt + extensions)" },
    ChatCommand { value: "session", label: "session", description: "Switch session, or `new` / `rename` / `fork`" },
    ChatCommand { value: "rename", label: "rename", description: "Rename the current session" },
    ChatCommand { value: "fork", label: "fork", description: "Copy the session and continue in the copy" },
    ChatCommand { value: "think", label: "think", description: "Expand or collapse the thinking blocks (`all`)" },
    ChatCommand { value: "tool", label: "tool", description: "Expand or collapse tool calls (`all`; `group` for the Tools · N nodes)" },
    ChatCommand { value: "work", label: "work", description: "Expand or collapse a segment's Working node (`all`)" },
    ChatCommand { value: "timeout", label: "timeout", description: "Idle/tool watchdog: `/timeout 30m`, `/timeout tool 1h`, `reset`" },
    ChatCommand { value: "edit", label: "edit", description: "Edit the draft in $EDITOR (Ctrl+E)" },
    ChatCommand { value: "fetch", label: "fetch", description: "Fetch the model list from the provider's API" },
    ChatCommand { value: "help", label: "help", description: "List the commands — the chat's and goose's" },
];

/// The chat's commands followed by goose's, de-duplicated by name.
pub fn build_command_items(goose_commands: &[GooseCommand]) -> Vec<AutocompleteItem> {
    let mut items: Vec<AutocompleteItem> = CHAT_COMMANDS
        .iter()
        .map(|command| AutocompleteItem {
            value: command.value.into(),
            label: command.label.into(),
            description: Some(command.description.into()),
        })
        .collect();
    let mut taken: HashSet<String> = items.iter().map(|item| item.value.clone()).collect();
    for command in goose_commands {
        let name = normalize_command_name(&command.name);
        if name.is_empty() || !taken.insert(name.clone()) {
            continue;
        }
        items.push(AutocompleteItem {
            value: name.clone(),
            label: name,
            description: command.description.clone(),
        });
    }
    items
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutocompleteSuggestions {
    pub items: Vec<AutocompleteItem>,
    /// The typed token, slash included.
    pub prefix: String,
}

/// Suggestions for the text before the cursor, or `None` for "no menu".
pub fn command_suggestions(
    text_before_cursor: &str,
    items: &[AutocompleteItem],
) -> Option<AutocompleteSuggestions> {
    let token = text_before_cursor.trim_start();
    if !token.starts_with('/') || token.chars().any(char::is_whitespace) {
        return None;
    }
    let query = token[1..].to_lowercase();
    let mut by_prefix = Vec::new();
    let mut by_substring = Vec::new();
    for item in items {
        let name = item.value.to_lowercase();
        if name.starts_with(&query) {
            by_prefix.push(item.clone());
        } else if !query.is_empty() && name.contains(&query) {
            by_substring.push(item.clone());
        }
    }
    by_prefix.extend(by_substring);
    if by_prefix.is_empty() {
        None
    } else {
        Some(AutocompleteSuggestions {
            items: by_prefix,
            prefix: token.to_string(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionResult {
    pub lines: Vec<String>,
    pub cursor_line: usize,
    pub cursor_col: usize,
}

/// Replace the typed token with the picked command and a trailing space.
pub fn apply_command_completion(
    lines: &[String],
    cursor_line: usize,
    cursor_col: usize,
    item: &AutocompleteItem,
    prefix: &str,
) -> CompletionResult {
    let line = lines.get(cursor_line).map(String::as_str).unwrap_or("");
    let chars: Vec<char> = line.chars().collect();
    let prefix_len = prefix.chars().count();
    let head_len = cursor_col.saturating_sub(prefix_len).min(chars.len());
    let head: String = chars[..head_len].iter().collect();
    let cursor = cursor_col.min(chars.len());
    let tail_chars = &chars[cursor..];
    let mut skip = 0;
    while skip < tail_chars.len() && !tail_chars[skip].is_whitespace() {
        skip += 1;
    }
    let tail: String = tail_chars[skip..].iter().collect();

    let mut new_lines = lines.to_vec();
    if let Some(slot) = new_lines.get_mut(cursor_line) {
        *slot = format!("{head}/{} {tail}", item.value);
    }
    CompletionResult {
        lines: new_lines,
        cursor_line,
        cursor_col: head.chars().count() + item.value.chars().count() + 2,
    }
}
