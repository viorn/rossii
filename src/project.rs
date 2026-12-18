//! Per-project meta — remembers last used provider/model/set and watchdogs
//! (port of `project.ts`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::util::Environment;

// ─── Types ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectTimeouts {
    pub idle_ms: Option<u64>,
    pub tool_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectMeta {
    /// History of models used per provider (first = last used).
    pub model_history: BTreeMap<String, Vec<String>>,
    /// History of providers used in this project (first = last used).
    pub provider_history: Vec<String>,
    /// History of recipes (kept for backwards compatibility).
    pub recipe_history: Vec<String>,
    /// History of session sets (`""` = none).
    pub set_history: Vec<String>,
    /// Maps session name → worktree path.
    pub worktrees: BTreeMap<String, String>,
    /// Watchdog values set with `/timeout` in this directory.
    pub timeouts: Option<ProjectTimeouts>,
}

/// Patch for `write_project_timeouts`: `None` leaves the key alone,
/// `Some(None)` forgets it, `Some(Some(ms))` sets it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TimeoutsPatch {
    pub idle_ms: Option<Option<u64>>,
    pub tool_ms: Option<Option<u64>>,
}

// ─── Paths ──────────────────────────────────────────────────────────────────

/// `~/.config/rossii/projects` (or the legacy `~/.config/cgoose/projects`
/// while the new directory does not exist).
pub fn resolve_projects_dir(home: &Path, env: &dyn Environment) -> PathBuf {
    if let Some(override_dir) = env.get("PROJECTS_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(override_dir);
    }
    let current = home.join(".config/rossii/projects");
    let legacy = home.join(".config/cgoose/projects");
    if !current.exists() && legacy.exists() {
        legacy
    } else {
        current
    }
}

