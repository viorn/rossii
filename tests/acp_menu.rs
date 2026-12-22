//! Unit tests for model menu entries and `/` completion (ports of
//! `acp-model-options-test.ts` and `acp-command-complete-test.ts`).

use rossii::acp::command_complete::{
    CHAT_COMMANDS, apply_command_completion, build_command_items, command_suggestions,
};
use rossii::acp::model_options::{
    CustomProviderModelOption, GooseModelOption, merge_model_options, order_by_usage,
    order_model_menu,
};
use rossii::acp::slash_commands::parse_available_commands;
use serde_json::json;

// ─── model-options: merge ───────────────────────────────────────────────────

fn goose(value: &str, name: Option<&str>) -> GooseModelOption {
    GooseModelOption {
        value: value.into(),
        name: name.map(str::to_string),
    }
}

fn custom(name: &str, context_limit: Option<u64>, supports_vision: bool) -> CustomProviderModelOption {
    CustomProviderModelOption {
        name: name.into(),
        context_limit,
        supports_vision,
        supports_reasoning: false,
        modalities: Vec::new(),
    }
}

#[test]
fn merge_goose_order_then_json_extras() {
    let merged = merge_model_options(
        &[
            goose("deepseek/deepseek-v4-flash", Some("DeepSeek V4 Flash")),
            goose("qwen/qwen3.6-flash", Some("Qwen 3.6 Flash")),
        ],
        &[custom("new-model", None, false)],
    );
    let values: Vec<&str> = merged.iter().map(|i| i.value.as_str()).collect();
    assert_eq!(
        values,
        vec!["deepseek/deepseek-v4-flash", "qwen/qwen3.6-flash", "new-model"]
    );
}

#[test]
fn merge_labels_and_fallbacks() {
    let merged = merge_model_options(&[goose("id-1", Some("Nice Name"))], &[]);
    assert_eq!(merged[0].label, "Nice Name");
    let merged = merge_model_options(&[goose("id-1", None)], &[]);
    assert_eq!(merged[0].label, "id-1");
}

#[test]
fn merge_dedupes_by_id() {
    let merged = merge_model_options(
        &[goose("qwen/qwen3.6-flash", Some("Qwen"))],
        &[custom("qwen/qwen3.6-flash", Some(128_000), false)],
    );
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].label, "Qwen");

    let merged = merge_model_options(
        &[goose("id-1", Some("Pretty"))],
        &[custom("id-1", None, false), custom("id-2", None, false)],
    );
    let values: Vec<&str> = merged.iter().map(|i| i.value.as_str()).collect();
    assert_eq!(values, vec!["id-1", "id-2"]);

    let merged = merge_model_options(&[], &[custom("m", None, false), custom("m", None, false)]);
    assert_eq!(merged.len(), 1);
}

#[test]
fn merge_descriptions_from_context_and_vision() {
    let merged = merge_model_options(&[], &[custom("m", Some(131_072), false)]);
    assert_eq!(merged[0].description.as_deref(), Some("context: 131 072"));

    let merged = merge_model_options(&[], &[custom("m", Some(131_072), true)]);
    assert_eq!(
        merged[0].description.as_deref(),
        Some("context: 131 072 · vision")
    );

    let merged = merge_model_options(&[], &[custom("m", None, false)]);
    assert_eq!(merged[0].description, None);

    let merged = merge_model_options(&[goose("id-1", Some("N"))], &[]);
    assert_eq!(merged[0].description, None);
}

#[test]
fn merge_empty_inputs() {
    let merged = merge_model_options(&[], &[custom("a", None, false), custom("b", None, false)]);
    let values: Vec<&str> = merged.iter().map(|i| i.value.as_str()).collect();
    assert_eq!(values, vec!["a", "b"]);

    assert!(merge_model_options(&[], &[]).is_empty());

    let merged = merge_model_options(&[goose("id-1", Some("N"))], &[]);
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].label, "N");
}

// ─── model-options: ordering ────────────────────────────────────────────────

