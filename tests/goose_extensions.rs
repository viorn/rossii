//! Tests for goose's `config.yaml` extension discovery and set name
//! resolution (port of `goose-extensions.ts`).

use rossii::goose_extensions::{
    build_extension_args, get_goose_extension, list_goose_extensions, profile_entries,
};

const CONFIG: &str = "\
extensions:
  developer:
    enabled: true
    type: builtin
    name: developer
    display_name: Developer
  computercontroller:
    enabled: true
    type: platform
    name: computercontroller
  fetch:
    enabled: true
    type: stdio
    name: Fetch
    cmd: uvx
    args:
      - mcp-server-fetch
    envs: {}
    timeout: 300
  with_env:
    enabled: true
    type: stdio
    cmd: uvx
    args: [server, --flag]
    envs:
      TOKEN: abc
  remote:
    enabled: true
    type: streamable_http
    name: Remote
    uri: https://mcp.example.com/sse
    timeout: 30
  remote_headers:
    enabled: true
    type: streamable_http
    uri: https://mcp.example.com/headers
    headers:
      Authorization: Bearer x
  disabled:
    enabled: false
    type: stdio
    cmd: nope
  no_cmd:
    enabled: true
    type: stdio
  no_uri:
    enabled: true
    type: streamable_http
  weird:
    enabled: true
    type: something-else
active_provider: custom
providers:
  custom:
    enabled: true
";

fn config_file() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yaml");
    std::fs::write(&path, CONFIG).unwrap();
    (dir, path)
}

#[test]
fn list_extensions_enabled_first_then_alphabetical() {
    let (_dir, path) = config_file();
    let extensions = list_goose_extensions(&path);
    let keys: Vec<&str> = extensions.iter().map(|ext| ext.key.as_str()).collect();
    // Disabled extensions come last, enabled ones are alphabetical by key.
    assert_eq!(
        keys,
        vec![
            "computercontroller",
            "developer",
            "fetch",
            "no_cmd",
            "no_uri",
            "remote",
            "remote_headers",
            "weird",
            "with_env",
            "disabled",
        ]
    );

    let fetch = get_goose_extension(&path, "fetch").unwrap();
    assert_eq!(fetch.name, "Fetch");
    assert_eq!(fetch.ext_type, "stdio");
    assert_eq!(fetch.cmd.as_deref(), Some("uvx"));
    assert_eq!(fetch.args, Some(vec!["mcp-server-fetch".to_string()]));
    assert!(fetch.envs.as_ref().unwrap().is_empty());
    assert_eq!(fetch.timeout, Some(300));

    let with_env = get_goose_extension(&path, "with_env").unwrap();
    assert_eq!(
        with_env.envs.as_ref().unwrap().get("TOKEN").map(String::as_str),
        Some("abc")
    );
    assert!(get_goose_extension(&path, "nope").is_none());

    assert!(list_goose_extensions(&_dir.path().join("missing.yaml")).is_empty());
}

#[test]
fn missing_or_corrupt_config_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yaml");
    std::fs::write(&path, "not: [a valid\n").unwrap();
    assert!(list_goose_extensions(&path).is_empty());
    std::fs::write(&path, "extensions: nope\n").unwrap();
    assert!(list_goose_extensions(&path).is_empty());
}

#[test]
fn build_args_resolves_every_extension_type() {
    let (_dir, path) = config_file();
    let extensions = list_goose_extensions(&path);
    let keys = vec![
        "developer".to_string(),
        "computercontroller".to_string(),
        "fetch".to_string(),
        "with_env".to_string(),
        "remote".to_string(),
        "remote_headers".to_string(),
        "missing".to_string(),
        "no_cmd".to_string(),
        "no_uri".to_string(),
        "weird".to_string(),
    ];
    let args = build_extension_args(&extensions, &keys, &path);
    assert_eq!(
        args.builtins,
        vec!["developer".to_string(), "computercontroller".to_string()]
    );
    assert_eq!(
        args.stdio,
        vec![
            "fetch:uvx mcp-server-fetch".to_string(),
            "with_env:TOKEN=abc uvx server --flag".to_string(),
        ]
    );
    assert_eq!(
        args.http,
        vec![
            "https://mcp.example.com/sse timeout=30".to_string(),
            "https://mcp.example.com/headers".to_string(),
        ]
    );
    assert_eq!(args.warnings.len(), 5, "{:?}", args.warnings);
    assert!(
        args.warnings[0].contains("HTTP headers"),
        "{:?}",
        args.warnings
    );
    assert!(args.warnings[1].contains("\"missing\" not found"), "{:?}", args.warnings);
    assert!(args.warnings[2].contains("\"no_cmd\" has no \"cmd\""), "{:?}", args.warnings);
    assert!(args.warnings[3].contains("\"no_uri\" has no \"uri\""), "{:?}", args.warnings);
    assert!(
        args.warnings[4].contains("unsupported type \"something-else\""),
        "{:?}",
        args.warnings
    );

    let empty = build_extension_args(&extensions, &[], &path);
    assert!(empty.builtins.is_empty() && empty.warnings.is_empty());
}

#[test]
fn profile_entries_keep_enabled_and_typed_fields() {
    let (_dir, path) = config_file();
    let entries = profile_entries(&list_goose_extensions(&path));
    let fetch = entries.iter().find(|entry| entry.key == "fetch").unwrap();
    assert_eq!(fetch.ext_type, "stdio");
    assert!(fetch.enabled);
    assert_eq!(fetch.cmd.as_deref(), Some("uvx"));
    assert_eq!(fetch.args.as_ref().unwrap(), &vec!["mcp-server-fetch".to_string()]);
    // Empty `envs: {}` is not an inline-env extension.
    assert_eq!(fetch.envs.as_ref().map(|envs| envs.len()), Some(0));

    let developer = entries.iter().find(|entry| entry.key == "developer").unwrap();
    assert_eq!(developer.ext_type, "builtin");
    let remote = entries.iter().find(|entry| entry.key == "remote").unwrap();
    assert_eq!(remote.uri.as_deref(), Some("https://mcp.example.com/sse"));
}
