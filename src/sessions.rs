//! Goose session listing and project-directory resolution (port of
//! `src/sessions.ts` and the session-related helpers from `src/worktree.ts`).
//!
//! The goose sessions DB is opened read-only; when it is missing or
//! unreadable we fall back to `goose session list --format json` (which only
//! reports `user` and `scheduled` sessions, not ACP ones).

use std::path::{Path, PathBuf};
use std::process::Command;

use rusqlite::{Connection, OpenFlags, params};
use serde_json::Value;

const VISIBLE_SESSION_TYPES: [&str; 3] = ["user", "scheduled", "acp"];
const WORKTREE_DIR: &str = ".worktree";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GooseSession {
    pub id: String,
    pub name: String,
    pub working_dir: String,
    /// Goose session type: `"user"`, `"scheduled"`, `"acp"`, …
    pub session_type: Option<String>,
    pub provider_name: Option<String>,
    pub model_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub message_count: u64,
}

// ─── Paths ───────────────────────────────────────────────────────────────────

/// Path of goose's sessions database. `goose_path_root` mirrors
/// `$GOOSE_PATH_ROOT` (data dir = `<root>/data`).
pub fn sessions_db_path(home: &Path, goose_path_root: Option<&Path>) -> PathBuf {
    let data_dir = match goose_path_root {
        Some(root) => root.join("data"),
        None => home.join(".local/share/goose"),
    };
    data_dir.join("sessions").join("sessions.db")
}

/// Sessions DB resolved from the process environment (`$GOOSE_PATH_ROOT` /
/// `$HOME`).
pub fn default_sessions_db_path() -> Option<PathBuf> {
    let root = std::env::var_os("GOOSE_PATH_ROOT")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    match (home, root) {
        (_, Some(root)) => Some(sessions_db_path(Path::new(""), Some(&root))),
        (Some(home), None) => Some(sessions_db_path(&home, None)),
        (None, None) => None,
    }
}

// ─── List sessions ───────────────────────────────────────────────────────────

