//! Tests for goose session listing (`src/sessions.rs`): reads sessions.db
//! read-only, mimics goose's ordering/counting, and resolves project dirs.

use std::path::Path;

use rossii::sessions::{GooseSession, list_sessions_from_db, project_session_dirs, sessions_db_path};

fn create_db(path: &Path) {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch(
        r#"
        CREATE TABLE sessions (
            id TEXT PRIMARY KEY,
            name TEXT,
            description TEXT,
            working_dir TEXT,
            session_type TEXT,
            provider_name TEXT,
            model_config_json TEXT,
            created_at TEXT,
            updated_at TEXT
        );
        CREATE TABLE messages (
            id INTEGER PRIMARY KEY,
            session_id TEXT,
            metadata_json TEXT,
            created_timestamp INTEGER
        );
        INSERT INTO sessions VALUES
          ('user-1', 'User chat', NULL, '/work/a', 'user', 'openai', '{"model_name":"gpt-5"}', '2026-01-01 10:00:00', '2026-01-01 10:00:00'),
          ('acp-2', 'ACP chat', NULL, '/work/a', 'acp', 'anthropic', '{"model_name":"claude"}', '2026-01-02 10:00:00', '2026-01-02 10:00:00'),
          ('desc-3', '', 'From description', '/work/a', 'scheduled', NULL, NULL, '2025-12-01 10:00:00', '2025-12-01 10:00:00'),
          ('hidden-4', 'Hidden', NULL, '/work/a', 'subagent', NULL, NULL, '2026-01-03 10:00:00', '2026-01-03 10:00:00');
        INSERT INTO messages (session_id, metadata_json, created_timestamp) VALUES
          ('user-1', NULL, 1767261600),
          ('user-1', '{"userVisible":false}', 1767261700),
          ('user-1', '{"userVisible":true}', 1767261800),
          ('acp-2', NULL, 1767348000),
          ('desc-3', '{"userVisible":false}', 1767262000);
        "#,
    )
    .unwrap();
}

#[test]
fn sessions_db_path_honours_goose_path_root() {
    assert_eq!(
        sessions_db_path(Path::new("/home/u"), None),
        Path::new("/home/u/.local/share/goose/sessions/sessions.db")
    );
    assert_eq!(
        sessions_db_path(Path::new("/home/u"), Some(Path::new("/goose-root"))),
        Path::new("/goose-root/data/sessions/sessions.db")
    );
}

#[test]
fn lists_visible_sessions_ordered_by_message_time_with_counts() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.db");
    create_db(&db);

    let sessions = list_sessions_from_db(&db).expect("db readable");
    let ids: Vec<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, vec!["acp-2", "desc-3", "user-1"], "{sessions:?}");

    let user = &sessions[2];
    assert_eq!(user.name, "User chat");
    assert_eq!(user.message_count, 2, "userVisible=false excluded");
    assert_eq!(user.provider_name.as_deref(), Some("openai"));
    assert_eq!(user.model_name.as_deref(), Some("gpt-5"));
    assert_eq!(user.session_type.as_deref(), Some("user"));
    assert_eq!(user.created_at, "2026-01-01T10:00:00Z");

    let acp = &sessions[0];
    assert_eq!(acp.session_type.as_deref(), Some("acp"));
    assert_eq!(acp.message_count, 1);

    let desc = &sessions[1];
    assert_eq!(desc.name, "From description");
    assert_eq!(desc.message_count, 0);
}

#[test]
fn missing_database_or_tables_returns_none() {
    let dir = tempfile::tempdir().unwrap();
    assert!(list_sessions_from_db(&dir.path().join("missing.db")).is_none());

    let empty = dir.path().join("empty.db");
    rusqlite::Connection::open(&empty).unwrap();
    assert!(list_sessions_from_db(&empty).is_none());
}

#[test]
fn project_session_dirs_includes_cwd_and_non_repo_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let dirs = project_session_dirs(dir.path());
    assert_eq!(dirs, vec![dir.path().to_path_buf()]);
}

#[test]
fn goose_session_defaults_are_accessible() {
    let session = GooseSession {
        id: "x".into(),
        name: String::new(),
        working_dir: "/w".into(),
        session_type: None,
        provider_name: None,
        model_name: None,
        created_at: String::new(),
        updated_at: String::new(),
        message_count: 0,
    };
    assert_eq!(session.id, "x");
}
