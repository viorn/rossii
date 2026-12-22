//! API model discovery (port of the fetch half of `src/models.ts`).
//!
//! Asks a provider's OpenAI-compatible `/v1/models` endpoint for its current
//! model list. The request goes through `curl` (no extra Rust crates, works
//! for both the local `http://` LocalAI and HTTPS providers); headers are fed
//! via `--config -` on stdin so an API key never shows up in `argv`.

use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::provider_config::ProviderInfo;

const REQUEST_TIMEOUT_SECS: &str = "15";
const CAPABILITIES_TIMEOUT_SECS: &str = "5";
const WAIT_TIMEOUT: Duration = Duration::from_secs(20);
const STATUS_MARKER: &str = "\n__ROSSII_STATUS__";

/// One model parsed from a provider's `/models` response.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApiModelInfo {
    pub id: String,
    pub context_limit: Option<u64>,
    /// True when the provider advertises image input. goose's custom provider
    /// JSON only has `supports_vision`, so that is what gets persisted.
    pub supports_vision: Option<bool>,
    /// True when the provider advertises a reasoning/thinking mode (LocalAI
    /// capabilities list `thinking`; goose's JSON field is `reasoning`).
    pub supports_reasoning: Option<bool>,
    /// Input modalities reported by the API (`text`, `image`, …), lowercased.
    /// goose's JSON has no dedicated field, so `modalities` gets persisted
    /// next to `supports_vision` for the TUI editor.
    pub input_modalities: Option<Vec<String>>,
}

/// `<base_url>/models` when the base already ends in `/v1`, else
/// `<base_url>/v1/models` (same rule as the TS port). Providers whose
/// `base_url` points straight at the chat-completions endpoint (RouterAI-style)
/// get that suffix stripped first, so the model list resolves at the API root.
pub fn models_url(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let base = base
        .strip_suffix("/chat/completions")
        .or_else(|| base.strip_suffix("/completions"))
        .unwrap_or(base);
    if base.ends_with("/v1") {
        format!("{base}/models")
    } else {
        format!("{base}/v1/models")
    }
}

/// LocalAI exposes per-model capabilities (effective context size, input
/// modalities, thinking) next to the OpenAI-compatible list at
/// `/v1/models/capabilities`. Other providers 404 there; callers ignore that.
pub fn capabilities_url(models_url: &str) -> String {
    format!("{models_url}/capabilities")
}

/// The env var that would hold this provider's key: the JSON's `api_key_env`,
/// or goose's convention `<PROVIDER>_API_KEY` (full name, `custom_` included).
pub fn api_key_env_hint(provider: &ProviderInfo) -> String {
    provider
        .api_key_env
        .as_deref()
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{}_API_KEY", provider.name.to_uppercase()))
}

