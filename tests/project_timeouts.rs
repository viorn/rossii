//! Unit tests for environment lookup, per-project meta/timeouts and watchdog
//! state resolution (ports of `project.ts`, `timeout-state.ts`, `utils.ts`
//! env helpers).

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use rossii::acp::timeout_state::{build_timeouts, timeout_warnings, TimeoutsState};
use rossii::acp::timeouts::{
    DEFAULT_IDLE_TIMEOUT_MS, DEFAULT_TOOL_TIMEOUT_MS, DEFAULT_TURN_TIMEOUT_MS, TimeoutSource,
};
use rossii::project::{
    ProjectMeta, ProjectTimeouts, TimeoutsPatch, project_key, project_meta_path,
    read_project_meta, read_project_timeouts, resolve_projects_dir, write_project_meta,
    write_project_timeouts,
};
use rossii::rossii_config::SessionSet;
use rossii::util::{Environment, MapEnv};
use tempfile::tempdir;

// ─── util env helpers ───────────────────────────────────────────────────────

#[test]
fn env_prefers_rossii_prefix_and_falls_back_to_legacy() {
    let env = MapEnv::new(&[
        ("ROSSII_ACP_BLOCKS", "live"),
        ("CGOOSE_ACP_BLOCKS", "open"),
        ("CGOOSE_ONLY_LEGACY", "1"),
        ("OTHER", "x"),
    ]);
    assert_eq!(env.get("ACP_BLOCKS").as_deref(), Some("live"));
    assert_eq!(env.get("ONLY_LEGACY").as_deref(), Some("1"));
    assert_eq!(env.get("MISSING"), None);
    assert_eq!(env.var_name("ACP_BLOCKS").as_deref(), Some("ROSSII_ACP_BLOCKS"));
    assert_eq!(
        env.var_name("ONLY_LEGACY").as_deref(),
        Some("CGOOSE_ONLY_LEGACY")
    );
    assert_eq!(env.var_name("MISSING"), None);

    let legacy = MapEnv::new(&[("CGOOSE_ACP_BLOCKS", "open")]);
    assert_eq!(legacy.get("ACP_BLOCKS").as_deref(), Some("open"));
    assert_eq!(
        legacy.var_name("ACP_BLOCKS").as_deref(),
        Some("CGOOSE_ACP_BLOCKS")
    );
}

// ─── timeout-state ──────────────────────────────────────────────────────────

fn set_with_timeouts(idle: Option<u64>, tool: Option<u64>) -> SessionSet {
    SessionSet {
        idle_timeout_ms: idle,
        tool_ms: tool,
        ..Default::default()
    }
}

#[test]
fn build_timeouts_defaults_without_env_project_or_set() {
    let state = build_timeouts(None, &ProjectTimeouts::default(), &MapEnv::new(&[]));
    assert_eq!(state.idle.ms, DEFAULT_IDLE_TIMEOUT_MS);
    assert_eq!(state.idle.source, TimeoutSource::Default);
    assert_eq!(state.tool.ms, DEFAULT_TOOL_TIMEOUT_MS);
    assert_eq!(state.tool.source, TimeoutSource::Default);
    assert_eq!(state.turn.ms, DEFAULT_TURN_TIMEOUT_MS);
    assert_eq!(state.turn.source, TimeoutSource::Default);
}

#[test]
fn build_timeouts_environment_wins_over_project_and_set() {
    let env = MapEnv::new(&[("ROSSII_ACP_IDLE_TIMEOUT_MS", "600000")]);
    let set = set_with_timeouts(Some(3_600_000), None);
    let saved = ProjectTimeouts {
        idle_ms: Some(1_800_000),
        tool_ms: None,
    };
    let state = build_timeouts(Some(&set), &saved, &env);
    assert_eq!(state.idle.ms, 600_000);
    assert_eq!(state.idle.source, TimeoutSource::Env);
    assert_eq!(state.idle.env.as_deref(), Some("ROSSII_ACP_IDLE_TIMEOUT_MS"));
    let overridden = state.idle.overridden.as_ref().unwrap();
    assert_eq!(overridden.ms, 1_800_000);
    assert_eq!(overridden.source, TimeoutSource::Project);
}

