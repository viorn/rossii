//! Provider configuration for HTTP model fetch (port of `src/config.ts`).
//!
//! Reads goose's `config.yaml` `providers:` map, enriches entries from
//! `custom_providers/*.json` (the only place goose keeps `base_url`/auth) and
//! discovers custom providers that are not listed in config.yaml. Secrets
//! come from the system keyring (`secret-tool`, 2 s timeout) or the sibling
//! `secrets.yaml`, matching the TypeScript port.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Map, Value, json};

use crate::acp::model_options::CustomProviderModelOption;
use crate::yaml;

/// One provider entry relevant for the model fetch HTTP request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderInfo {
    pub name: String,
    pub model: String,
    pub engine: Option<String>,
    pub base_url: Option<String>,
    pub auth_token: Option<String>,
    /// Env var goose's custom provider JSON names (`api_key_env`), for the
    /// 401/403 hint.
    pub api_key_env: Option<String>,
}

impl ProviderInfo {
    /// Non-empty `base_url`, if the provider is an HTTP provider.
    pub fn http_base_url(&self) -> Option<&str> {
        self.base_url.as_deref().filter(|url| !url.is_empty())
    }

    pub fn has_auth_token(&self) -> bool {
        self.auth_token
            .as_deref()
            .is_some_and(|token| !token.is_empty())
    }
}

// ─── Helpers ────────────────────────────────────────────────────────────────

fn json_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        })
        .collect();
    paths.sort();
    paths
}

fn read_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn strip_bearer(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("bearer") {
        let rest = &trimmed[6..];
        if rest
            .chars()
            .next()
            .is_some_and(|ch| ch.is_whitespace())
        {
            return rest.trim_start().to_string();
        }
    }
    trimmed.to_string()
}

fn positive_number(value: Option<&Value>) -> Option<u64> {
    let number = match value? {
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

// ─── Secrets ────────────────────────────────────────────────────────────────

/// Parse the `secret={...}` JSON payload out of `secret-tool` output.
fn keyring_secret_map(text: &str) -> Option<HashMap<String, String>> {
    let mut search = 0;
    while let Some(relative) = text[search..].find("secret") {
        let index = search + relative;
        let after_key = &text[index + "secret".len()..];
        let rest = after_key.trim_start();
        if let Some(after_eq) = rest.strip_prefix('=') {
            let after = after_eq.trim_start();
            if after.starts_with('{') {
                if let Some(end) = after.rfind('}') {
                    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&after[..=end]) {
                        let mut out = HashMap::new();
                        for (key, value) in map {
                            if let Some(value) = value.as_str().filter(|value| !value.is_empty()) {
                                out.insert(key, value.to_string());
                            }
                        }
                        if !out.is_empty() {
                            return Some(out);
                        }
                    }
                }
            }
        }
        search = index + "secret".len();
    }
    None
}

fn parse_secrets_yaml(text: &str) -> HashMap<String, String> {
    let mut secrets = HashMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        let value = if value.len() >= 2 {
            let bytes = value.as_bytes();
            if (bytes[0] == b'"' && bytes[value.len() - 1] == b'"')
                || (bytes[0] == b'\'' && bytes[value.len() - 1] == b'\'')
            {
                &value[1..value.len() - 1]
            } else {
                value
            }
        } else {
            value
        };
        if !key.is_empty() && !value.is_empty() {
            secrets.insert(key.to_string(), value.to_string());
        }
    }
    secrets
}

/// Read goose secrets: keyring first (authoritative when it has any), else
/// the sibling `secrets.yaml`.
pub fn read_goose_secrets(config_dir: &Path) -> HashMap<String, String> {
    let keyring = Command::new("timeout")
        .args(["2", "secret-tool", "search", "--all", "service", "goose"])
        .output()
        .or_else(|_| {
            Command::new("secret-tool")
                .args(["search", "--all", "service", "goose"])
                .output()
        });
    if let Ok(output) = keyring {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            if let Some(map) = keyring_secret_map(&text) {
                return map;
            }
        }
    }
    fs::read_to_string(config_dir.join("secrets.yaml"))
        .map(|text| parse_secrets_yaml(&text))
        .unwrap_or_default()
}