#[test]
fn order_by_usage_moves_history_first_and_keeps_tail() {
    let items: Vec<(String,)> = vec![("a".into(),), ("b".into(),), ("c".into(),), ("d".into(),)];
    let ordered = order_by_usage(&items, &["c".into(), "a".into()], |i| &i.0);
    let values: Vec<&str> = ordered.iter().map(|i| i.0.as_str()).collect();
    assert_eq!(values, vec!["c", "a", "b", "d"]);

    let items: Vec<(String,)> = vec![("z".into(),), ("y".into(),), ("x".into(),)];
    let ordered = order_by_usage(&items, &["y".into()], |i| &i.0);
    let values: Vec<&str> = ordered.iter().map(|i| i.0.as_str()).collect();
    assert_eq!(values, vec!["y", "z", "x"]);

    let items: Vec<(String,)> = vec![("a".into(),), ("b".into(),)];
    let ordered = order_by_usage(&items, &[], |i| &i.0);
    let values: Vec<&str> = ordered.iter().map(|i| i.0.as_str()).collect();
    assert_eq!(values, vec!["a", "b"]);

    let ordered = order_by_usage(&items, &["gone".into(), "b".into()], |i| &i.0);
    let values: Vec<&str> = ordered.iter().map(|i| i.0.as_str()).collect();
    assert_eq!(values, vec!["b", "a"]);

    // Input is not mutated.
    let values: Vec<&str> = items.iter().map(|i| i.0.as_str()).collect();
    assert_eq!(values, vec!["a", "b"]);
}

#[test]
fn order_model_menu_history_first_then_items() {
    let merged = merge_model_options(
        &[
            goose("deepseek/deepseek-v4-flash", Some("DeepSeek V4 Flash")),
            goose("qwen/qwen3.6-flash", Some("Qwen 3.6 Flash")),
        ],
        &[custom("json-only", None, false)],
    );
    let ordered = order_model_menu(&merged, &["qwen/qwen3.6-flash".into()]);
    let values: Vec<&str> = ordered.iter().map(|i| i.value.as_str()).collect();
    assert_eq!(
        values,
        vec!["qwen/qwen3.6-flash", "deepseek/deepseek-v4-flash", "json-only"]
    );
    assert_eq!(ordered[0].label, "Qwen 3.6 Flash");

    let merged = merge_model_options(
        &[goose("a", None), goose("b", None), goose("c", None)],
        &[],
    );
    let ordered = order_model_menu(&merged, &["c".into(), "a".into()]);
    let values: Vec<&str> = ordered.iter().map(|i| i.value.as_str()).collect();
    assert_eq!(values, vec!["c", "a", "b"]);
}

#[test]
fn order_model_menu_history_only_and_duplicates() {
    let ordered = order_model_menu(
        &merge_model_options(&[goose("a", None)], &[]),
        &["old-model".into()],
    );
    let values: Vec<&str> = ordered.iter().map(|i| i.value.as_str()).collect();
    assert_eq!(values, vec!["old-model", "a"]);
    assert_eq!(ordered[0].description.as_deref(), Some("history"));

    let ordered = order_model_menu(
        &merge_model_options(&[goose("a", Some("A"))], &[]),
        &["a".into()],
    );
    assert_eq!(ordered.len(), 1);
    assert_eq!(ordered[0].label, "A");
    assert_eq!(ordered[0].description, None);

    let ordered = order_model_menu(&merge_model_options(&[goose("a", None)], &[]), &["a".into(), "a".into()]);
    assert_eq!(ordered.len(), 1);

    let merged = merge_model_options(&[goose("a", Some("A"))], &[custom("b", None, false)]);
    assert_eq!(order_model_menu(&merged, &[]), merged);
}

// ─── command-complete ───────────────────────────────────────────────────────

fn announced() -> Vec<rossii::acp::slash_commands::GooseCommand> {
    parse_available_commands(&json!([
        {"name": "prompts", "description": "List available prompt templates"},
        {"name": "prompt", "description": "Load a prompt template"},
        {"name": "compact", "description": "Compact the conversation history"},
        {"name": "clear", "description": "Clear the conversation history"},
        {"name": "skills", "description": "List available skills"},
        {"name": "doctor", "description": "Run diagnostics"},
        {"name": "goal", "description": "Set a goal for the agent"},
        {"name": "grind", "description": "Work on a goal"},
        {"name": "status", "description": "Show session status"},
        {"name": "pi-agent-rust", "description": "Run the skill"},
        {"name": "model", "description": "goose's own model switch"}
    ]))
}

fn items() -> Vec<rossii::acp::command_complete::AutocompleteItem> {
    build_command_items(&announced())
}

fn names_for(text: &str) -> Vec<String> {
    command_suggestions(text, &items())
        .map(|s| s.items.into_iter().map(|i| i.value).collect())
        .unwrap_or_default()
}