#[test]
fn build_timeouts_recognizes_legacy_env_spelling() {
    let env = MapEnv::new(&[("CGOOSE_ACP_TOOL_TIMEOUT_MS", "120000")]);
    let state = build_timeouts(None, &ProjectTimeouts::default(), &env);
    assert_eq!(state.tool.ms, 120_000);
    assert_eq!(state.tool.source, TimeoutSource::Env);
    assert_eq!(state.tool.env.as_deref(), Some("CGOOSE_ACP_TOOL_TIMEOUT_MS"));
}

#[test]
fn build_timeouts_precedence_project_then_set_then_default() {
    let env = MapEnv::new(&[]);
    let set = set_with_timeouts(Some(3_600_000), Some(2_400_000));
    let saved = ProjectTimeouts {
        idle_ms: Some(1_800_000),
        tool_ms: None,
    };
    let state = build_timeouts(Some(&set), &saved, &env);
    assert_eq!(state.idle.ms, 1_800_000);
    assert_eq!(state.idle.source, TimeoutSource::Project);
    assert!(state.idle.overridden.is_none());
    assert_eq!(state.tool.ms, 2_400_000);
    assert_eq!(state.tool.source, TimeoutSource::Set);
}

#[test]
fn build_timeouts_malformed_env_is_reported_and_does_not_win() {
    let env = MapEnv::new(&[("ROSSII_ACP_IDLE_TIMEOUT_MS", "5m")]);
    let saved = ProjectTimeouts {
        idle_ms: Some(1_800_000),
        tool_ms: None,
    };
    let state = build_timeouts(None, &saved, &env);
    assert_eq!(state.idle.ms, 1_800_000);
    assert_eq!(state.idle.source, TimeoutSource::Project);
    let invalid = state.idle.invalid.as_deref().unwrap();
    assert!(invalid.contains("ROSSII_ACP_IDLE_TIMEOUT_MS=\"5m\""), "{invalid}");
    assert!(invalid.contains("ignored"), "{invalid}");
}

#[test]
fn build_timeouts_env_zero_disables_guard() {
    let env = MapEnv::new(&[("ROSSII_ACP_IDLE_TIMEOUT_MS", "0")]);
    let saved = ProjectTimeouts {
        idle_ms: Some(1_800_000),
        tool_ms: None,
    };
    let state = build_timeouts(None, &saved, &env);
    assert_eq!(state.idle.ms, 0);
    assert_eq!(state.idle.source, TimeoutSource::Env);
}

#[test]
fn timeout_warnings_speak_typos_and_env_overrides() {
    let plain = TimeoutsState {
        idle: build_timeouts(None, &ProjectTimeouts::default(), &MapEnv::new(&[])).idle,
        tool: build_timeouts(None, &ProjectTimeouts::default(), &MapEnv::new(&[])).tool,
        turn: build_timeouts(None, &ProjectTimeouts::default(), &MapEnv::new(&[])).turn,
    };
    assert!(timeout_warnings(&plain).is_empty());

    let typo = build_timeouts(
        None,
        &ProjectTimeouts::default(),
        &MapEnv::new(&[("ROSSII_ACP_IDLE_TIMEOUT_MS", "5m")]),
    );
    let warnings = timeout_warnings(&typo);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("not a non-negative number"), "{}", warnings[0]);

    let saved = ProjectTimeouts {
        idle_ms: Some(1_800_000),
        tool_ms: None,
    };
    let shadowed = build_timeouts(
        None,
        &saved,
        &MapEnv::new(&[("ROSSII_ACP_IDLE_TIMEOUT_MS", "600000")]),
    );
    let warnings = timeout_warnings(&shadowed);
    assert_eq!(warnings.len(), 1);
    assert_eq!(
        warnings[0],
        "idle timeout 10m comes from ROSSII_ACP_IDLE_TIMEOUT_MS and overrides /timeout (the project's 30m is ignored)"
    );

    let same = build_timeouts(
        None,
        &saved,
        &MapEnv::new(&[("ROSSII_ACP_IDLE_TIMEOUT_MS", "1800000")]),
    );
    let warnings = timeout_warnings(&same);
    assert_eq!(warnings.len(), 1);
    assert!(!warnings[0].contains("ignored"), "{}", warnings[0]);
}