// ─── custom_providers JSON ──────────────────────────────────────────────────

fn headers_auth(data: &Value) -> &str {
    data.get("headers")
        .and_then(Value::as_object)
        .and_then(|headers| {
            headers
                .get("Authorization")
                .or_else(|| headers.get("authorization"))
        })
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn credentials(data: &Value) -> (String, String) {
    let env_key = data
        .get("api_key_env")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let secret_key = data
        .get("secrets")
        .and_then(Value::as_object)
        .and_then(|secrets| secrets.get("api_key").or_else(|| secrets.get("API_KEY")))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    (env_key, secret_key)
}

fn resolve_auth_token(
    data: &Value,
    custom_dir: &Path,
    secrets: &mut Option<HashMap<String, String>>,
) -> (String, Option<String>) {
    let bearer = strip_bearer(headers_auth(data));
    let (env_key, secret_key) = credentials(data);
    let mut token = bearer;
    if token.is_empty() && !env_key.is_empty() {
        token = std::env::var(&env_key)
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| {
                let map = secrets.get_or_insert_with(|| {
                    read_goose_secrets(custom_dir.parent().unwrap_or(custom_dir))
                });
                map.get(&env_key)
                    .filter(|value| !value.is_empty())
                    .cloned()
                    .unwrap_or_default()
            });
    }
    if token.is_empty() {
        token = secret_key;
    }
    let api_key_env = if env_key.is_empty() {
        None
    } else {
        Some(env_key)
    };
    (token, api_key_env)
}

