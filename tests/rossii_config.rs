//! Tests for rossii config paths and session-set files (port of
//! `rossii-config.ts`).

use std::collections::BTreeMap;
use std::path::Path;

use rossii::rossii_config::{
    DEFAULT_PROFILE_SENTINEL, RossiiConfig, SessionSet, delete_session_set, get_session_set,
    list_session_sets, read_rossii_config, read_set_file, resolve_config_dir, rossii_paths,
    save_session_set,
};
use rossii::util::MapEnv;

fn set<'a>(sets: &'a BTreeMap<String, SessionSet>, name: &str) -> &'a SessionSet {
    sets.get(name)
        .unwrap_or_else(|| panic!("set {name} missing: {:?}", sets.keys().collect::<Vec<_>>()))
}

#[test]
fn config_dir_prefers_new_path_and_falls_back_to_legacy() {
    let home = tempfile::tempdir().unwrap();
    let env = MapEnv::new(&[]);
    assert_eq!(
        resolve_config_dir(home.path(), &env),
        home.path().join(".config/rossii")
    );

    std::fs::create_dir_all(home.path().join(".config/cgoose")).unwrap();
    assert_eq!(
        resolve_config_dir(home.path(), &env),
        home.path().join(".config/cgoose")
    );

    // An existing current directory wins over the legacy one.
    std::fs::create_dir_all(home.path().join(".config/rossii")).unwrap();
    assert_eq!(
        resolve_config_dir(home.path(), &env),
        home.path().join(".config/rossii")
    );

    let override_dir = tempfile::tempdir().unwrap();
    let env = MapEnv::new(&[("ROSSII_CONFIG_DIR", override_dir.path().to_str().unwrap())]);
    assert_eq!(resolve_config_dir(home.path(), &env), override_dir.path());

    let paths = rossii_paths(home.path(), &env);
    assert_eq!(paths.config_dir, override_dir.path());
    assert_eq!(paths.config_path, override_dir.path().join("config.json"));
    assert_eq!(paths.sets_dir, override_dir.path().join("sets"));
}

#[test]
fn read_config_defaults_and_corrupt_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    assert_eq!(read_rossii_config(&path), RossiiConfig::default());

    std::fs::write(&path, "{not json").unwrap();
    assert_eq!(read_rossii_config(&path), RossiiConfig::default());

    std::fs::write(&path, r#"{"default_mode": "no-worktree"}"#).unwrap();
    assert_eq!(
        read_rossii_config(&path),
        RossiiConfig {
            default_mode: "no-worktree".into()
        }
    );

    std::fs::write(&path, r#"{"default_mode": "worktree"}"#).unwrap();
    assert_eq!(
        read_rossii_config(&path),
        RossiiConfig {
            default_mode: "worktree".into()
        }
    );
}

#[test]
fn yaml_set_uses_the_documented_shape() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.yaml");
    std::fs::write(
        &path,
        "name: main\n\
         title: Main\n\
         builtins:\n\
         \x20 - developer\n\
         \x20 - analyze\n\
         extensions:\n\
         \x20 - fetch\n\
         description: Основной набор\n\
         systemPrompt: |\n\
         \x20 Ты универсальный разработчик.\n\
         \x20 Протоколируй результаты.\n\
         stdioExtensions:\n\
         \x20 - mcpls --trust-project-config\n\
         idleTimeoutMs: 900000\n\
         toolMs: 0\n",
    )
    .unwrap();
    let parsed = read_set_file(&path).unwrap();
    assert_eq!(parsed.name, "main");
    assert_eq!(parsed.title, "Main");
    assert_eq!(parsed.description.as_deref(), Some("Основной набор"));
    assert_eq!(parsed.builtins, vec!["developer", "analyze"]);
    assert_eq!(parsed.extensions, Some(vec!["fetch".to_string()]));
    assert_eq!(
        parsed.system_prompt,
        "Ты универсальный разработчик.\nПротоколируй результаты.\n"
    );
    assert_eq!(
        parsed.stdio_extensions,
        Some(vec!["mcpls --trust-project-config".to_string()])
    );
    assert_eq!(parsed.idle_timeout_ms, Some(900_000));
    assert_eq!(parsed.tool_ms, Some(0));
}