// ─── project key and dirs ───────────────────────────────────────────────────

#[test]
fn project_key_is_basename_plus_short_sha256() {
    assert_eq!(project_key(Path::new("/tmp/my-project")), "my-project-52089b5d");
}

#[test]
fn project_meta_path_uses_key_json() {
    let path = project_meta_path(Path::new("/projects"), Path::new("/tmp/my-project"));
    assert_eq!(
        path,
        Path::new("/projects/my-project-52089b5d.json")
    );
}

#[test]
fn projects_dir_override_rossii_then_legacy_fallback() {
    let home = tempdir().unwrap();
    let env = MapEnv::new(&[("ROSSII_PROJECTS_DIR", "/custom/projects")]);
    assert_eq!(
        resolve_projects_dir(home.path(), &env),
        Path::new("/custom/projects")
    );

    let empty = MapEnv::new(&[]);
    assert_eq!(
        resolve_projects_dir(home.path(), &empty),
        home.path().join(".config/rossii/projects")
    );

    let legacy = home.path().join(".config/cgoose/projects");
    fs::create_dir_all(&legacy).unwrap();
    assert_eq!(resolve_projects_dir(home.path(), &empty), legacy);

    let current = home.path().join(".config/rossii/projects");
    fs::create_dir_all(&current).unwrap();
    assert_eq!(resolve_projects_dir(home.path(), &empty), current);
}

// ─── project meta read ──────────────────────────────────────────────────────

#[test]
fn read_project_meta_returns_none_for_missing_or_broken_file() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("meta.json");
    assert!(read_project_meta(&path).is_none());
    fs::write(&path, "{not json").unwrap();
    assert!(read_project_meta(&path).is_none());
    fs::write(&path, "null").unwrap();
    assert!(read_project_meta(&path).is_none());
}

#[test]
fn read_project_meta_migrates_old_provider_model_format() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("meta.json");
    fs::write(
        &path,
        r#"{"provider":"openai","model":"gpt-5","recipe":""}"#,
    )
    .unwrap();
    let meta = read_project_meta(&path).unwrap();
    assert_eq!(
        meta.model_history.get("openai").unwrap(),
        &vec!["gpt-5".to_string()]
    );
    assert_eq!(meta.provider_history, vec!["openai".to_string()]);
    assert_eq!(meta.recipe_history, vec!["".to_string()]);
    assert!(meta.set_history.is_empty());
    assert!(meta.worktrees.is_empty());
    assert!(meta.timeouts.is_none());

    fs::write(&path, r#"{"provider":"","model":""}"#).unwrap();
    let meta = read_project_meta(&path).unwrap();
    assert!(meta.model_history.is_empty());
    assert!(meta.provider_history.is_empty());
    assert!(meta.recipe_history.is_empty());
}

#[test]
fn read_project_meta_sanitizes_and_keeps_current_fields() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("meta.json");
    fs::write(
        &path,
        r#"{
            "modelHistory": {"openai": ["gpt-5", "gpt-4"]},
            "providerHistory": ["openai", "", "anthropic"],
            "recipeHistory": ["r1", ""],
            "setHistory": ["", "work"],
            "worktrees": {"s1": "/tmp/wt"},
            "timeouts": {"idleMs": 600000, "toolMs": 1200000}
        }"#,
    )
    .unwrap();
    let meta = read_project_meta(&path).unwrap();
    assert_eq!(
        meta.model_history.get("openai").unwrap(),
        &vec!["gpt-5".to_string(), "gpt-4".to_string()]
    );
    assert_eq!(
        meta.provider_history,
        vec!["openai".to_string(), "anthropic".to_string()]
    );
    assert_eq!(
        meta.recipe_history,
        vec!["r1".to_string(), "".to_string()]
    );
    assert_eq!(
        meta.set_history,
        vec!["".to_string(), "work".to_string()]
    );
    assert_eq!(meta.worktrees.get("s1").map(String::as_str), Some("/tmp/wt"));
    assert_eq!(
        meta.timeouts,
        Some(ProjectTimeouts {
            idle_ms: Some(600_000),
            tool_ms: Some(1_200_000)
        })
    );
}