fn provider_http_fields(
    data: &Value,
    custom_dir: &Path,
    secrets: &mut Option<HashMap<String, String>>,
) -> (Option<String>, Option<String>, Option<String>, Option<String>) {
    let engine = Some(
        data.get("engine")
            .and_then(Value::as_str)
            .filter(|engine| !engine.is_empty())
            .unwrap_or("openai")
            .to_string(),
    );
    let base_url = Some(
        data.get("base_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    );
    let (auth_token, api_key_env) = resolve_auth_token(data, custom_dir, secrets);
    (engine, base_url, Some(auth_token), api_key_env)
}

fn parse_yaml_providers(config_path: &Path) -> Vec<ProviderInfo> {
    let Some(document) = yaml::parse_file(config_path) else {
        return Vec::new();
    };
    let Some(providers) = document.get("providers").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for (name, raw) in providers {
        let Some(config) = raw.as_object() else {
            continue;
        };
        if config.get("enabled").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let Some(model) = config
            .get("model")
            .and_then(Value::as_str)
            .filter(|model| !model.is_empty())
        else {
            continue;
        };
        result.push(ProviderInfo {
            name: name.clone(),
            model: model.to_string(),
            ..Default::default()
        });
    }
    result
}

fn enrich_providers(providers: &mut [ProviderInfo], custom_dir: &Path) {
    if !custom_dir.exists() {
        return;
    }
    let mut secrets: Option<HashMap<String, String>> = None;
    for path in json_files(custom_dir) {
        let Some(data) = read_json(&path) else {
            continue;
        };
        let Some(name) = data.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(provider) = providers.iter_mut().find(|entry| entry.name == name) else {
            continue;
        };
        let (engine, base_url, auth_token, api_key_env) =
            provider_http_fields(&data, custom_dir, &mut secrets);
        provider.engine = engine;
        provider.base_url = base_url;
        provider.auth_token = auth_token;
        provider.api_key_env = api_key_env;
    }
}

/// Providers declared in `config.yaml` (enabled + model), enriched from
/// `custom_providers/*.json`. A `custom_*` provider is kept only when a JSON
/// file names it (matching the TS filter).
pub fn get_config_providers(config_path: &Path, custom_dir: &Path) -> Vec<ProviderInfo> {
    if !config_path.exists() {
        return Vec::new();
    }
    let mut custom_names: HashSet<String> = HashSet::new();
    for path in json_files(custom_dir) {
        if let Some(name) = read_json(&path)
            .and_then(|data| data.get("name").and_then(Value::as_str).map(str::to_string))
        {
            custom_names.insert(name);
        }
    }
    let mut providers = parse_yaml_providers(config_path);
    enrich_providers(&mut providers, custom_dir);
    providers.retain(|provider| {
        !provider.name.starts_with("custom_") || custom_names.contains(&provider.name)
    });
    providers
}

fn first_model_name(data: &Value) -> String {
    let Some(models) = data.get("models").and_then(Value::as_array) else {
        return String::new();
    };
    let Some(first) = models.first() else {
        return String::new();
    };
    match first {
        Value::String(name) => name.clone(),
        other => other
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    }
}

/// Custom providers present as `custom_providers/*.json` but absent from
/// `config.yaml`'s `providers:` map (created via `goose configure` or the
/// wizard).
pub fn get_discovered_custom_providers(
    custom_dir: &Path,
    yaml_providers: &[ProviderInfo],
) -> Vec<ProviderInfo> {
    let known: HashSet<&str> = yaml_providers
        .iter()
        .map(|provider| provider.name.as_str())
        .collect();
    let mut discovered = Vec::new();
    if !custom_dir.exists() {
        return discovered;
    }
    let mut secrets: Option<HashMap<String, String>> = None;
    for path in json_files(custom_dir) {
        let Some(data) = read_json(&path) else {
            continue;
        };
        let Some(name) = data.get("name").and_then(Value::as_str) else {
            continue;
        };
        if known.contains(name) {
            continue;
        }
        let (engine, base_url, auth_token, api_key_env) =
            provider_http_fields(&data, custom_dir, &mut secrets);
        discovered.push(ProviderInfo {
            name: name.to_string(),
            model: first_model_name(&data),
            engine,
            base_url,
            auth_token,
            api_key_env,
        });
    }
    discovered
}

/// The provider entry for `provider_name` from config.yaml + discovered JSON.
pub fn current_provider_config(
    config_path: &Path,
    custom_dir: &Path,
    provider_name: &str,
) -> Option<ProviderInfo> {
    let yaml_providers = get_config_providers(config_path, custom_dir);
    if let Some(found) = yaml_providers
        .iter()
        .find(|provider| provider.name == provider_name)
    {
        return Some(found.clone());
    }
    get_discovered_custom_providers(custom_dir, &yaml_providers)
        .into_iter()
        .find(|provider| provider.name == provider_name)
}

fn custom_provider_path(custom_dir: &Path, provider_name: &str) -> PathBuf {
    custom_dir.join(format!("{provider_name}.json"))
}

fn model_list_contains(models: &[Value], model_name: &str) -> bool {
    models.iter().any(|model| match model {
        Value::String(name) => name == model_name,
        other => other.get("name").and_then(Value::as_str) == Some(model_name),
    })
}

/// Whether `custom_providers/<provider>.json` already lists `model_name`.
pub fn is_model_in_custom_provider_json(
    custom_dir: &Path,
    provider_name: &str,
    model_name: &str,
) -> bool {
    let path = custom_provider_path(custom_dir, provider_name);
    let Some(data) = read_json(&path) else {
        return false;
    };
    let Some(models) = data.get("models").and_then(Value::as_array) else {
        return false;
    };
    model_list_contains(models, model_name)
}

/// Input modalities the TUI editor offers as the ready-made list. Providers
/// may report others (`speech`, …); those are preserved as-is when editing.
pub const KNOWN_MODALITIES: &[&str] = &["text", "image", "audio", "video", "documents"];

/// Whether `custom_providers/<provider>.json` exists on disk.
pub fn custom_provider_json_exists(custom_dir: &Path, provider_name: &str) -> bool {
    custom_provider_path(custom_dir, provider_name).try_exists().unwrap_or(false)
}
/// Add a model entry to `custom_providers/<provider>.json` unless already
/// present. Returns true when the file was changed.
pub fn add_model_to_custom_provider_json(
    custom_dir: &Path,
    provider_name: &str,
    model_name: &str,
    context_limit: Option<u64>,
    supports_vision: Option<bool>,
    supports_reasoning: Option<bool>,
    modalities: Option<&[String]>,
) -> bool {
    let path = custom_provider_path(custom_dir, provider_name);
    let Some(text) = fs::read_to_string(&path).ok() else {
        return false;
    };
    let Ok(mut data) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    let Some(object) = data.as_object_mut() else {
        return false;
    };
    let models = object
        .entry("models")
        .or_insert_with(|| Value::Array(Vec::new()));
    if !models.is_array() {
        *models = Value::Array(Vec::new());
    }
    let Some(models) = models.as_array_mut() else {
        return false;
    };
    if model_list_contains(models, model_name) {
        return false;
    }
    let mut entry = Map::new();
    entry.insert("name".into(), json!(model_name));
    entry.insert(
        "context_limit".into(),
        json!(context_limit.unwrap_or(128_000)),
    );
    if supports_vision == Some(true) {
        entry.insert("supports_vision".into(), json!(true));
    }
    if supports_reasoning == Some(true) {
        entry.insert("reasoning".into(), json!(true));
    }
    if let Some(modalities) = modalities {
        write_modalities_and_vision(&mut entry, modalities);
    }
    models.push(Value::Object(entry));
    match serde_json::to_string_pretty(&data) {
        Ok(text) => fs::write(&path, text).is_ok(),
        Err(_) => false,
    }
}

/// Update a model entry already present in `custom_providers/<provider>.json`.
/// `None` fields are left untouched; `modalities` (when `Some`) replaces the
/// stored list and synchronises `supports_vision` from the presence of
/// `image`. Returns true when the file was changed.
pub fn update_model_in_custom_provider_json(
    custom_dir: &Path,
    provider_name: &str,
    model_name: &str,
    context_limit: Option<u64>,
    modalities: Option<&[String]>,
    supports_vision: Option<bool>,
    supports_reasoning: Option<bool>,
) -> bool {
    let path = custom_provider_path(custom_dir, provider_name);
    let Some(text) = fs::read_to_string(&path).ok() else {
        return false;
    };
    let Ok(mut data) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    let Some(models) = data.get_mut("models").and_then(Value::as_array_mut) else {
        return false;
    };
    let Some(entry) = models.iter_mut().find(|model| {
        model_list_contains(std::slice::from_ref(model), model_name)
    }) else {
        return false;
    };
    let Some(object) = entry.as_object_mut() else {
        return false;
    };
    if let Some(limit) = context_limit.filter(|limit| *limit > 0) {
        object.insert("context_limit".into(), json!(limit));
    }
    if let Some(modalities) = modalities {
        write_modalities_and_vision(object, modalities);
    }
    if let Some(vision) = supports_vision {
        if vision {
            object.insert("supports_vision".into(), json!(true));
        } else {
            object.remove("supports_vision");
        }
    }
    if let Some(reasoning) = supports_reasoning {
        if reasoning {
            object.insert("reasoning".into(), json!(true));
        } else {
            object.remove("reasoning");
        }
    }
    match serde_json::to_string_pretty(&data) {
        Ok(text) => fs::write(&path, text).is_ok(),
        Err(_) => false,
    }
}

/// Persist `modalities` and derive `supports_vision` from an `image` entry so
/// the JSON stays consistent with what goose reads (`supports_vision`).
fn write_modalities_and_vision(entry: &mut Map<String, Value>, modalities: &[String]) {
    if modalities.is_empty() {
        entry.remove("modalities");
    } else {
        entry.insert("modalities".into(), json!(modalities));
    }
    if modalities.iter().any(|modality| modality == "image") {
        entry.insert("supports_vision".into(), json!(true));
    } else {
        entry.insert("supports_vision".into(), json!(false));
    }
}

/// Models listed in a custom provider's JSON file (empty when absent).
pub fn get_custom_provider_models(
    custom_dir: &Path,
    provider_name: &str,
) -> Vec<CustomProviderModelOption> {
    let path = custom_provider_path(custom_dir, provider_name);
    let Some(data) = read_json(&path) else {
        return Vec::new();
    };
    let Some(models) = data.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    models
        .iter()
        .filter_map(|model| match model {
            Value::String(name) => Some(CustomProviderModelOption {
                name: name.clone(),
                context_limit: None,
                supports_vision: false,
                supports_reasoning: false,
                modalities: Vec::new(),
            }),
            other => {
                let name = other.get("name").and_then(Value::as_str)?;
                let modalities: Vec<String> = other
                    .get("modalities")
                    .and_then(Value::as_array)
                    .map(|array| {
                        array
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let stored_vision =
                    other.get("supports_vision").and_then(Value::as_bool);
                Some(CustomProviderModelOption {
                    name: name.to_string(),
                    context_limit: positive_number(other.get("context_limit")),
                    supports_vision: stored_vision.unwrap_or_else(|| {
                        modalities.iter().any(|modality| modality == "image")
                    }),
                    supports_reasoning: other.get("reasoning").and_then(Value::as_bool)
                        == Some(true),
                    modalities,
                })
            }
        })
        .collect()
}

/// `context_limit` for one model from `custom_providers/<provider>.json`
/// (works for both `custom_*` providers and named ones like `routerai`).
pub fn model_context_limit(
    custom_dir: &Path,
    provider_name: &str,
    model_name: &str,
) -> Option<u64> {
    get_custom_provider_models(custom_dir, provider_name)
        .into_iter()
        .find(|model| model.name == model_name)
        .and_then(|model| model.context_limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_yaml_parses_pairs_and_quotes() {
        let text = "# comment\nCUSTOM_KEY: abc123\nQUOTED: \"with spaces\"\nSINGLE: 'x'\nEMPTY:\n";
        let secrets = parse_secrets_yaml(text);
        assert_eq!(secrets.get("CUSTOM_KEY").map(String::as_str), Some("abc123"));
        assert_eq!(secrets.get("QUOTED").map(String::as_str), Some("with spaces"));
        assert_eq!(secrets.get("SINGLE").map(String::as_str), Some("x"));
        assert!(!secrets.contains_key("EMPTY"));
    }

    #[test]
    fn keyring_output_extracts_secret_json() {
        let text = "attribute: foo\nsecret = {\"CUSTOM_LOCALAI_API_KEY\":\"k1\",\"OTHER\":\"k2\"}\n";
        let map = keyring_secret_map(text).unwrap();
        assert_eq!(map.get("CUSTOM_LOCALAI_API_KEY").map(String::as_str), Some("k1"));
        assert_eq!(map.get("OTHER").map(String::as_str), Some("k2"));
        assert!(keyring_secret_map("nothing here").is_none());
    }

    #[test]
    fn bearer_prefix_is_stripped_case_insensitively() {
        assert_eq!(strip_bearer("Bearer abc"), "abc");
        assert_eq!(strip_bearer("bearer   abc"), "abc");
        assert_eq!(strip_bearer("Basic abc"), "Basic abc");
        assert_eq!(strip_bearer("BearerToken"), "BearerToken");
        assert_eq!(strip_bearer("Bearer"), "Bearer");
    }
}
