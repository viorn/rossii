//! Tests for the `/timeout` command (port of `runTimeoutCommand`,
//! `printTimeouts`, `changeTimeout` from `chat-config.ts`).

use rossii::acp::timeout_command::run_timeout_command;
use rossii::project::{TimeoutsPatch, read_project_timeouts, write_project_timeouts};
use rossii::util::MapEnv;

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn empty_env() -> MapEnv {
    MapEnv::new(&[])
}

#[test]
fn show_prints_three_layers_and_hint() {
    let dir = tempfile::tempdir().unwrap();
    let meta = dir.path().join("meta.json");
    let notices = run_timeout_command(&[], &meta, &empty_env(), None);
    assert_eq!(notices.len(), 4, "{notices:?}");
    assert_eq!(notices[0], "idle     5m (default)");
    assert_eq!(notices[1], "tool     30m (default)");
    assert_eq!(notices[2], "hard cap 4h (default)");
    assert!(notices[3].contains("/timeout 30m"), "{notices:?}");
}

#[test]
fn set_idle_saves_project_value_and_reports_origin() {
    let dir = tempfile::tempdir().unwrap();
    let meta = dir.path().join("meta.json");
    let notices = run_timeout_command(&args(&["30m"]), &meta, &empty_env(), None);
    assert_eq!(
        notices,
        vec!["⚙ idle timeout → 30m (saved for this project)"]
    );
    let saved = read_project_timeouts(&meta);
    assert_eq!(saved.idle_ms, Some(1_800_000));
    assert_eq!(saved.tool_ms, None);

    let show = run_timeout_command(&[], &meta, &empty_env(), None);
    assert_eq!(show[0], "idle     30m (project)");

    let reset = run_timeout_command(&args(&["reset", "idle"]), &meta, &empty_env(), None);
    assert_eq!(
        reset,
        vec!["⚙ idle timeout → 5m (default) — project value cleared"]
    );
    assert_eq!(read_project_timeouts(&meta).idle_ms, None);
}

#[test]
fn tool_and_off_targets_tool_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let meta = dir.path().join("meta.json");
    let notices = run_timeout_command(&args(&["tool", "off"]), &meta, &empty_env(), None);
    assert_eq!(
        notices,
        vec!["⚙ tool timeout → off (saved for this project)"]
    );
    assert_eq!(read_project_timeouts(&meta).tool_ms, Some(0));
}

#[test]
fn reset_both_clears_idle_and_tool() {
    let dir = tempfile::tempdir().unwrap();
    let meta = dir.path().join("meta.json");
    write_project_timeouts(
        &meta,
        &TimeoutsPatch {
            idle_ms: Some(Some(60_000)),
            tool_ms: Some(Some(120_000)),
        },
    );
    let notices = run_timeout_command(&args(&["reset"]), &meta, &empty_env(), None);
    assert_eq!(notices.len(), 2, "{notices:?}");
    assert!(notices[0].starts_with("⚙ idle timeout → 5m (default)"));
    assert!(notices[1].starts_with("⚙ tool timeout → 30m (default)"));
    let saved = read_project_timeouts(&meta);
    assert_eq!(saved.idle_ms, None);
    assert_eq!(saved.tool_ms, None);
}

#[test]
fn env_override_wins_and_is_explained() {
    let dir = tempfile::tempdir().unwrap();
    let meta = dir.path().join("meta.json");
    let env = MapEnv::new(&[("ROSSII_ACP_IDLE_TIMEOUT_MS", "600000")]);
    let notices = run_timeout_command(&args(&["30m"]), &meta, &env, None);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices[0].starts_with("⚠ idle timeout stays 10m — ROSSII_ACP_IDLE_TIMEOUT_MS overrides /timeout"),
        "{}",
        notices[0]
    );
    assert!(notices[0].contains("saved 30m for this project"));
    assert!(notices[0].contains("applies once the variable is unset"));
    // Still saved for the project.
    assert_eq!(read_project_timeouts(&meta).idle_ms, Some(1_800_000));
}

#[test]
fn parse_error_becomes_warning_notice() {
    let dir = tempfile::tempdir().unwrap();
    let meta = dir.path().join("meta.json");
    let notices = run_timeout_command(&args(&["nonsense"]), &meta, &empty_env(), None);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].starts_with("⚠ "), "{notices:?}");
}