// ─── project meta write ─────────────────────────────────────────────────────

fn read_json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn write_project_meta_creates_file_with_histories() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("nested/meta.json");
    write_project_meta(&path, "openai", "gpt-5", Some("work"));
    let raw = read_json(&path);
    assert_eq!(raw["modelHistory"]["openai"], serde_json::json!(["gpt-5"]));
    assert_eq!(raw["providerHistory"], serde_json::json!(["openai"]));
    assert_eq!(raw["setHistory"], serde_json::json!(["work"]));
    assert_eq!(raw["worktrees"], serde_json::json!({}));
    assert!(raw.get("timeouts").is_none());
    assert!(fs::read_to_string(&path).unwrap().ends_with('\n'));
}

#[test]
fn write_project_meta_moves_to_front_dedupes_and_caps_history() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("meta.json");
    let existing_models: Vec<String> = (0..10).map(|i| format!("m{i}")).collect();
    let existing_providers: Vec<String> = (0..10).map(|i| format!("p{i}")).collect();
    let existing_sets: Vec<String> = (0..10).map(|i| format!("s{i}")).collect();
    let existing = serde_json::json!({
        "modelHistory": {"openai": existing_models},
        "providerHistory": existing_providers,
        "recipeHistory": ["old"],
        "setHistory": existing_sets,
        "worktrees": {"s1": "/tmp/wt"},
        "timeouts": {"idleMs": 600000}
    });
    fs::write(&path, existing.to_string()).unwrap();

    write_project_meta(&path, "openai", "m5", Some("s3"));
    let raw = read_json(&path);
    let models: Vec<String> =
        serde_json::from_value(raw["modelHistory"]["openai"].clone()).unwrap();
    assert_eq!(models.len(), 10);
    assert_eq!(models[0], "m5");
    assert_eq!(models.iter().filter(|m| *m == "m5").count(), 1);
    let providers: Vec<String> =
        serde_json::from_value(raw["providerHistory"].clone()).unwrap();
    assert_eq!(providers.len(), 10);
    assert_eq!(providers[0], "openai");
    let sets: Vec<String> = serde_json::from_value(raw["setHistory"].clone()).unwrap();
    assert_eq!(sets.len(), 10);
    assert_eq!(sets[0], "s3");
    assert_eq!(raw["worktrees"]["s1"], "/tmp/wt");
    assert_eq!(raw["timeouts"]["idleMs"], 600000);
    assert!(raw.get("recipeHistory").is_none(), "recipe history is dropped");
}

#[test]
fn write_project_meta_without_set_inherits_previous_choice() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("meta.json");
    fs::write(
        &path,
        serde_json::json!({"setHistory": ["work", "other"], "providerHistory": ["", "old"]}).to_string(),
    )
    .unwrap();
    write_project_meta(&path, "openai", "gpt-5", None);
    let raw = read_json(&path);
    assert_eq!(raw["setHistory"], serde_json::json!(["work", "other"]));
    assert_eq!(raw["providerHistory"], serde_json::json!(["openai", "old"]));
}

#[test]
fn write_project_meta_recovers_from_corrupt_file() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("meta.json");
    fs::write(&path, "garbage").unwrap();
    write_project_meta(&path, "p", "m", Some(""));
    let raw = read_json(&path);
    assert_eq!(raw["modelHistory"]["p"], serde_json::json!(["m"]));
    assert_eq!(raw["setHistory"], serde_json::json!([""]));
}

