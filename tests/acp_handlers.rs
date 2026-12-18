//! Tests for agent→client request helpers: file read/write and permission
//! prompt/response shapes (port of `chat-handlers.ts`).

use rossii::acp::handlers::{
    permission_prompt_from_params, permission_response, read_text_file, write_text_file,
};
use serde_json::json;

#[test]
fn read_text_file_returns_whole_file_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.txt");
    std::fs::write(&path, "a\nb\nc").unwrap();
    let result = read_text_file(&json!({"path": path})).unwrap();
    assert_eq!(result["content"], "a\nb\nc");
}

#[test]
fn read_text_file_honours_one_based_line_and_limit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("l.txt");
    std::fs::write(&path, "1\n2\n3\n4\n5").unwrap();
    let result = read_text_file(&json!({"path": path, "line": 2, "limit": 2})).unwrap();
    assert_eq!(result["content"], "2\n3");
    let tail = read_text_file(&json!({"path": path, "line": 4})).unwrap();
    assert_eq!(tail["content"], "4\n5");
}

#[test]
fn read_text_file_defaults_to_2000_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big.txt");
    let body: String = (0..2050).map(|i| format!("{i}\n")).collect();
    std::fs::write(&path, body).unwrap();
    let result = read_text_file(&json!({"path": path})).unwrap();
    let content = result["content"].as_str().unwrap();
    assert_eq!(content.split('\n').count(), 2000);
    assert!(content.ends_with("1999"));
}

#[test]
fn read_text_file_missing_path_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nope.txt");
    let err = read_text_file(&json!({"path": path})).unwrap_err();
    assert!(!err.is_empty());
}

#[test]
fn write_text_file_creates_parent_directories() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deep/er/file.txt");
    let result = write_text_file(&json!({"path": path, "content": "hello"})).unwrap();
    assert_eq!(result, json!({}));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello");
}

#[test]
fn permission_prompt_parses_title_and_options() {
    let params = json!({
        "sessionId": "s1",
        "toolCall": {"title": "Run ls", "toolCallId": "t1"},
        "options": [
            {"optionId": "allow", "name": "Allow", "description": "Run once"},
            {"optionId": "deny", "name": "Deny"}
        ]
    });
    let prompt = permission_prompt_from_params(&params);
    assert_eq!(prompt.title, "Run ls");
    assert_eq!(prompt.options.len(), 2);
    assert_eq!(prompt.options[0].option_id, "allow");
    assert_eq!(prompt.options[0].name, "Allow");
    assert_eq!(prompt.options[0].description.as_deref(), Some("Run once"));
    assert_eq!(prompt.options[1].description, None);
}

#[test]
fn permission_prompt_falls_back_when_title_or_options_missing() {
    let prompt = permission_prompt_from_params(&json!({"toolCall": {}}));
    assert_eq!(prompt.title, "Permission required");
    assert!(prompt.options.is_empty());
}

#[test]
fn permission_response_shapes_selected_and_cancelled() {
    assert_eq!(
        permission_response(Some("allow")),
        json!({"outcome": {"outcome": "selected", "optionId": "allow"}})
    );
    assert_eq!(
        permission_response(None),
        json!({"outcome": {"outcome": "cancelled"}})
    );
}
