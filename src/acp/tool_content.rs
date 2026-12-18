//! ACP tool-call payloads → the text the chat renders (port of
//! `tool-call-content.ts`).

use serde_json::Value;

/// Argument keys goose picks the human-meaningful bit of a call from, in
/// goose's own priority order.
const DETAIL_KEYS: [&str; 9] = [
    "command", "path", "file", "query", "url", "uri", "name", "pattern", "source",
];

/// Full detail of a tool call (`command`, `path`, …) from its raw arguments.
pub fn tool_detail_from_raw_input(raw_input: Option<&Value>) -> Option<String> {
    let args = raw_input?.as_object()?;
    for key in DETAIL_KEYS {
        let Some(value) = args.get(key) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let text = match value {
            Value::String(text) => text.clone(),
            other => serde_json::to_string(other).unwrap_or_default(),
        };
        if !text.trim().is_empty() {
            return Some(text);
        }
    }
    None
}

/// Text of one `ToolCallContent` entry. `None` for shapes we cannot render as
/// text (images, audio) — the caller then simply shows nothing.
pub fn tool_content_text(content: &Value) -> Option<String> {
    let entry = content.as_object()?;
    match entry.get("type").and_then(Value::as_str) {
        Some("content") => {
            let block = entry.get("content")?.as_object()?;
            if block.get("type").and_then(Value::as_str) == Some("text") {
                if let Some(text) = block.get("text").and_then(Value::as_str) {
                    return Some(text.to_string());
                }
            }
            // An embedded resource / link: the uri is the useful part.
            let uri = block
                .get("uri")
                .and_then(Value::as_str)
                .or_else(|| {
                    block
                        .get("resource")
                        .and_then(Value::as_object)
                        .and_then(|resource| resource.get("uri"))
                        .and_then(Value::as_str)
                });
            if let Some(uri) = uri {
                return Some(format!("📄 {uri}"));
            }
            match block.get("type").and_then(Value::as_str) {
                Some("image") => Some("🖼 image".into()),
                Some("audio") => Some("🔊 audio".into()),
                _ => None,
            }
        }
        Some("diff") => {
            let path = entry
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("diff");
            let next = entry.get("newText").and_then(Value::as_str).unwrap_or("");
            if next.is_empty() {
                Some(format!("📝 {path}"))
            } else {
                Some(format!("📝 {path}\n{next}"))
            }
        }
        Some("terminal") => entry
            .get("terminalId")
            .and_then(Value::as_str)
            .map(|id| format!("🖥 {id}")),
        _ => None,
    }
}

/// Live output goose streams while a tool runs (`_meta.toolNotification`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolLiveOutput {
    pub text: String,
    /// goose's monotonic counter, when it sends one.
    pub sequence: Option<u64>,
}

/// `_meta.toolNotification` of a `tool_call_update`, when it carries live output.
pub fn live_output_from_meta(meta: Option<&Value>) -> Option<ToolLiveOutput> {
    let notification = meta?.get("toolNotification")?.as_object()?;
    if notification.get("type").and_then(Value::as_str) != Some("live_output") {
        return None;
    }
    let params = notification.get("params").and_then(Value::as_object);
    let text: String = params
        .and_then(|params| params.get("chunks"))
        .and_then(Value::as_array)
        .map(|chunks| {
            chunks
                .iter()
                .filter_map(|chunk| chunk.get("output").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();
    if text.is_empty() {
        return None;
    }
    let sequence = params
        .and_then(|params| params.get("sequence"))
        .and_then(Value::as_u64);
    Some(ToolLiveOutput { text, sequence })
}

/// What one tool-call update does to the block's buffer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolCallPayload {
    /// Replace the buffer: goose restates the complete output on the final update.
    pub replace: Option<String>,
    /// Append: live output, arriving chunk by chunk.
    pub append: Option<String>,
}

/// Read one `tool_call` / `tool_call_update` into buffer operations.
pub fn tool_call_payload(update: &Value) -> ToolCallPayload {
    let mut payload = ToolCallPayload::default();
    if let Some(content) = update.get("content").and_then(Value::as_array) {
        let text = content
            .iter()
            .filter_map(tool_content_text)
            .collect::<Vec<_>>()
            .join("\n");
        if !text.is_empty() {
            payload.replace = Some(text);
        }
    }
    if let Some(live) = live_output_from_meta(update.get("_meta")) {
        payload.append = Some(live.text);
    }
    payload
}