/// Read sessions from the goose sqlite DB. Returns `None` when the DB is
/// missing/unreadable so the caller can fall back to the CLI.
pub fn list_sessions_from_db(path: &Path) -> Option<Vec<GooseSession>> {
    if !path.exists() {
        return None;
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let sql = "
SELECT
  s.id                                AS id,
  s.working_dir                       AS working_dir,
  COALESCE(NULLIF(s.name, ''), NULLIF(s.description, ''), '') AS name,
  s.session_type                      AS session_type,
  s.provider_name                     AS provider_name,
  s.model_config_json                 AS model_config_json,
  s.created_at                        AS created_at,
  s.updated_at                        AS updated_at,
  (
    SELECT COUNT(*) FROM messages m
    WHERE m.session_id = s.id
      AND COALESCE(json_extract(m.metadata_json, '$.userVisible'), 1) != 0
  )                                   AS message_count,
  COALESCE(
    (
      SELECT MAX(CASE WHEN m2.created_timestamp > 10000000000
                      THEN m2.created_timestamp / 1000
                      ELSE m2.created_timestamp END)
      FROM messages m2
      WHERE m2.session_id = s.id
    ),
    CAST(strftime('%s', s.updated_at) AS INTEGER),
    CAST(strftime('%s', s.created_at) AS INTEGER),
    0
  )                                   AS sort_ts
FROM sessions s
WHERE s.session_type IN (?1, ?2, ?3)
ORDER BY sort_ts DESC, s.id DESC";
    let mut stmt = conn.prepare(sql).ok()?;
    let rows = stmt
        .query_map(params![VISIBLE_SESSION_TYPES[0], VISIBLE_SESSION_TYPES[1], VISIBLE_SESSION_TYPES[2]], |row| {
            let id: String = row.get::<_, Option<String>>(0)?.unwrap_or_default();
            let working_dir: String = row.get::<_, Option<String>>(1)?.unwrap_or_default();
            let name: String = row.get::<_, Option<String>>(2)?.unwrap_or_default();
            let session_type: Option<String> = row.get(3)?;
            let provider_name: Option<String> = row.get(4)?;
            let model_config_json: Option<String> = row.get(5)?;
            let created_at: String = row.get::<_, Option<String>>(6)?.unwrap_or_default();
            let updated_at: String = row.get::<_, Option<String>>(7)?.unwrap_or_default();
            let message_count: i64 = row.get::<_, Option<i64>>(8)?.unwrap_or(0);
            Ok(GooseSession {
                id,
                name,
                working_dir,
                session_type,
                provider_name,
                model_name: model_name_from_json(model_config_json.as_deref()),
                created_at: to_iso_utc(&created_at),
                updated_at: to_iso_utc(&updated_at),
                message_count: message_count.max(0) as u64,
            })
        })
        .ok()?;
    rows.collect::<Result<Vec<_>, _>>().ok()
}

fn model_name_from_json(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let parsed: Value = serde_json::from_str(raw).ok()?;
    parsed
        .get("model_name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

/// SQLite stores timestamps as `YYYY-MM-DD HH:MM:SS` in UTC; goose's JSON
/// uses RFC3339. Normalize so consumers can parse both.
fn to_iso_utc(value: &str) -> String {
    let bytes = value.as_bytes();
    let structured = value.is_ascii()
        && bytes.len() >= 19
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && (bytes[10] == b' ' || bytes[10] == b'T')
        && bytes[13] == b':'
        && bytes[16] == b':';
    if !structured {
        return value.to_string();
    }
    let tail = &value[19..];
    let tail_ok = tail.is_empty()
        || (tail.starts_with('.') && tail[1..].chars().all(|ch| ch.is_ascii_digit()));
    if tail_ok {
        format!("{}T{}Z", &value[..10], &value[11..])
    } else {
        value.to_string()
    }
}

/// One user message of a stored session, for `rossii e` rollback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionUserMessage {
    /// Goose's `created_timestamp` (the value `conversation/truncate` takes:
    /// it deletes every message with `created_timestamp >= truncateFrom`).
    pub created_timestamp: i64,
    pub text: String,
}

/// Text of a stored message: the `text` blocks of its `content_json` array,
/// joined. Tool results (`toolResponse`) and other block kinds yield `""`.
fn message_text(content_json: &str) -> String {
    let Ok(content) = serde_json::from_str::<Value>(content_json) else {
        return String::new();
    };
    let blocks = match content {
        Value::Array(blocks) => blocks,
        Value::String(text) => return text,
        _ => return String::new(),
    };
    blocks
        .iter()
        .filter_map(|block| match block.get("type").and_then(Value::as_str) {
            Some("text") => block.get("text").and_then(Value::as_str),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("")
}

/// User-visible user messages of a session, oldest first. Turn-context and
/// tool-result rows are `role = 'user'` too but are not something the user
/// typed; they are filtered out by their first block type / `userVisible`.
pub fn list_user_messages(db_path: &Path, session_id: &str) -> Option<Vec<SessionUserMessage>> {
    if !db_path.exists() {
        return None;
    }
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let mut stmt = conn
        .prepare(
            "SELECT content_json, created_timestamp FROM messages
             WHERE session_id = ?1
               AND role = 'user'
               AND COALESCE(json_extract(metadata_json, '$.userVisible'), 1) != 0
             ORDER BY created_timestamp, id",
        )
        .ok()?;
    let rows = stmt
        .query_map(params![session_id], |row| {
            let content: Option<String> = row.get(0)?;
            let timestamp: i64 = row.get(1)?;
            Ok((content.unwrap_or_default(), timestamp))
        })
        .ok()?;
    let mut messages = Vec::new();
    for row in rows {
        let (content, created_timestamp) = row.ok()?;
        // Skip tool results: they carry a `toolResponse` block, not text.
        let parsed: Value = serde_json::from_str(&content).unwrap_or(Value::Null);
        let is_tool_result = parsed
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(|b| b.get("type").and_then(Value::as_str) == Some("toolResponse")));
        if is_tool_result {
            continue;
        }
        let text = message_text(&content);
        if text.trim().is_empty() {
            continue;
        }
        messages.push(SessionUserMessage {
            created_timestamp,
            text,
        });
    }
    Some(messages)
}

/// Tables that carry per-session rows; only the ones present are deleted
/// (goose added `usage_ledger` after the first sessions.db schema).
const SESSION_CHILD_TABLES: [&str; 2] = ["messages", "usage_ledger"];

/// Delete a session (and its child rows) from goose's DB. Port of
/// `deleteSessionById` from `src/sessions.ts`; returns true on success.
pub fn delete_session_by_id(db_path: &Path, session_id: &str) -> bool {
    if !db_path.exists() {
        return false;
    }
    let Ok(mut conn) = Connection::open(db_path) else {
        return false;
    };
    let _ = conn.busy_timeout(std::time::Duration::from_millis(5000));
    let tables: Vec<String> = match conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .and_then(|mut stmt| {
            stmt.query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()
        }) {
        Ok(tables) => tables,
        Err(_) => return false,
    };
    let Ok(tx) = conn.transaction() else {
        return false;
    };
    for table in SESSION_CHILD_TABLES {
        if tables.iter().any(|name| name == table) {
            if tx
                .execute(&format!("DELETE FROM {table} WHERE session_id = ?1"), params![session_id])
                .is_err()
            {
                return false;
            }
        }
    }
    if tx
        .execute("DELETE FROM sessions WHERE id = ?1", params![session_id])
        .is_err()
    {
        return false;
    }
    tx.commit().is_ok()
}

/// List visible sessions (DB first, CLI fallback). Never panics.
pub fn list_sessions() -> Vec<GooseSession> {
    if let Some(path) = default_sessions_db_path() {
        if let Some(sessions) = list_sessions_from_db(&path) {
            return sessions;
        }
    }
    list_sessions_from_cli()
}

fn list_sessions_from_cli() -> Vec<GooseSession> {
    let Ok(output) = Command::new("goose")
        .args(["session", "list", "--format", "json"])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let Some(start) = text.find('[') else {
        return Vec::new();
    };
    let Some(end) = text.rfind(']') else {
        return Vec::new();
    };
    if end < start {
        return Vec::new();
    }
    let parsed: Vec<Value> = match serde_json::from_str(&text[start..=end]) {
        Ok(parsed) => parsed,
        Err(_) => return Vec::new(),
    };
    parsed
        .iter()
        .filter_map(cli_session_from_json)
        .collect()
}

fn cli_session_from_json(value: &Value) -> Option<GooseSession> {
    let string = |key: &str| -> Option<String> {
        value
            .get(key)
            .and_then(Value::as_str)
            .filter(|entry| !entry.is_empty())
            .map(str::to_string)
    };
    let id = string("id")?;
    let name = string("name").unwrap_or_default();
    let working_dir = string("working_dir").unwrap_or_default();
    let session_type = string("session_type");
    let provider_name = string("provider_name");
    let model_name = value
        .get("model_config")
        .and_then(|config| config.get("model_name"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let created_at = string("created_at").unwrap_or_default();
    let updated_at = string("updated_at").unwrap_or_default();
    let message_count = value
        .get("message_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Some(GooseSession {
        id,
        name,
        working_dir,
        session_type,
        provider_name,
        model_name,
        created_at: to_iso_utc(&created_at),
        updated_at: to_iso_utc(&updated_at),
        message_count,
    })
}

// ─── Project dirs ────────────────────────────────────────────────────────────

/// Resolve a path, canonicalizing when it exists.
pub fn normalize_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

fn run_git(cwd: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Strip a trailing `/.worktree/<name>` from a `--show-toplevel` result.
fn main_repo_root(toplevel: &Path) -> PathBuf {
    let root = normalize_path(toplevel);
    let text = root.to_string_lossy();
    let marker = format!("/{WORKTREE_DIR}/");
    match text.find(&marker) {
        Some(index) if index > 0 => PathBuf::from(&text[..index]),
        _ => root,
    }
}

fn git_repo_root(cwd: &Path) -> Option<PathBuf> {
    let top = run_git(cwd, &["rev-parse", "--show-toplevel"])?;
    let trimmed = top.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(main_repo_root(Path::new(trimmed)))
}

fn rossii_worktree_paths(repo_root: &Path) -> Vec<PathBuf> {
    let Some(output) = run_git(repo_root, &["worktree", "list", "--porcelain"]) else {
        return Vec::new();
    };
    let root_worktree = repo_root.join(WORKTREE_DIR);
    let mut paths = Vec::new();
    for entry in output.split("\n\n") {
        if entry.trim().is_empty() {
            continue;
        }
        let mut path = None;
        for line in entry.lines() {
            if let Some(rest) = line.strip_prefix("worktree ") {
                path = Some(normalize_path(Path::new(rest.trim())));
            }
        }
        let Some(path) = path else {
            continue;
        };
        if path == root_worktree || path.starts_with(&root_worktree) {
            paths.push(path);
        }
    }
    paths
}

/// Directories that belong to the current project: `cwd`, the repo root (if
/// inside a git repo) and all rossii-managed worktrees.
pub fn project_session_dirs(cwd: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![normalize_path(cwd)];
    if let Some(root) = git_repo_root(cwd) {
        if !dirs.contains(&root) {
            dirs.push(root.clone());
        }
        for path in rossii_worktree_paths(&root) {
            if !dirs.contains(&path) {
                dirs.push(path);
            }
        }
    }
    dirs
}

/// Does a session's `working_dir` belong to one of `dirs`?
pub fn working_dir_matches(working_dir: &str, dirs: &[PathBuf]) -> bool {
    if working_dir.is_empty() {
        return false;
    }
    let candidate = normalize_path(Path::new(working_dir));
    dirs.iter().any(|dir| *dir == candidate)
}