#[test]
fn command_items_chat_first_then_goose_deduped() {
    let items = items();
    assert_eq!(items[0].value, "config");
    let chat_values: Vec<&str> = CHAT_COMMANDS.iter().map(|c| c.value).collect();
    let head: Vec<&str> = items.iter().take(CHAT_COMMANDS.len()).map(|i| i.value.as_str()).collect();
    assert_eq!(head, chat_values);
    let tail: Vec<&str> = items.iter().skip(CHAT_COMMANDS.len()).map(|i| i.value.as_str()).collect();
    assert_eq!(
        tail,
        vec![
            "prompts",
            "prompt",
            "compact",
            "clear",
            "skills",
            "doctor",
            "goal",
            "grind",
            "status",
            "pi-agent-rust"
        ]
    );
    assert_eq!(items.iter().filter(|i| i.value == "model").count(), 1);
    let model_chat = CHAT_COMMANDS.iter().find(|c| c.value == "model").unwrap();
    assert_eq!(
        items.iter().find(|i| i.value == "model").unwrap().description.as_deref(),
        Some(model_chat.description)
    );
    assert_eq!(
        items.iter().find(|i| i.value == "compact").unwrap().description.as_deref(),
        Some("Compact the conversation history")
    );

    let plain = build_command_items(&[]);
    assert_eq!(plain.len(), CHAT_COMMANDS.len());

    let repeated = build_command_items(&parse_available_commands(&json!([
        {"name": "/Compact"},
        {"name": "compact"},
        {"name": 7}
    ])));
    assert_eq!(repeated.iter().filter(|i| i.value == "compact").count(), 1);
}

#[test]
fn slash_offers_everything_and_narrows() {
    let all = names_for("/");
    assert_eq!(all[0], "config");
    assert!(all.contains(&"compact".to_string()));
    assert_eq!(command_suggestions("/", &items()).unwrap().prefix, "/");

    assert_eq!(names_for("/co"), vec!["config", "compact"]);
    assert_eq!(names_for("/cl"), vec!["clear"]);
    assert_eq!(names_for("/do"), vec!["doctor"]);
    assert_eq!(
        names_for("/c"),
        vec!["config", "compact", "clear", "fetch", "doctor"]
    );
    assert_eq!(names_for("/CO"), vec!["config", "compact"]);
    assert_eq!(command_suggestions("/Co", &items()).unwrap().prefix, "/Co");
    assert_eq!(command_suggestions("  /do", &items()).unwrap().prefix, "/do");
    assert_eq!(names_for("/pi"), vec!["pi-agent-rust"]);
}

#[test]
fn slash_menu_closed_on_args_prose_or_unknown() {
    let items = items();
    assert!(command_suggestions("/model ", &items).is_none());
    assert!(command_suggestions("/set my-set", &items).is_none());
    assert!(command_suggestions("/compact  ", &items).is_none());
    assert!(command_suggestions("hello", &items).is_none());
    assert!(command_suggestions("hello /co", &items).is_none());
    assert!(command_suggestions("", &items).is_none());
    assert!(command_suggestions("/nope", &items).is_none());
    assert_eq!(
        command_suggestions("  /do", &items)
            .unwrap()
            .items
            .iter()
            .map(|i| i.value.as_str())
            .collect::<Vec<_>>(),
        vec!["doctor"]
    );
}

fn complete(line: &str, cursor_col: usize, value: &str) -> (String, usize) {
    let items = items();
    let suggestions = command_suggestions(&line[..cursor_col], &items).expect("suggestions");
    let item = suggestions
        .items
        .iter()
        .find(|entry| entry.value == value)
        .expect("item in suggestions");
    let result = apply_command_completion(&[line.to_string()], 0, cursor_col, item, &suggestions.prefix);
    (result.lines[0].clone(), result.cursor_col)
}

#[test]
fn completion_keeps_slash_and_adds_space() {
    assert_eq!(complete("/co", 3, "compact"), ("/compact ".to_string(), 9));
    assert_eq!(complete("/", 1, "config"), ("/config ".to_string(), 8));
    assert_eq!(complete("  /mo", 5, "model"), ("  /model ".to_string(), 9));
    assert_eq!(complete("/comp", 5, "compact"), ("/compact ".to_string(), 9));
    assert_eq!(complete("/compact", 8, "compact"), ("/compact ".to_string(), 9));
}
