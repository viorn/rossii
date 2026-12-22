//! rossii configuration and session sets (port of `rossii-config.ts`).
//!
//! Settings live in `~/.config/rossii` (or the pre-3.0 `~/.config/cgoose`,
//! which is read while the new directory does not exist). Session sets are
//! individual `<name>.yaml` / `.yml` / `.json` files in `sets/`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::util::Environment;
use crate::yaml;

/// Sentinel for the "Default" pseudo-set: load Goose's own profile from
/// `~/.config/goose/config.yaml` instead of a set's extension list.
pub const DEFAULT_PROFILE_SENTINEL: &str = "__default__";

/// File extensions tried for a set, ordered by preference.
const SET_EXTENSIONS: [&str; 3] = [".yaml", ".yml", ".json"];

/// A named session set — bundles a system prompt with extensions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionSet {
    pub name: String,
    pub title: String,
    pub description: Option<String>,
    pub system_prompt: String,
    pub builtins: Vec<String>,
    pub extensions: Option<Vec<String>>,
    pub stdio_extensions: Option<Vec<String>>,
    /// Default for the chat's idle watchdog (ms; 0 = off).
    pub idle_timeout_ms: Option<u64>,
    /// Default for the tool watchdog (ms; 0 = only the hard cap).
    pub tool_ms: Option<u64>,
}

/// `~/.config/rossii/config.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RossiiConfig {
    /// `"no-worktree"` (default) or `"worktree"`.
    pub default_mode: String,
}

impl Default for RossiiConfig {
    fn default() -> Self {
        Self {
            default_mode: "no-worktree".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RossiiPaths {
    pub config_dir: PathBuf,
    pub config_path: PathBuf,
    pub sets_dir: PathBuf,
}

// ─── Paths ──────────────────────────────────────────────────────────────────

/// Where settings live: the override (`ROSSII_CONFIG_DIR`), the current
/// directory, or the pre-3.0 legacy one when the current one is absent.
pub fn resolve_config_dir(home: &Path, env: &dyn Environment) -> PathBuf {
    if let Some(override_dir) = env.get("CONFIG_DIR").filter(|value| !value.is_empty()) {
        return PathBuf::from(override_dir);
    }
    let current = home.join(".config/rossii");
    let legacy = home.join(".config/cgoose");
    if !current.exists() && legacy.exists() {
        legacy
    } else {
        current
    }
}

pub fn rossii_paths(home: &Path, env: &dyn Environment) -> RossiiPaths {
    let config_dir = resolve_config_dir(home, env);
    RossiiPaths {
        config_path: config_dir.join("config.json"),
        sets_dir: config_dir.join("sets"),
        config_dir,
    }
}

// ─── Config ─────────────────────────────────────────────────────────────────

/// Read rossii's own config; defaults when the file is missing or corrupt.
pub fn read_rossii_config(path: &Path) -> RossiiConfig {
    let Some(text) = fs::read_to_string(path).ok() else {
        return RossiiConfig::default();
    };
    let Ok(raw) = serde_json::from_str::<Value>(&text) else {
        return RossiiConfig::default();
    };
    let mode = raw.get("default_mode").and_then(Value::as_str);
    RossiiConfig {
        default_mode: if mode == Some("no-worktree") {
            "no-worktree".into()
        } else {
            "worktree".into()
        },
    }
}

// ─── Local settings (config.json) ───────────────────────────────────────────

/// PageUp/PageDown step: one viewport (minus overlap, like the original
/// pi-tui) or a fixed number of lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollPage {
    Page,
    Lines(usize),
}

impl Default for ScrollPage {
    fn default() -> Self {
        ScrollPage::Page
    }
}

/// Local rossii preferences stored in the same `config.json` as the wizard's
/// `default_mode`. Unknown keys are preserved when a setting is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RossiiSettings {
    /// Ask goose for LLM-generated tool titles / chain summaries
    /// (`clientCapabilities._meta.goose.toolCallLabelEnrichment`).
    pub tool_call_label_enrichment: bool,
    /// Raw block-mode setting (`live`/`open`/`open-without-tools`/`done`/`closed`), when saved.
    pub acp_blocks: Option<String>,
    /// Steer a running turn with Enter.
    pub acp_steer: bool,
    /// Transcript lines moved by one mouse-wheel notch (1–10).
    pub scroll_wheel_lines: usize,
    /// Multiplier applied to the wheel step while Shift is held (1–10).
    pub scroll_shift_multiplier: usize,
    /// PageUp/PageDown step: viewport minus overlap or fixed lines.
    pub scroll_page: ScrollPage,
}

impl Default for RossiiSettings {
    fn default() -> Self {
        Self {
            tool_call_label_enrichment: true,
            acp_blocks: None,
            acp_steer: true,
            scroll_wheel_lines: 1,
            scroll_shift_multiplier: 3,
            scroll_page: ScrollPage::Page,
        }
    }
}

fn read_config_object(path: &Path) -> Map<String, Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|raw| raw.as_object().cloned())
        .unwrap_or_default()
}

