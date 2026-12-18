//! Agent → client request helpers: file access (fs.readTextFile /
//! fs.writeTextFile) and permission prompt/response shapes (port of
//! `chat-handlers.ts`).

use std::path::Path;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::chat_context::DEFAULT_READ_LIMIT;
use super::client::{AcpError, PromptHandlers};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionPrompt {
    pub title: String,
    pub options: Vec<PermissionOption>,
    pub selected: usize,
}

/// Build the overlay prompt from `session/request_permission` params.
pub fn permission_prompt_from_params(params: &Value) -> PermissionPrompt {
    let title = params
        .get("toolCall")
        .and_then(|tool_call| tool_call.get("title"))
        .and_then(Value::as_str)
        .filter(|title| !title.is_empty())
        .unwrap_or("Permission required")
        .to_string();
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .map(|options| {
            options
                .iter()
                .filter_map(|option| {
                    let option_id = option.get("optionId").and_then(Value::as_str)?;
                    let name = option
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(option_id);
                    let description = option
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    Some(PermissionOption {
                        option_id: option_id.to_string(),
                        name: name.to_string(),
                        description,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    PermissionPrompt {
        title,
        options,
        selected: 0,
    }
}

/// ACP `RequestPermissionResponse`. `None` means the user cancelled.
pub fn permission_response(option_id: Option<&str>) -> Value {
    match option_id {
        Some(option_id) => json!({
            "outcome": {"outcome": "selected", "optionId": option_id}
        }),
        None => json!({"outcome": {"outcome": "cancelled"}}),
    }
}

/// `fs.readTextFile`: 1-based `line`, `limit` defaults to 2000 lines.
pub fn read_text_file(params: &Value) -> Result<Value, String> {
    let path = params
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| "readTextFile: missing path".to_string())?;
    let content = std::fs::read_to_string(path)
        .map_err(|err| format!("readTextFile {path}: {err}"))?;
    let line = params.get("line").and_then(Value::as_u64).unwrap_or(0);
    let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(0);
    let start = if line > 0 { (line - 1) as usize } else { 0 };
    let count = if limit > 0 {
        limit as usize
    } else {
        DEFAULT_READ_LIMIT
    };
    let content = content
        .split('\n')
        .skip(start)
        .take(count)
        .collect::<Vec<_>>()
        .join("\n");
    Ok(json!({"content": content}))
}

/// `fs.writeTextFile`: creates parent directories, returns `{}`.
pub fn write_text_file(params: &Value) -> Result<Value, String> {
    let path = params
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| "writeTextFile: missing path".to_string())?;
    let content = params
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| "writeTextFile: missing content".to_string())?;
    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("writeTextFile {path}: {err}"))?;
        }
    }
    std::fs::write(path, content).map_err(|err| format!("writeTextFile {path}: {err}"))?;
    Ok(json!({}))
}

/// Where permission requests wait for the user's answer.
pub trait PermissionBroker: Send + Sync {
    fn request(&self, params: Value) -> oneshot::Receiver<Value>;
}

/// `PromptHandlers` implementation wired into the ACP client.
pub struct ChatPromptHandlers {
    pub permissions: std::sync::Arc<dyn PermissionBroker>,
}

#[async_trait]
impl PromptHandlers for ChatPromptHandlers {
    async fn request_permission(&self, params: Value) -> Result<Value, AcpError> {
        self.permissions
            .request(params)
            .await
            .map_err(|_| AcpError::Handler("permission request cancelled".into()))
    }

    async fn read_text_file(&self, params: Value) -> Result<Value, AcpError> {
        read_text_file(&params).map_err(AcpError::Handler)
    }

    async fn write_text_file(&self, params: Value) -> Result<Value, AcpError> {
        write_text_file(&params).map_err(AcpError::Handler)
    }
}