fn positive_limit(value: &Value) -> Option<u64> {
    let number = match value {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    if number.is_finite() && number > 0.0 {
        Some(number.round() as u64)
    } else {
        None
    }
}

/// Context limit from the fields custom providers use (OpenAI's `/v1/models`
/// has none; KodikRouter/RouterAI report one of these, LocalAI's capabilities
/// endpoint reports `context_size`).
fn extract_context_limit(model: &Value) -> Option<u64> {
    const FIELDS: [&str; 7] = [
        "context_limit",
        "max_context_length",
        "max_context",
        "context_window",
        "context_length",
        "context_size",
        "max_tokens",
    ];
    FIELDS
        .iter()
        .find_map(|field| model.get(*field).and_then(positive_limit))
}

fn normalize_modalities(list: &Value) -> Option<Vec<String>> {
    let array = list.as_array()?;
    let mut modalities: Vec<String> = array
        .iter()
        .filter_map(Value::as_str)
        .map(|item| item.trim().to_lowercase())
        .filter(|item| !item.is_empty())
        .collect();
    modalities.dedup();
    if modalities.is_empty() {
        None
    } else {
        Some(modalities)
    }
}

/// Input modalities from the OpenRouter-shaped fields the providers report:
/// `architecture.input_modalities` / top-level `input_modalities`, or
/// `architecture.modality` / `modality` like `text+image->text`.
fn extract_input_modalities(model: &Value) -> Option<Vec<String>> {
    let architecture = model.get("architecture");
    if let Some(list) = architecture
        .and_then(|arch| arch.get("input_modalities"))
        .or_else(|| model.get("input_modalities"))
    {
        if let Some(modalities) = normalize_modalities(list) {
            return Some(modalities);
        }
    }
    let modality = architecture
        .and_then(|arch| arch.get("modality"))
        .or_else(|| model.get("modality"))
        .and_then(Value::as_str)?;
    if !modality.contains("->") {
        return None;
    }
    let input = modality.split("->").next().unwrap_or("");
    let modalities: Vec<String> = input
        .split('+')
        .map(|part| part.trim().to_lowercase())
        .filter(|part| !part.is_empty())
        .collect();
    if modalities.is_empty() {
        None
    } else {
        Some(modalities)
    }
}

fn extract_supports_vision(
    model: &Value,
    input_modalities: Option<&[String]>,
) -> Option<bool> {
    if let Some(modalities) = input_modalities {
        return Some(modalities.iter().any(|modality| modality == "image"));
    }
    if let Some(value) = model.get("supports_vision").and_then(Value::as_bool) {
        return Some(value);
    }
    let capabilities = model.get("capabilities").and_then(Value::as_array)?;
    Some(capabilities.iter().filter_map(Value::as_str).any(|capability| {
        capability.trim().eq_ignore_ascii_case("vision")
    }))
}

fn extract_supports_reasoning(model: &Value) -> Option<bool> {
    for field in ["supports_reasoning", "reasoning"] {
        if let Some(value) = model.get(field).and_then(Value::as_bool) {
            return Some(value);
        }
    }
    let capabilities = model.get("capabilities").and_then(Value::as_array)?;
    Some(capabilities.iter().filter_map(Value::as_str).any(|capability| {
        let capability = capability.trim();
        capability.eq_ignore_ascii_case("thinking")
            || capability.eq_ignore_ascii_case("reasoning")
    }))
}

/// Parse a `/models` response body into sorted model entries.
pub fn parse_models_response(body: &str) -> Result<Vec<ApiModelInfo>, String> {
    let data: Value =
        serde_json::from_str(body).map_err(|error| format!("invalid JSON: {error}"))?;
    let mut models = Vec::new();
    let Some(entries) = data.get("data").and_then(Value::as_array) else {
        return Ok(models);
    };
    for entry in entries {
        let Some(id) = entry.get("id").and_then(Value::as_str) else {
            continue;
        };
        let input_modalities = extract_input_modalities(entry);
        let supports_vision =
            extract_supports_vision(entry, input_modalities.as_deref());
        models.push(ApiModelInfo {
            id: id.to_string(),
            context_limit: extract_context_limit(entry),
            supports_vision,
            supports_reasoning: extract_supports_reasoning(entry),
            input_modalities: input_modalities.clone(),
        });
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(models)
}

/// Fill the gaps in the primary model list from the capabilities response.
fn merge_capabilities(models: &mut [ApiModelInfo], capabilities: &[ApiModelInfo]) {
    for model in models.iter_mut() {
        let Some(extra) = capabilities.iter().find(|entry| entry.id == model.id) else {
            continue;
        };
        if model.context_limit.is_none() {
            model.context_limit = extra.context_limit;
        }
        if model.supports_vision.is_none() {
            model.supports_vision = extra.supports_vision;
        }
        if model.supports_reasoning.is_none() {
            model.supports_reasoning = extra.supports_reasoning;
        }
        if model.input_modalities.is_none() {
            model.input_modalities = extra.input_modalities.clone();
        }
    }
}

fn http_status_text(status: u16) -> &'static str {
    match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

fn curl_config_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

fn authorization_error(provider: &ProviderInfo, status: u16) -> String {
    let hint = api_key_env_hint(provider);
    if provider.has_auth_token() {
        format!(
            "Authentication failed (HTTP {status}). The API key for \"{}\" may be invalid or expired. Check your ${hint} environment variable.",
            provider.name
        )
    } else {
        format!(
            "Authentication failed (HTTP {status}). \"{}\" was asked without a key. Set ${hint}, or add \"headers\": {{\"Authorization\": \"Bearer <key>\"}} to ~/.config/goose/custom_providers/{}.json.",
            provider.name, provider.name
        )
    }
}

struct HttpGetResponse {
    status: u16,
    body: String,
}

async fn curl_get(
    provider: &ProviderInfo,
    url: &str,
    timeout_secs: &str,
) -> Result<HttpGetResponse, String> {
    let mut command = Command::new("curl");
    command
        .arg("--silent")
        .arg("--show-error")
        .arg("--location")
        .arg("--max-redirs")
        .arg("5")
        .arg("--max-time")
        .arg(timeout_secs)
        .arg("--config")
        .arg("-")
        .arg("--write-out")
        .arg(format!("{STATUS_MARKER}%{{http_code}}"))
        .arg("--url")
        .arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .map_err(|error| format!("could not run curl: {error}"))?;
    let mut config = String::from("header = \"Content-Type: application/json\"\n");
    if let Some(token) = provider
        .auth_token
        .as_deref()
        .filter(|token| !token.is_empty())
    {
        config.push_str(&format!(
            "header = \"Authorization: Bearer {}\"\n",
            curl_config_escape(token)
        ));
    }
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(config.as_bytes()).await;
        drop(stdin);
    }
    let output = match tokio::time::timeout(WAIT_TIMEOUT, child.wait_with_output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return Err(format!("could not run curl: {error}")),
        Err(_) => return Err("request timed out".into()),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("curl exited with {}", output.status)
        } else {
            stderr
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let Some(marker) = stdout.rfind(STATUS_MARKER) else {
        return Err("no HTTP response".into());
    };
    let body = stdout[..marker].to_string();
    let status: u16 = stdout[marker + STATUS_MARKER.len()..]
        .trim()
        .parse()
        .map_err(|_| "could not read HTTP status".to_string())?;
    Ok(HttpGetResponse { status, body })
}

/// Fetch the provider's model list from its OpenAI-compatible `/models`.
/// When the list carries no context/window or modality metadata (LocalAI,
/// OpenAI), try the LocalAI capabilities endpoint and merge what it reports.
pub async fn fetch_models(provider: &ProviderInfo) -> Result<Vec<ApiModelInfo>, String> {
    let Some(base_url) = provider.http_base_url() else {
        return Err(format!(
            "\"{}\" has no base_url — it is not an HTTP provider, so it has no /v1/models to ask.",
            provider.name
        ));
    };
    let url = models_url(base_url);
    let response = curl_get(provider, &url, REQUEST_TIMEOUT_SECS).await?;
    if response.status == 401 || response.status == 403 {
        return Err(authorization_error(provider, response.status));
    }
    if !(200..300).contains(&response.status) {
        let reason = http_status_text(response.status);
        return Err(if reason.is_empty() {
            format!("HTTP {}", response.status)
        } else {
            format!("HTTP {}: {reason}", response.status)
        });
    }
    let mut models = parse_models_response(&response.body)
        .map_err(|error| format!("invalid JSON from {url}: {error}"))?;
    // Only LocalAI-style servers (no context metadata anywhere in /models)
    // need the capabilities request; providers that already report context
    // (RouterAI, KodikRouter) would just 404 there on every fetch.
    let needs_capabilities = !models.is_empty()
        && models.iter().all(|model| model.context_limit.is_none());
    if needs_capabilities {
        let caps_url = capabilities_url(&url);
        if let Ok(caps) = curl_get(provider, &caps_url, CAPABILITIES_TIMEOUT_SECS).await {
            if (200..300).contains(&caps.status) {
                if let Ok(capabilities) = parse_models_response(&caps.body) {
                    merge_capabilities(&mut models, &capabilities);
                }
            }
        }
    }
    Ok(models)
}