/// Read local settings; defaults when the file is missing, corrupt or a value
/// has the wrong type.
pub fn read_rossii_settings(path: &Path) -> RossiiSettings {
    let object = read_config_object(path);
    let defaults = RossiiSettings::default();
    RossiiSettings {
        tool_call_label_enrichment: object
            .get("tool_call_label_enrichment")
            .and_then(Value::as_bool)
            .unwrap_or(defaults.tool_call_label_enrichment),
        acp_blocks: object
            .get("acp_blocks")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        acp_steer: object
            .get("acp_steer")
            .and_then(Value::as_bool)
            .unwrap_or(defaults.acp_steer),
        scroll_wheel_lines: object
            .get("scroll_wheel_lines")
            .and_then(Value::as_u64)
            .map(|lines| lines.clamp(1, 10) as usize)
            .unwrap_or(defaults.scroll_wheel_lines),
        scroll_shift_multiplier: object
            .get("scroll_shift_multiplier")
            .and_then(Value::as_u64)
            .map(|multiplier| multiplier.clamp(1, 10) as usize)
            .unwrap_or(defaults.scroll_shift_multiplier),
        scroll_page: match object.get("scroll_page") {
            Some(Value::String(value)) if value.eq_ignore_ascii_case("page") => ScrollPage::Page,
            Some(Value::Number(number)) => number
                .as_u64()
                .map(|lines| ScrollPage::Lines(lines.clamp(1, 500) as usize))
                .unwrap_or(defaults.scroll_page),
            _ => defaults.scroll_page,
        },
    }
}

/// Merge one key into `config.json`, keeping `default_mode` and unknown keys.
/// Returns `false` when the file could not be written.
pub fn write_rossii_setting(path: &Path, key: &str, value: Value) -> bool {
    let mut object = read_config_object(path);
    object.insert(key.to_string(), value);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let text = format!(
        "{}\n",
        serde_json::to_string_pretty(&Value::Object(object)).unwrap_or_else(|_| "{}".to_string())
    );
    fs::write(path, text).is_ok()
}

fn env_flag(raw: &str) -> bool {
    !matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "0" | "off" | "false" | "no"
    )
}

/// `ROSSII_ACP_TOOL_LABELS` (`0`/`off`/`false`/`no` = off) wins over
/// `tool_call_label_enrichment` in `config.json`; default on.
pub fn resolve_tool_label_enrichment(config_path: &Path, env: &dyn Environment) -> bool {
    if let Some(raw) = env.get("ACP_TOOL_LABELS") {
        return env_flag(&raw);
    }
    read_rossii_settings(config_path).tool_call_label_enrichment
}

/// `ROSSII_ACP_STEER` (`0`/`off`/`false`/`no` = off) wins over `acp_steer`;
/// default on.
pub fn resolve_acp_steer(config_path: &Path, env: &dyn Environment) -> bool {
    if let Some(raw) = env.get("ACP_STEER") {
        return env_flag(&raw);
    }
    read_rossii_settings(config_path).acp_steer
}

/// Raw block-mode setting: `ROSSII_ACP_BLOCKS` wins over `acp_blocks`.
pub fn resolve_acp_blocks(config_path: &Path, env: &dyn Environment) -> Option<String> {
    if let Some(raw) = env.get("ACP_BLOCKS").filter(|value| !value.trim().is_empty()) {
        return Some(raw);
    }
    read_rossii_settings(config_path).acp_blocks
}

// ─── Session sets ───────────────────────────────────────────────────────────

fn normalize_ms(value: Option<&Value>) -> Option<u64> {
    let number = value?.as_f64()?;
    if number.is_finite() && number >= 0.0 {
        Some(number.round() as u64)
    } else {
        None
    }
}

fn string_list(value: Option<&Value>) -> Option<Vec<String>> {
    let array = value?.as_array()?;
    Some(
        array
            .iter()
            .map(|item| match item {
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            })
            .collect(),
    )
}

fn first_string(data: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| data.get(*key).and_then(Value::as_str))
        .map(str::to_string)
}

