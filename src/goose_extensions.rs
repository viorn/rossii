//! Read extensions declared in `~/.config/goose/config.yaml` (port of
//! `goose-extensions.ts`).
//!
//! A set may reference profile extensions by name (`extensions: [fetch]`);
//! those are resolved into the same typed extension list the launcher would
//! build (`builtin`/`platform` → builtin, `stdio` → MCP stdio, `streamable_http`
//! → MCP HTTP).

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use crate::acp::extensions::ProfileExtensionEntry;
use crate::yaml;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GooseExtension {
    /// Key in the `extensions:` map of config.yaml — what sets reference.
    pub key: String,
    /// Human-friendly display name (`name:`), falls back to the key.
    pub name: String,
    /// builtin | platform | stdio | streamable_http
    pub ext_type: String,
    pub description: Option<String>,
    pub enabled: bool,
    pub cmd: Option<String>,
    pub args: Option<Vec<String>>,
    pub envs: Option<BTreeMap<String, String>>,
    pub uri: Option<String>,
    pub headers: Option<BTreeMap<String, String>>,
    pub timeout: Option<u64>,
}

fn object_map(value: Option<&Value>) -> Option<BTreeMap<String, String>> {
    let object = value?.as_object()?;
    Some(
        object
            .iter()
            .map(|(key, value)| {
                let text = match value {
                    Value::String(text) => text.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                (key.clone(), text)
            })
            .collect(),
    )
}

fn string_array(value: Option<&Value>) -> Option<Vec<String>> {
    Some(
        value?
            .as_array()?
            .iter()
            .map(|item| match item {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            })
            .collect(),
    )
}

/// List all extensions declared in Goose's config.yaml (enabled first, then
/// alphabetical).
pub fn list_goose_extensions(path: &Path) -> Vec<GooseExtension> {
    let Some(document) = yaml::parse_file(path) else {
        return Vec::new();
    };
    let Some(extensions) = document.get("extensions").and_then(Value::as_object) else {
        return Vec::new();
    };

    let mut result: Vec<GooseExtension> = Vec::new();
    for (key, raw) in extensions {
        let Some(raw) = raw.as_object() else {
            continue;
        };
        let name = raw
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or(key)
            .to_string();
        let ext_type = raw
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("stdio")
            .to_string();
        let timeout = raw
            .get("timeout")
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|value| value.round() as u64);
        result.push(GooseExtension {
            key: key.clone(),
            name,
            ext_type,
            description: raw
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string),
            enabled: raw.get("enabled").and_then(Value::as_bool).unwrap_or(true),
            cmd: raw.get("cmd").and_then(Value::as_str).map(str::to_string),
            args: string_array(raw.get("args")),
            envs: object_map(raw.get("envs")),
            uri: raw.get("uri").and_then(Value::as_str).map(str::to_string),
            headers: object_map(raw.get("headers")),
            timeout,
        });
    }

    result.sort_by(|a, b| {
        b.enabled
            .cmp(&a.enabled)
            .then_with(|| a.key.cmp(&b.key))
    });
    result
}

/// Look up one extension by its config.yaml key.
pub fn get_goose_extension(path: &Path, key: &str) -> Option<GooseExtension> {
    list_goose_extensions(path)
        .into_iter()
        .find(|extension| extension.key == key)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtensionArgs {
    /// Names to pass via `--with-builtin`.
    pub builtins: Vec<String>,
    /// Command specs to pass via `--with-extension`.
    pub stdio: Vec<String>,
    /// URLs to pass via `--with-streamable-http-extension`.
    pub http: Vec<String>,
    /// Problems encountered while resolving (unknown/unsupported extensions).
    pub warnings: Vec<String>,
}

/// `name:ENV=val cmd args...`, the spec goose's CLI splits on whitespace.
fn stdio_spec(extension: &GooseExtension) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(envs) = &extension.envs {
        for (key, value) in envs {
            parts.push(format!("{key}={value}"));
        }
    }
    parts.push(
        extension
            .cmd
            .clone()
            .unwrap_or_else(|| extension.key.clone()),
    );
    if let Some(args) = &extension.args {
        parts.extend(args.iter().cloned());
    }
    format!("{}:{}", extension.key, parts.join(" "))
}

/// Resolve config.yaml keys into the extension args a set needs.
pub fn build_extension_args(
    extensions: &[GooseExtension],
    keys: &[String],
    config_path: &Path,
) -> ExtensionArgs {
    let mut out = ExtensionArgs::default();
    if keys.is_empty() {
        return out;
    }
    let by_key: BTreeMap<&str, &GooseExtension> = extensions
        .iter()
        .map(|extension| (extension.key.as_str(), extension))
        .collect();

    for key in keys {
        let Some(extension) = by_key.get(key.as_str()).copied() else {
            out.warnings
                .push(format!("extension \"{key}\" not found in {}", config_path.display()));
            continue;
        };
        match extension.ext_type.as_str() {
            "builtin" | "platform" => out.builtins.push(key.clone()),
            "stdio" => {
                if extension.cmd.as_deref().unwrap_or("").is_empty() {
                    out.warnings
                        .push(format!("extension \"{key}\" has no \"cmd\" — skipped"));
                    continue;
                }
                out.stdio.push(stdio_spec(extension));
            }
            "streamable_http" | "streamable-http" => {
                let Some(uri) = extension.uri.as_deref().filter(|uri| !uri.is_empty()) else {
                    out.warnings
                        .push(format!("extension \"{key}\" has no \"uri\" — skipped"));
                    continue;
                };
                if extension
                    .headers
                    .as_ref()
                    .map(|headers| !headers.is_empty())
                    .unwrap_or(false)
                {
                    out.warnings.push(format!(
                        "extension \"{key}\" uses HTTP headers, which --with-streamable-http-extension cannot pass — use the Default profile for it or provide the token via env"
                    ));
                }
                match extension.timeout {
                    Some(timeout) if timeout > 0 => out.http.push(format!("{uri} timeout={timeout}")),
                    _ => out.http.push(uri.to_string()),
                }
            }
            other => out.warnings.push(format!(
                "extension \"{key}\" has unsupported type \"{other}\" — skipped"
            )),
        }
    }
    out
}

/// Convert config.yaml extensions into the profile builder's entries.
pub fn profile_entries(extensions: &[GooseExtension]) -> Vec<ProfileExtensionEntry> {
    extensions
        .iter()
        .map(|extension| ProfileExtensionEntry {
            key: extension.key.clone(),
            name: extension.name.clone(),
            ext_type: extension.ext_type.clone(),
            enabled: extension.enabled,
            cmd: extension.cmd.clone(),
            args: extension.args.clone(),
            envs: extension.envs.clone(),
            uri: extension.uri.clone(),
            headers: extension.headers.clone(),
        })
        .collect()
}
