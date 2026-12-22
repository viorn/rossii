//! Tests for goose provider config reading (`src/provider_config.rs`).

use rossii::provider_config::{
    ProviderInfo, add_model_to_custom_provider_json, current_provider_config,
    get_config_providers, get_custom_provider_models, get_discovered_custom_providers,
    is_model_in_custom_provider_json, model_context_limit,
};
use serde_json::{Value, json};

const CONFIG: &str = "\
GOOSE_TELEMETRY_ENABLED: true
providers:
  custom_localai:
    enabled: true
    model: local-model
  custom_missing:
    enabled: true
    model: ghost
  openai:
    enabled: true
    model: gpt-5
  disabled_provider:
    enabled: false
    model: nope
";

fn setup() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.yaml");
    let custom_dir = dir.path().join("custom_providers");
    std::fs::create_dir_all(&custom_dir).unwrap();
    std::fs::write(&config_path, CONFIG).unwrap();
    (dir, config_path, custom_dir)
}

fn write_provider(custom_dir: &std::path::Path, file: &str, data: Value) {
    std::fs::write(
        custom_dir.join(file),
        serde_json::to_string_pretty(&data).unwrap(),
    )
    .unwrap();
}

#[test]
fn config_providers_are_filtered_enriched_and_discovered() {
    let (_dir, config_path, custom_dir) = setup();
    write_provider(
        &custom_dir,
        "custom_localai.json",
        json!({
            "name": "custom_localai",
            "engine": "openai",
            "base_url": "http://127.0.0.1:9090/v1",
            "api_key_env": "",
            "models": [{"name": "local-model"}]
        }),
    );
    write_provider(
        &custom_dir,
        "custom_extra.json",
        json!({
            "name": "custom_extra",
            "base_url": "https://extra.example/v1",
            "headers": {"Authorization": "Bearer hdr-token"},
            "models": [{"name": "extra-model"}, "string-model"]
        }),
    );

    let providers = get_config_providers(&config_path, &custom_dir);
    let names: Vec<&str> = providers.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, vec!["custom_localai", "openai"], "{providers:?}");

    let localai = providers.iter().find(|p| p.name == "custom_localai").unwrap();
    assert_eq!(localai.http_base_url(), Some("http://127.0.0.1:9090/v1"));
    assert_eq!(localai.auth_token.as_deref(), Some(""));
    assert!(!localai.has_auth_token());

    let openai = providers.iter().find(|p| p.name == "openai").unwrap();
    assert_eq!(openai.http_base_url(), None);

    let discovered = get_discovered_custom_providers(&custom_dir, &providers);
    assert_eq!(discovered.len(), 1, "{discovered:?}");
    let extra = &discovered[0];
    assert_eq!(extra.name, "custom_extra");
    assert_eq!(extra.model, "extra-model");
    assert_eq!(extra.base_url.as_deref(), Some("https://extra.example/v1"));
    assert_eq!(extra.auth_token.as_deref(), Some("hdr-token"));
    assert_eq!(extra.engine.as_deref(), Some("openai"));

    // Discovered providers resolve through current_provider_config too.
    assert_eq!(
        current_provider_config(&config_path, &custom_dir, "custom_extra")
            .map(|p| p.name),
        Some("custom_extra".to_string())
    );
}

#[test]
fn auth_falls_back_to_secret_key_in_json() {
    let (_dir, config_path, custom_dir) = setup();
    write_provider(
        &custom_dir,
        "custom_localai.json",
        json!({
            "name": "custom_localai",
            "base_url": "http://127.0.0.1:9090/v1",
            "secrets": {"api_key": "inline-secret"},
            "models": []
        }),
    );
    let config = current_provider_config(&config_path, &custom_dir, "custom_localai").unwrap();
    assert_eq!(config.auth_token.as_deref(), Some("inline-secret"));
    assert!(config.has_auth_token());
    assert_eq!(config.api_key_env, None);
}