#[test]
fn yaml_set_falls_back_to_the_file_name_and_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let yaml = dir.path().join("work.yml");
    std::fs::write(
        &yaml,
        "title: Work\n\
         system_prompt: Be precise.\n\
         builtin_extensions: [developer]\n\
         goose_extensions:\n\
         \x20 - fetch\n\
         stdio_extensions: [uvx server]\n\
         idle_timeout_ms: 60\n\
         tool_ms: -3\n",
    )
    .unwrap();
    let parsed = read_set_file(&yaml).unwrap();
    assert_eq!(parsed.name, "work");
    assert_eq!(parsed.title, "Work");
    assert_eq!(parsed.system_prompt, "Be precise.");
    assert_eq!(parsed.builtins, vec!["developer"]);
    assert_eq!(parsed.extensions, Some(vec!["fetch".to_string()]));
    assert_eq!(parsed.stdio_extensions, Some(vec!["uvx server".to_string()]));
    assert_eq!(parsed.idle_timeout_ms, Some(60));
    assert_eq!(parsed.tool_ms, None, "negative ms is ignored");

    // A JSON set is still readable (legacy format).
    let json_path = dir.path().join("legacy.json");
    std::fs::write(
        &json_path,
        r#"{"title":"Legacy","systemPrompt":"Hi","builtins":["analyze"]}"#,
    )
    .unwrap();
    let parsed = read_set_file(&json_path).unwrap();
    assert_eq!(parsed.name, "legacy");
    assert_eq!(parsed.title, "Legacy");
    assert_eq!(parsed.system_prompt, "Hi");
}

#[test]
fn list_session_sets_skips_broken_and_unknown_files() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("one.yaml"), "title: One\n").unwrap();
    std::fs::write(dir.path().join("two.yml"), "name: two\ntitle: Two\n").unwrap();
    std::fs::write(dir.path().join("three.json"), r#"{"name":"three","title":"Three"}"#).unwrap();
    std::fs::write(dir.path().join("broken.yaml"), "title: [oops\n").unwrap();
    std::fs::write(dir.path().join("notes.md"), "not a set\n").unwrap();

    let sets = list_session_sets(dir.path());
    assert_eq!(sets.len(), 3);
    assert_eq!(set(&sets, "one").title, "One");
    assert_eq!(set(&sets, "two").title, "Two");
    assert_eq!(set(&sets, "three").title, "Three");

    assert!(list_session_sets(&dir.path().join("missing")).is_empty());
}

#[test]
fn yaml_wins_over_json_for_the_same_set_name() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("main.json"), r#"{"name":"main","title":"From JSON"}"#).unwrap();
    std::fs::write(dir.path().join("main.yml"), "name: main\ntitle: From YML\n").unwrap();
    std::fs::write(dir.path().join("main.yaml"), "name: main\ntitle: From YAML\n").unwrap();

    let sets = list_session_sets(dir.path());
    assert_eq!(set(&sets, "main").title, "From YAML");
    assert_eq!(get_session_set(dir.path(), "main").unwrap().title, "From YAML");
    assert_eq!(get_session_set(dir.path(), "main").unwrap().name, "main");
    assert!(get_session_set(dir.path(), "nope").is_none());
}

#[test]
fn save_and_delete_round_trip_as_yaml() {
    let dir = tempfile::tempdir().unwrap();
    let set = SessionSet {
        name: "dev".into(),
        title: "Dev".into(),
        description: Some("Desk".into()),
        system_prompt: "Prompt\nline".into(),
        builtins: vec!["developer".into()],
        extensions: Some(vec!["fetch".into()]),
        stdio_extensions: Some(vec!["uvx server".into()]),
        idle_timeout_ms: Some(1000),
        tool_ms: Some(0),
    };
    save_session_set(dir.path(), &set);
    let path = dir.path().join("dev.yaml");
    assert!(path.exists());
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(raw.contains("builtins:"), "{raw}");
    assert!(!raw.contains("null"), "no empty optional keys: {raw}");
    assert_eq!(read_set_file(&path).unwrap(), set);

    assert!(delete_session_set(dir.path(), "dev"));
    assert!(!path.exists());
    assert!(!delete_session_set(dir.path(), "dev"));
}

#[test]
fn default_profile_sentinel_matches_the_original() {
    assert_eq!(DEFAULT_PROFILE_SENTINEL, "__default__");
    assert!(Path::new("/tmp").is_absolute());
}