/// Read one set file (JSON or YAML). The file name is the canonical slug, so
/// a missing `name:` falls back to it.
pub fn read_set_file(path: &Path) -> Option<SessionSet> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())?;
    let data = if extension == "json" {
        let text = fs::read_to_string(path).ok()?;
        serde_json::from_str::<Value>(&text).ok()?
    } else {
        yaml::parse_file(path)?
    };
    let object = data.as_object()?;

    let fallback_name = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or(fallback_name);
    if name.is_empty() {
        return None;
    }
    let title = object
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(&name)
        .to_string();
    let description = object
        .get("description")
        .and_then(Value::as_str)
        .map(str::to_string);
    let system_prompt = first_string(object, &["systemPrompt", "system_prompt"])
        .unwrap_or_default();
    let builtins = string_list(
        object
            .get("builtins")
            .or_else(|| object.get("builtin_extensions")),
    )
    .unwrap_or_default();
    let extensions = string_list(
        object
            .get("extensions")
            .or_else(|| object.get("gooseExtensions"))
            .or_else(|| object.get("goose_extensions")),
    );
    let stdio_extensions = string_list(
        object
            .get("stdioExtensions")
            .or_else(|| object.get("stdio_extensions")),
    );
    let idle_timeout_ms = normalize_ms(
        object
            .get("idleTimeoutMs")
            .or_else(|| object.get("idle_timeout_ms")),
    );
    let tool_ms = normalize_ms(object.get("toolMs").or_else(|| object.get("tool_ms")));

    Some(SessionSet {
        name,
        title,
        description,
        system_prompt,
        builtins,
        extensions,
        stdio_extensions,
        idle_timeout_ms,
        tool_ms,
    })
}

fn extension_priority(path: &Path) -> usize {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "yaml" => 0,
        "yml" => 1,
        "json" => 2,
        _ => usize::MAX,
    }
}

/// Read every set in the directory. Corrupt or unsupported files are skipped;
/// when several formats declare the same set, YAML wins over YML over JSON.
pub fn list_session_sets(sets_dir: &Path) -> BTreeMap<String, SessionSet> {
    let mut sets: BTreeMap<String, SessionSet> = BTreeMap::new();
    let mut priorities: BTreeMap<String, usize> = BTreeMap::new();
    let Ok(entries) = fs::read_dir(sets_dir) else {
        return sets;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| extension_priority(path) != usize::MAX)
        .collect();
    paths.sort();
    for path in paths {
        let Some(set) = read_set_file(&path) else {
            continue;
        };
        let priority = extension_priority(&path);
        let previous = priorities.get(&set.name).copied().unwrap_or(usize::MAX);
        if priority <= previous {
            priorities.insert(set.name.clone(), priority);
            sets.insert(set.name.clone(), set);
        }
    }
    sets
}

/// Read one set by name, trying `.yaml`, `.yml`, then `.json`.
pub fn get_session_set(sets_dir: &Path, name: &str) -> Option<SessionSet> {
    for extension in SET_EXTENSIONS {
        let path = sets_dir.join(format!("{name}{extension}"));
        if path.exists() {
            return read_set_file(&path);
        }
    }
    None
}

// ─── Writing (wizard port) ──────────────────────────────────────────────────

fn yaml_scalar(value: &str) -> String {
    let plain = !value.is_empty()
        && !value.contains('\n')
        && !value.contains('\r')
        && !value.contains('#')
        && !value.contains(": ")
        && !value.starts_with(' ')
        && !value.ends_with(' ')
        && !matches!(value, "null" | "true" | "false" | "~")
        && value.parse::<f64>().is_err();
    if plain {
        value.to_string()
    } else {
        serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
    }
}

fn write_string_list(out: &mut String, key: &str, values: &[String]) {
    if values.is_empty() {
        return;
    }
    out.push_str(key);
    out.push_str(":\n");
    for value in values {
        out.push_str("  - ");
        out.push_str(&yaml_scalar(value));
        out.push('\n');
    }
}

/// Create or update a set, saved as YAML (`<name>.yaml`).
pub fn save_session_set(sets_dir: &Path, set: &SessionSet) {
    let mut out = String::new();
    out.push_str(&format!("name: {}\n", yaml_scalar(&set.name)));
    out.push_str(&format!("title: {}\n", yaml_scalar(&set.title)));
    write_string_list(&mut out, "builtins", &set.builtins);
    if let Some(description) = set.description.as_deref().filter(|text| !text.is_empty()) {
        out.push_str(&format!("description: {}\n", yaml_scalar(description)));
    }
    if !set.system_prompt.is_empty() {
        out.push_str(&format!("systemPrompt: {}\n", yaml_scalar(&set.system_prompt)));
    }
    if let Some(extensions) = &set.extensions {
        write_string_list(&mut out, "extensions", extensions);
    }
    if let Some(stdio) = &set.stdio_extensions {
        write_string_list(&mut out, "stdioExtensions", stdio);
    }
    if let Some(ms) = set.idle_timeout_ms {
        out.push_str(&format!("idleTimeoutMs: {ms}\n"));
    }
    if let Some(ms) = set.tool_ms {
        out.push_str(&format!("toolMs: {ms}\n"));
    }
    let _ = fs::create_dir_all(sets_dir);
    let _ = fs::write(sets_dir.join(format!("{}.yaml", set.name)), out);
}

/// Delete a set in every format; false when no file existed.
pub fn delete_session_set(sets_dir: &Path, name: &str) -> bool {
    let mut deleted = false;
    for extension in SET_EXTENSIONS {
        let path = sets_dir.join(format!("{name}{extension}"));
        if fs::remove_file(&path).is_ok() {
            deleted = true;
        }
    }
    deleted
}