#[test]
fn custom_provider_models_and_add_model_json() {
    let (_dir, _config_path, custom_dir) = setup();
    write_provider(
        &custom_dir,
        "custom_localai.json",
        json!({
            "name": "custom_localai",
            "base_url": "http://127.0.0.1:9090/v1",
            "models": [
                "plain-model",
                {"name": "vision-model", "context_limit": 256000, "supports_vision": true}
            ]
        }),
    );

    let models = get_custom_provider_models(&custom_dir, "custom_localai");
    assert_eq!(models.len(), 2, "{models:?}");
    assert_eq!(models[0].name, "plain-model");
    assert_eq!(models[0].context_limit, None);
    assert!(!models[0].supports_vision);
    assert_eq!(models[1].name, "vision-model");
    assert_eq!(models[1].context_limit, Some(256_000));
    assert!(models[1].supports_vision);

    assert!(is_model_in_custom_provider_json(&custom_dir, "custom_localai", "plain-model"));
    assert!(!is_model_in_custom_provider_json(&custom_dir, "custom_localai", "new-model"));

    assert!(add_model_to_custom_provider_json(
        &custom_dir,
        "custom_localai",
        "new-model",
        Some(32_768),
        Some(true),
        Some(true)
    ));
    // Second add is a no-op, and an existing model is not duplicated either.
    assert!(!add_model_to_custom_provider_json(
        &custom_dir,
        "custom_localai",
        "new-model",
        None,
        None,
        None
    ));
    assert!(!add_model_to_custom_provider_json(
        &custom_dir,
        "custom_localai",
        "plain-model",
        None,
        None,
        None
    ));
    assert!(is_model_in_custom_provider_json(&custom_dir, "custom_localai", "new-model"));

    let stored: Value = serde_json::from_str(
        &std::fs::read_to_string(custom_dir.join("custom_localai.json")).unwrap(),
    )
    .unwrap();
    let added = stored["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "new-model")
        .unwrap();
    assert_eq!(added["context_limit"], json!(32_768));
    assert_eq!(added["supports_vision"], json!(true));
    assert_eq!(added["reasoning"], json!(true));

    // Default context limit is 128k when the API reported none.
    assert!(add_model_to_custom_provider_json(
        &custom_dir,
        "custom_localai",
        "anonymous-limit",
        None,
        None,
        None
    ));
    let stored: Value = serde_json::from_str(
        &std::fs::read_to_string(custom_dir.join("custom_localai.json")).unwrap(),
    )
    .unwrap();
    let added = stored["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "anonymous-limit")
        .unwrap();
    assert_eq!(added["context_limit"], json!(128_000));
    assert!(added.get("supports_vision").is_none());
}

#[test]
fn model_context_limit_reads_provider_json_by_name() {
    let (_dir, _config_path, custom_dir) = setup();
    write_provider(
        &custom_dir,
        "custom_localai.json",
        json!({
            "name": "custom_localai",
            "models": [
                {"name": "small-model", "context_limit": 65536},
                {"name": "plain-model"},
                {"name": "big-model", "context_limit": 262144}
            ]
        }),
    );

    assert_eq!(
        model_context_limit(&custom_dir, "custom_localai", "big-model"),
        Some(262144)
    );
    assert_eq!(
        model_context_limit(&custom_dir, "custom_localai", "small-model"),
        Some(65536)
    );
    assert_eq!(
        model_context_limit(&custom_dir, "custom_localai", "plain-model"),
        None
    );
    assert_eq!(
        model_context_limit(&custom_dir, "custom_localai", "missing-model"),
        None
    );
    assert_eq!(
        model_context_limit(&custom_dir, "custom_absent", "big-model"),
        None
    );
}

#[test]
fn add_model_returns_false_for_missing_file() {
    let (_dir, _config_path, custom_dir) = setup();
    assert!(!add_model_to_custom_provider_json(
        &custom_dir,
        "custom_absent",
        "model",
        None,
        None,
        None
    ));
    let empty: Vec<ProviderInfo> = Vec::new();
    assert!(get_discovered_custom_providers(&custom_dir, &empty).is_empty());
}