// ─── project timeouts ───────────────────────────────────────────────────────

#[test]
fn read_project_timeouts_missing_or_invalid_values() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("meta.json");
    assert_eq!(read_project_timeouts(&path), ProjectTimeouts::default());

    fs::write(&path, "{broken").unwrap();
    assert_eq!(read_project_timeouts(&path), ProjectTimeouts::default());

    fs::write(
        &path,
        serde_json::json!({"timeouts": {"idleMs": -5, "toolMs": "10m"}}).to_string(),
    )
    .unwrap();
    assert_eq!(read_project_timeouts(&path), ProjectTimeouts::default());

    fs::write(
        &path,
        serde_json::json!({"timeouts": {"idleMs": 0, "toolMs": 900000}}).to_string(),
    )
    .unwrap();
    assert_eq!(
        read_project_timeouts(&path),
        ProjectTimeouts {
            idle_ms: Some(0),
            tool_ms: Some(900_000)
        }
    );
}

#[test]
fn write_project_timeouts_patches_merges_and_cleans_up() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("projects/meta.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, serde_json::json!({"setHistory": ["work"]}).to_string()).unwrap();

    write_project_timeouts(
        &path,
        &TimeoutsPatch {
            idle_ms: Some(Some(1_800_000)),
            tool_ms: None,
        },
    );
    let raw = read_json(&path);
    assert_eq!(raw["timeouts"]["idleMs"], 1_800_000);
    assert_eq!(raw["setHistory"], serde_json::json!(["work"]));

    write_project_timeouts(
        &path,
        &TimeoutsPatch {
            idle_ms: None,
            tool_ms: Some(Some(900_000)),
        },
    );
    let raw = read_json(&path);
    assert_eq!(raw["timeouts"], serde_json::json!({"idleMs": 1_800_000, "toolMs": 900_000}));

    write_project_timeouts(
        &path,
        &TimeoutsPatch {
            idle_ms: Some(None),
            tool_ms: None,
        },
    );
    let raw = read_json(&path);
    assert_eq!(raw["timeouts"], serde_json::json!({"toolMs": 900_000}));

    write_project_timeouts(
        &path,
        &TimeoutsPatch {
            idle_ms: None,
            tool_ms: Some(None),
        },
    );
    let raw = read_json(&path);
    assert!(raw.get("timeouts").is_none(), "empty shell is removed");
    assert_eq!(raw["setHistory"], serde_json::json!(["work"]));
    assert_eq!(read_project_timeouts(&path), ProjectTimeouts::default());
}

#[test]
fn write_project_timeouts_handles_missing_or_corrupt_file() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("new/meta.json");
    write_project_timeouts(
        &path,
        &TimeoutsPatch {
            idle_ms: Some(Some(600_000)),
            tool_ms: None,
        },
    );
    assert_eq!(
        read_project_timeouts(&path),
        ProjectTimeouts {
            idle_ms: Some(600_000),
            tool_ms: None
        }
    );

    fs::write(&path, "not json").unwrap();
    write_project_timeouts(
        &path,
        &TimeoutsPatch {
            idle_ms: None,
            tool_ms: Some(Some(1000)),
        },
    );
    assert_eq!(
        read_project_timeouts(&path),
        ProjectTimeouts {
            idle_ms: None,
            tool_ms: Some(1000)
        }
    );
}

#[test]
fn read_project_meta_migrated_history_matches_written_shape() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("meta.json");
    write_project_meta(&path, "openai", "gpt-5", Some("work"));
    let meta: ProjectMeta = read_project_meta(&path).unwrap();
    assert_eq!(meta.model_history.len(), 1);
    assert_eq!(meta.provider_history, vec!["openai".to_string()]);
    assert_eq!(meta.set_history, vec!["work".to_string()]);
    assert!(meta.recipe_history.is_empty());
    let _: HashMap<String, Vec<String>> = meta.model_history.into_iter().collect();
}