/// Stable project key: dirname + short SHA-256 of the full path.
pub fn project_key(cwd: &Path) -> String {
    let dir = std::path::absolute(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let basename = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let digest = Sha256::digest(dir.to_string_lossy().as_bytes());
    let hash: String = digest.iter().take(4).map(|byte| format!("{byte:02x}")).collect();
    format!("{basename}-{hash}")
}

/// `<projects_dir>/<project_key>.json`.
pub fn project_meta_path(projects_dir: &Path, cwd: &Path) -> PathBuf {
    projects_dir.join(format!("{}.json", project_key(cwd)))
}

// ─── Helpers ────────────────────────────────────────────────────────────────

fn read_raw(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_json(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let text = format!(
        "{}\n",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string())
    );
    let _ = fs::write(path, text);
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_timeouts(value: Option<&Value>) -> Option<ProjectTimeouts> {
    let object = value?.as_object()?;
    let number = |key: &str| -> Option<u64> {
        let number = object.get(key)?.as_f64()?;
        if number.is_finite() && number >= 0.0 {
            Some(number.round() as u64)
        } else {
            None
        }
    };
    Some(ProjectTimeouts {
        idle_ms: number("idleMs"),
        tool_ms: number("toolMs"),
    })
}

// ─── Read / Write ───────────────────────────────────────────────────────────

/// Read project meta, migrating the old `{provider, model}` shape.
pub fn read_project_meta(path: &Path) -> Option<ProjectMeta> {
    let raw = read_raw(path)?;
    let object = raw.as_object()?;

    // modelHistory: migrate `{ provider, model }` when absent.
    let mut model_history: BTreeMap<String, Vec<String>> = BTreeMap::new();
    match object.get("modelHistory") {
        Some(Value::Object(map)) => {
            for (provider, models) in map {
                model_history.insert(provider.clone(), string_list(Some(models)));
            }
        }
        _ => {
            if let Some(model) = object.get("model").and_then(Value::as_str) {
                if !model.is_empty() {
                    let provider = object
                        .get("provider")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    model_history.insert(provider, vec![model.to_string()]);
                }
            }
        }
    }

    // providerHistory: migrate from `provider` when absent, then drop empties.
    let provider_history: Vec<String> = match object.get("providerHistory") {
        Some(Value::Array(_)) => string_list(object.get("providerHistory"))
            .into_iter()
            .filter(|entry| !entry.is_empty())
            .collect(),
        _ => object
            .get("provider")
            .and_then(Value::as_str)
            .filter(|provider| !provider.is_empty())
            .map(|provider| vec![provider.to_string()])
            .unwrap_or_default(),
    };

    // recipeHistory: "" is a valid recipe entry and preserved.
    let recipe_history: Vec<String> = match object.get("recipeHistory") {
        Some(Value::Array(_)) => string_list(object.get("recipeHistory")),
        _ => match object.get("recipe") {
            Some(Value::String(recipe)) => vec![recipe.clone()],
            Some(Value::Null) | None => Vec::new(),
            Some(other) => vec![other.to_string()],
        },
    };

    let set_history = string_list(object.get("setHistory"));

    let mut worktrees = BTreeMap::new();
    if let Some(map) = object.get("worktrees").and_then(Value::as_object) {
        for (name, path) in map {
            if let Some(path) = path.as_str() {
                worktrees.insert(name.clone(), path.to_string());
            }
        }
    }

    let timeouts = parse_timeouts(object.get("timeouts"));

    Some(ProjectMeta {
        model_history,
        provider_history,
        recipe_history,
        set_history,
        worktrees,
        timeouts,
    })
}

fn push_front_unique(list: &mut Vec<String>, value: &str, keep_empty: bool, max: usize) {
    list.retain(|entry| entry != value && (keep_empty || !entry.is_empty()));
    list.insert(0, value.to_string());
    list.truncate(max);
}

/// Save provider + model + set selection to project meta, merging histories.
pub fn write_project_meta(path: &Path, provider: &str, model: &str, session_set: Option<&str>) {
    let existing = read_raw(path).and_then(|value| value.as_object().cloned());
    let mut output = Map::new();

    // modelHistory
    let mut model_history = existing
        .as_ref()
        .and_then(|object| object.get("modelHistory"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut models = string_list(model_history.get(provider));
    models.retain(|entry| entry != model);
    models.insert(0, model.to_string());
    models.truncate(10);
    model_history.insert(
        provider.to_string(),
        Value::Array(models.into_iter().map(Value::String).collect()),
    );
    output.insert("modelHistory".into(), Value::Object(model_history));

    // providerHistory
    let mut provider_history = string_list(
        existing
            .as_ref()
            .and_then(|object| object.get("providerHistory")),
    );
    push_front_unique(&mut provider_history, provider, false, 10);
    output.insert(
        "providerHistory".into(),
        Value::Array(provider_history.into_iter().map(Value::String).collect()),
    );

    // setHistory
    let existing_sets = string_list(
        existing
            .as_ref()
            .and_then(|object| object.get("setHistory")),
    );
    let effective_set = match session_set {
        Some(value) => value.to_string(),
        None => existing_sets.first().cloned().unwrap_or_default(),
    };
    let mut set_history = existing_sets;
    push_front_unique(&mut set_history, &effective_set, true, 10);
    output.insert(
        "setHistory".into(),
        Value::Array(set_history.into_iter().map(Value::String).collect()),
    );

    // worktrees (preserved as-is)
    let worktrees = existing
        .as_ref()
        .and_then(|object| object.get("worktrees"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    output.insert("worktrees".into(), worktrees);

    // timeouts (`/timeout` writes its own key)
    if let Some(timeouts) = existing
        .as_ref()
        .and_then(|object| object.get("timeouts"))
        .filter(|value| !value.is_null())
    {
        output.insert("timeouts".into(), timeouts.clone());
    }

    write_json(path, &Value::Object(output));
}

// ─── Timeouts ───────────────────────────────────────────────────────────────

/// Watchdog values saved for this directory (empty when none are).
pub fn read_project_timeouts(path: &Path) -> ProjectTimeouts {
    let Some(raw) = read_raw(path) else {
        return ProjectTimeouts::default();
    };
    parse_timeouts(raw.get("timeouts")).unwrap_or_default()
}

/// Save (or forget, with `None`) watchdog values for this directory, merging
/// into the existing file. Removes `timeouts` entirely when nothing is saved.
pub fn write_project_timeouts(path: &Path, patch: &TimeoutsPatch) {
    let mut meta = read_raw(path)
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    let mut current = meta
        .get("timeouts")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let entries = [
        ("idleMs", patch.idle_ms),
        ("toolMs", patch.tool_ms),
    ];
    for (key, value) in entries {
        match value {
            None => {}
            Some(None) => {
                current.remove(key);
            }
            Some(Some(ms)) => {
                current.insert(key.to_string(), json!(ms));
            }
        }
    }

    if current.is_empty() {
        meta.remove("timeouts");
    } else {
        meta.insert("timeouts".into(), Value::Object(current));
    }

    write_json(path, &Value::Object(meta));
}
