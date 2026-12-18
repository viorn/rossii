//! Tests for extensions parsing, session config application and goose custom
//! requests (ports of `acp-extensions-test.ts`, `acp-session-config-test.ts`).

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use rossii::acp::client::{AcpClient, AcpError, RequestClient};
use rossii::acp::custom::{
    GooseMethods, SystemPromptOptions, add_session_extension, list_session_extensions,
    remove_session_extension, rename_session, set_session_system_prompt, steer_session,
    truncate_session_conversation,
};
use rossii::acp::extensions::{
    build_mcp_servers, command_to_name, diff_extensions, extension_name, http_to_name,
    listed_extension_key, listed_extension_name, parse_http_spec, parse_stdio_spec,
    plan_goose_extensions, plan_profile_extensions, split_name_prefix, GooseExtensionSpecs,
    ProfileExtensionEntry,
};
use rossii::acp::session_config::{
    apply_session_config, option_value, plan_session_config, SessionConfig, SessionConfigStep,
};
use serde_json::{Value, json};

// ─── Extensions ─────────────────────────────────────────────────────────────

#[test]
fn command_to_name_basename() {
    assert_eq!(command_to_name("/usr/bin/python3"), "python3");
    assert_eq!(command_to_name("npx"), "npx");
}

#[test]
fn split_name_prefix_variants() {
    assert_eq!(
        split_name_prefix("fetch:uvx mcp-server-fetch"),
        (Some("fetch".into()), "uvx mcp-server-fetch".into())
    );
    assert_eq!(
        split_name_prefix("npx -y @scope/server"),
        (None, "npx -y @scope/server".into())
    );
    assert_eq!(
        split_name_prefix("uvx server --url https://example.com/sse"),
        (None, "uvx server --url https://example.com/sse".into())
    );
    // Windows drive path is not a name.
    assert_eq!(
        split_name_prefix("C:\\tools\\server.exe --stdio"),
        (None, "C:\\tools\\server.exe --stdio".into())
    );
}

#[test]
fn parse_stdio_spec_cases() {
    let server = parse_stdio_spec("mcpls --trust-project-config").unwrap();
    assert_eq!(server.name, "mcpls");
    assert_eq!(server.command, "mcpls");
    assert_eq!(server.args, vec!["--trust-project-config".to_string()]);
    assert!(server.env.is_empty());

    let server =
        parse_stdio_spec("fetch:UV=1 uvx mcp-server-fetch --url https://example.com/sse").unwrap();
    assert_eq!(server.name, "fetch");
    assert_eq!(server.command, "uvx");
    assert_eq!(
        server.args,
        vec![
            "mcp-server-fetch".to_string(),
            "--url".to_string(),
            "https://example.com/sse".to_string()
        ]
    );
    assert_eq!(server.env.len(), 1);
    assert_eq!(server.env[0].name, "UV");
    assert_eq!(server.env[0].value, "1");

    let server = parse_stdio_spec("uvx mcp-server-fetch --url https://example.com/sse").unwrap();
    assert_eq!(server.name, "uvx");
    assert_eq!(server.command, "uvx");

    let server = parse_stdio_spec("/opt/tools/server --stdio").unwrap();
    assert_eq!(server.name, "server");
    assert_eq!(server.command, "/opt/tools/server");

    assert!(parse_stdio_spec("").is_none());
    assert!(parse_stdio_spec("   ").is_none());
    assert!(parse_stdio_spec("only-env:ENV=1").is_none());
}

#[test]
fn http_names_and_specs() {
    assert_eq!(http_to_name("https://mcp.example.com/sse"), "mcp.example.com-sse");
    assert_eq!(http_to_name("https://example.com"), "example.com");

    let server = parse_http_spec("https://mcp.example.com/sse timeout=30").unwrap();
    assert_eq!(server.name, "mcp.example.com-sse");
    assert_eq!(server.url, "https://mcp.example.com/sse");
}

#[test]
fn build_mcp_servers_dedupes_names() {
    let servers = build_mcp_servers(
        &["npx -y server-a".into(), "npx -y server-b".into()],
        &[],
    );
    assert_eq!(servers.len(), 2);
    assert_eq!(servers[0].name(), "npx");
    assert_eq!(servers[1].name(), "npx-2");

    let servers = build_mcp_servers(
        &[],
        &[
            "https://a.example.com/mcp".into(),
            "https://b.example.com/mcp".into(),
        ],
    );
    assert_eq!(servers.len(), 2);
    assert_ne!(servers[0].name(), servers[1].name());

    let servers = build_mcp_servers(
        &["server:cmd".into()],
        &["https://example.com/server".into()],
    );
    assert_eq!(servers.len(), 2);
    assert_ne!(servers[0].name(), servers[1].name());

    assert!(build_mcp_servers(&[], &[]).is_empty());
}

#[test]
fn plan_goose_extensions_empty_means_no_profile() {
    let plan = plan_goose_extensions(GooseExtensionSpecs::default());
    assert!(plan.extensions.is_empty());
    assert!(plan.unsupported.is_empty());
}

#[test]
fn plan_goose_extensions_builtins_and_mcp() {
    let plan = plan_goose_extensions(GooseExtensionSpecs {
        builtins: vec!["developer".into(), "analyze".into()],
        ..Default::default()
    });
    assert_eq!(
        plan.extensions,
        vec![
            json!({"type": "builtin", "name": "developer"}),
            json!({"type": "builtin", "name": "analyze"}),
        ]
    );

    let plan = plan_goose_extensions(GooseExtensionSpecs {
        builtins: vec!["developer".into()],
        stdio: vec!["fetch:uvx mcp-server-fetch".into()],
        http: vec!["https://mcp.example.com/sse".into()],
    });
    let names: Vec<String> = plan.extensions.iter().map(extension_name).collect();
    assert_eq!(names, vec!["developer", "fetch", "mcp.example.com-sse"]);
    assert_eq!(plan.extensions[1]["type"], "mcp");
    assert_eq!(plan.extensions[1]["server"]["command"], "uvx");
    assert_eq!(plan.extensions[1]["server"]["env"], json!([]));
}

#[test]
fn plan_goose_extensions_inline_env_is_unsupported() {
    let plan = plan_goose_extensions(GooseExtensionSpecs {
        builtins: vec!["developer".into()],
        stdio: vec!["fetch:GITHUB_TOKEN=t0ken uvx mcp-server-fetch".into()],
        ..Default::default()
    });
    assert_eq!(
        plan.extensions,
        vec![json!({"type": "builtin", "name": "developer"})]
    );
    assert_eq!(plan.unsupported.len(), 1);
    assert!(plan.unsupported[0].contains("GITHUB_TOKEN"));
}

#[test]
fn plan_goose_extensions_duplicate_names_collapsed() {
    let plan = plan_goose_extensions(GooseExtensionSpecs {
        builtins: vec!["npx".into()],
        stdio: vec!["npx -y server-a".into(), "npx -y server-b".into()],
        ..Default::default()
    });
    let names: Vec<String> = plan.extensions.iter().map(extension_name).collect();
    assert_eq!(names, vec!["npx", "npx-2", "npx-3"]);
}

#[test]
fn listed_extension_names_across_versions() {
    assert_eq!(
        listed_extension_name(&json!({"extensionKey": "todo", "extension": {"name": "todo"}})),
        Some("todo".into())
    );
    assert_eq!(
        listed_extension_name(&json!({"extension": {"name": "analyze"}})),
        Some("analyze".into())
    );
    assert_eq!(
        listed_extension_name(&json!({"extension": {"server": {"name": "fetch"}}})),
        Some("fetch".into())
    );
    assert_eq!(
        listed_extension_name(&json!({"name": "legacy"})),
        Some("legacy".into())
    );
    assert_eq!(listed_extension_name(&json!({})), None);
    assert_eq!(
        listed_extension_key(&json!({"extensionKey": "extensionmanager", "extension": {"name": "Extension Manager"}})),
        Some("extensionmanager".into())
    );
    assert_eq!(listed_extension_key(&json!({"name": "legacy"})), Some("legacy".into()));
}

#[test]
fn diff_extensions_add_remove() {
    let expected = vec![
        json!({"type": "builtin", "name": "developer"}),
        json!({"type": "builtin", "name": "analyze"}),
        json!({"type": "mcp", "server": {"type": "stdio", "name": "fetch"}}),
    ];
    let actual = vec![
        json!({"extensionKey": "developer", "extension": {"type": "platform", "name": "developer"}}),
        json!({"extensionKey": "todo", "extension": {"type": "platform", "name": "todo"}}),
    ];
    let diff = diff_extensions(&expected, &actual);
    let add_names: Vec<String> = diff.add.iter().map(extension_name).collect();
    assert_eq!(add_names, vec!["analyze", "fetch"]);
    assert_eq!(diff.remove.len(), 1);
    assert_eq!(diff.remove[0].name, "todo");
    assert_eq!(diff.remove[0].key, "todo");

    let diff = diff_extensions(
        &[json!({"type": "builtin", "name": "developer"})],
        &[json!({"extensionKey": "developer"})],
    );
    assert!(diff.add.is_empty());
    assert!(diff.remove.is_empty());

    let diff = diff_extensions(
        &[json!({"type": "platform", "name": "Extension Manager"})],
        &[
            json!({"extensionKey": "extensionmanager", "extension": {"type": "platform", "name": "Extension Manager"}}),
            json!({"extensionKey": "tom", "extension": {"type": "platform", "name": "tom"}}),
        ],
    );
    assert!(diff.add.is_empty());
    assert_eq!(diff.remove.len(), 1);
    assert_eq!(diff.remove[0].name, "tom");
    assert_eq!(diff.remove[0].key, "tom");
}

fn entry(key: &str, name: &str, ext_type: &str, enabled: bool) -> ProfileExtensionEntry {
    ProfileExtensionEntry {
        key: key.into(),
        name: name.into(),
        ext_type: ext_type.into(),
        enabled,
        ..Default::default()
    }
}

#[test]
fn plan_profile_extensions_rebuilds_config_yaml() {
    let mut fetch = entry("fetch", "fetch", "streamable_http", true);
    fetch.uri = Some("https://x/mcp".into());
    let mut mcpls = entry("mcpls", "mcpls", "stdio", true);
    mcpls.cmd = Some("mcpls".into());
    mcpls.args = Some(vec!["--stdio".into()]);

    let plan = plan_profile_extensions(&[
        entry("extensionmanager", "Extension Manager", "platform", true),
        entry("developer", "developer", "platform", true),
        entry("summarize", "summarize", "platform", false),
        fetch,
        mcpls,
    ]);

    let labels: Vec<String> = plan
        .extensions
        .iter()
        .map(|ext| {
            format!(
                "{}:{}",
                ext["type"].as_str().unwrap(),
                extension_name(ext)
            )
        })
        .collect();
    assert_eq!(
        labels,
        vec![
            "platform:Extension Manager",
            "platform:developer",
            "mcp:fetch",
            "mcp:mcpls"
        ]
    );
    assert_eq!(plan.extensions[2]["server"]["type"], "http");
    assert_eq!(plan.extensions[2]["server"]["url"], "https://x/mcp");
    assert_eq!(
        plan.extensions[2]["server"]["headers"],
        json!([]),
        "empty headers array"
    );
    assert_eq!(plan.extensions[3]["server"]["type"], "stdio");
    assert_eq!(plan.extensions[3]["server"]["command"], "mcpls");
    assert_eq!(plan.extensions[3]["server"]["args"], json!(["--stdio"]));
    assert!(plan.unsupported.is_empty());
}

#[test]
fn plan_profile_extensions_reports_unsupported_by_name() {
    let mut envs = BTreeMap::new();
    envs.insert("DSN".to_string(), "x".to_string());
    let mut dbenv = entry("dbenv", "Database (env)", "stdio", true);
    dbenv.cmd = Some("db".into());
    dbenv.envs = Some(envs);

    let plan = plan_profile_extensions(&[
        dbenv,
        entry("broken", "broken", "stdio", true),
        entry("weird", "weird", "magic", true),
        {
            let mut off = entry("off", "off", "stdio", false);
            off.cmd = Some("nope".into());
            off
        },
    ]);
    assert!(plan.extensions.is_empty());
    let names: Vec<String> = plan.unsupported.iter().map(|u| u.name.clone()).collect();
    assert_eq!(names, vec!["Database (env)", "broken", "weird"]);
    assert_eq!(plan.unsupported[0].reason, "inline env values");
    assert_eq!(plan.unsupported[1].reason, "no \"cmd\"");
    assert_eq!(plan.unsupported[2].reason, "unsupported type \"magic\"");
}

#[test]
fn plan_profile_extensions_empty_profile() {
    let plan = plan_profile_extensions(&[]);
    assert!(plan.extensions.is_empty());
    assert!(plan.unsupported.is_empty());
}

// ─── Mock ACP requester ─────────────────────────────────────────────────────

type Responder = Box<dyn Fn(&str, &Value) -> Result<Value, AcpError> + Send + Sync>;

struct MockClient {
    calls: Mutex<Vec<(String, Value)>>,
    responder: Responder,
}

impl MockClient {
    fn new<F>(responder: F) -> Self
    where
        F: Fn(&str, &Value) -> Result<Value, AcpError> + Send + Sync + 'static,
    {
        Self {
            calls: Mutex::new(Vec::new()),
            responder: Box::new(responder),
        }
    }

    fn calls(&self) -> Vec<(String, Value)> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl RequestClient for MockClient {
    async fn request(
        &self,
        method: &str,
        params: Value,
        _timeout: Option<Duration>,
    ) -> Result<Value, AcpError> {
        self.calls.lock().unwrap().push((method.to_string(), params.clone()));
        (self.responder)(method, &params)
    }
}

// ─── Session config ─────────────────────────────────────────────────────────

fn cfg(provider: Option<&str>, model: Option<&str>, effort: Option<&str>) -> SessionConfig {
    SessionConfig {
        provider: provider.map(str::to_string),
        model: model.map(str::to_string),
        thinking_effort: effort.map(str::to_string),
    }
}

fn step(id: &str, value: &str) -> SessionConfigStep {
    SessionConfigStep {
        config_id: id.into(),
        value: value.into(),
    }
}

#[test]
fn plan_session_config_ordering_and_idempotence() {
    assert!(plan_session_config(&cfg(Some("p"), Some("m"), None), &cfg(Some("p"), Some("m"), None)).is_empty());

    assert_eq!(
        plan_session_config(&cfg(Some("new"), Some("m"), None), &cfg(Some("old"), Some("m"), None)),
        vec![step("provider", "new"), step("model", "m")]
    );

    assert_eq!(
        plan_session_config(&cfg(Some("p"), Some("new-model"), None), &cfg(Some("p"), Some("old-model"), None)),
        vec![step("model", "new-model")]
    );

    assert_eq!(
        plan_session_config(&cfg(Some("p"), Some("m"), None), &cfg(None, None, None)),
        vec![step("provider", "p"), step("model", "m")]
    );

    assert!(plan_session_config(&cfg(None, None, None), &cfg(Some("p"), Some("m"), None)).is_empty());

    assert_eq!(
        plan_session_config(&cfg(None, None, Some("high")), &cfg(None, None, Some("low"))),
        vec![step("thinking_effort", "high")]
    );
    assert!(plan_session_config(&cfg(None, None, Some("high")), &cfg(None, None, Some("high"))).is_empty());
    assert_eq!(
        plan_session_config(&cfg(Some("new"), None, Some("same")), &cfg(Some("old"), None, Some("same"))),
        vec![step("provider", "new")]
    );
    assert_eq!(
        plan_session_config(
            &cfg(Some("new"), Some("m"), Some("high")),
            &cfg(Some("old"), Some("m"), Some("low"))
        ),
        vec![
            step("provider", "new"),
            step("model", "m"),
            step("thinking_effort", "high")
        ]
    );
}

#[test]
fn option_value_reads_current_value() {
    let options = json!([
        {"id": "provider", "currentValue": "custom_kodik"},
        {"id": "model", "currentValue": "qwen/qwen3.6-flash"}
    ]);
    assert_eq!(
        option_value(&options, "model"),
        Some("qwen/qwen3.6-flash".into())
    );
    assert_eq!(option_value(&options, "nope"), None);
    assert_eq!(option_value(&Value::Null, "model"), None);
}

#[tokio::test]
async fn apply_session_config_wire_shape_and_order() {
    let mock = MockClient::new(|_, params| {
        Ok(json!({
            "configOptions": [{"id": params["configId"], "currentValue": params["value"]}]
        }))
    });
    let outcome = apply_session_config(
        &mock,
        "sid",
        &cfg(Some("custom_kodik"), Some("qwen/qwen3.6-flash"), None),
        &cfg(Some("custom_openintegration"), Some("deepseek/deepseek-v4-flash"), None),
    )
    .await;

    let calls = mock.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, "session/set_config_option");
    assert_eq!(calls[1].0, "session/set_config_option");
    assert_eq!(
        calls[0].1,
        json!({"sessionId": "sid", "configId": "provider", "value": "custom_kodik"})
    );
    assert_eq!(
        calls[1].1,
        json!({"sessionId": "sid", "configId": "model", "value": "qwen/qwen3.6-flash"})
    );
    assert_eq!(
        outcome.applied,
        vec![step("provider", "custom_kodik"), step("model", "qwen/qwen3.6-flash")]
    );
    assert_eq!(outcome.warning, None);
    assert_eq!(outcome.provider.as_deref(), Some("custom_kodik"));
    assert_eq!(outcome.model.as_deref(), Some("qwen/qwen3.6-flash"));
}

#[tokio::test]
async fn apply_session_config_unchanged_sends_nothing() {
    let mock = MockClient::new(|_, _| Ok(json!({"configOptions": []})));
    let outcome = apply_session_config(
        &mock,
        "sid",
        &cfg(Some("p"), Some("m"), None),
        &cfg(Some("p"), Some("m"), None),
    )
    .await;
    assert!(mock.calls().is_empty());
    assert!(outcome.applied.is_empty());
    assert_eq!(outcome.warning, None);
}

#[tokio::test]
async fn apply_session_config_unsupported_degrades_to_warning() {
    let mock = MockClient::new(|_, _| {
        Err(AcpError::Rpc {
            code: -32602,
            message: "\"Unsupported config option: model\"".into(),
            data: None,
        })
    });
    let outcome = apply_session_config(&mock, "sid", &cfg(None, Some("m"), None), &cfg(None, None, None)).await;
    assert_eq!(mock.calls().len(), 1);
    let warning = outcome.warning.expect("warning");
    assert!(warning.contains("Unsupported config option"), "{warning}");
    assert!(warning.contains("set_config_option"), "{warning}");
    assert!(outcome.applied.is_empty());
}

#[tokio::test]
async fn apply_session_config_second_step_failure_keeps_first() {
    let mock = MockClient::new(|_, params| {
        if params["configId"] == "model" {
            Err(AcpError::Rpc {
                code: -32601,
                message: "Method not found".into(),
                data: None,
            })
        } else {
            Ok(json!({"configOptions": [{"id": "provider", "currentValue": "new"}]}))
        }
    });
    let outcome = apply_session_config(
        &mock,
        "sid",
        &cfg(Some("new"), Some("m"), None),
        &cfg(Some("old"), None, None),
    )
    .await;
    let ids: Vec<String> = mock.calls().into_iter().map(|(_, p)| p["configId"].as_str().unwrap().to_string()).collect();
    assert_eq!(ids, vec!["provider", "model"]);
    assert_eq!(outcome.applied, vec![step("provider", "new")]);
    assert_eq!(outcome.provider.as_deref(), Some("new"));
    assert!(outcome.warning.unwrap().contains("model"));
}

#[tokio::test]
async fn apply_session_config_reports_silent_mismatch() {
    let mock = MockClient::new(|_, _| {
        Ok(json!({
            "configOptions": [{"id": "model", "currentValue": "deepseek/deepseek-v4-flash"}]
        }))
    });
    let outcome = apply_session_config(
        &mock,
        "sid",
        &cfg(None, Some("qwen/qwen3.6-flash"), None),
        &cfg(None, Some("old"), None),
    )
    .await;
    let warning = outcome.warning.expect("warning");
    assert!(warning.contains("deepseek/deepseek-v4-flash"), "{warning}");
    assert!(warning.contains("qwen/qwen3.6-flash"), "{warning}");
}

#[tokio::test]
async fn apply_session_config_without_config_options_trusts_request() {
    let mock = MockClient::new(|_, _| Ok(json!({})));
    let outcome = apply_session_config(
        &mock,
        "sid",
        &cfg(Some("p"), Some("m"), None),
        &cfg(None, None, None),
    )
    .await;
    assert_eq!(outcome.warning, None);
    assert_eq!(outcome.provider.as_deref(), Some("p"));
    assert_eq!(outcome.model.as_deref(), Some("m"));
}

// ─── Goose custom requests ──────────────────────────────────────────────────

#[tokio::test]
async fn custom_methods_and_params() {
    assert_eq!(
        GooseMethods::SET_SYSTEM_PROMPT,
        "_goose/unstable/session/system-prompt/set"
    );
    let mock = MockClient::new(|method, _params| {
        if method == "_goose/unstable/session/extensions/list" {
            Ok(json!({"extensions": [{"name": "developer"}]}))
        } else if method == "_goose/unstable/session/steer" {
            Ok(json!({"runId": "run_1", "messageId": "steer_1"}))
        } else {
            Ok(json!({}))
        }
    });

    set_session_system_prompt(
        &mock,
        "s1",
        SystemPromptOptions {
            mode: None,
            key: Some("rossii".into()),
            text: "prompt".into(),
        },
    )
    .await
    .unwrap();
    add_session_extension(&mock, "s1", &json!({"type": "builtin", "name": "developer"}))
        .await
        .unwrap();
    let exts = list_session_extensions(&mock, "s1").await.unwrap();
    let steer = steer_session(&mock, "s1", "more context", "run_1").await.unwrap();
    rename_session(&mock, "s1", "title").await.unwrap();
    truncate_session_conversation(&mock, "s1", 3).await.unwrap();

    let calls: Vec<(String, Value)> = mock.calls();
    assert_eq!(
        calls[0],
        (
            "_goose/unstable/session/system-prompt/set".to_string(),
            json!({"sessionId": "s1", "mode": "append", "key": "rossii", "text": "prompt"})
        )
    );
    assert_eq!(
        calls[1],
        (
            "_goose/unstable/session/extensions/add".to_string(),
            json!({"sessionId": "s1", "extension": {"type": "builtin", "name": "developer"}})
        )
    );
    assert_eq!(
        calls[2],
        (
            "_goose/unstable/session/extensions/list".to_string(),
            json!({"sessionId": "s1"})
        )
    );
    assert_eq!(exts, vec![json!({"name": "developer"})]);
    assert_eq!(
        calls[3],
        (
            "_goose/unstable/session/steer".to_string(),
            json!({
                "sessionId": "s1",
                "prompt": [{"type": "text", "text": "more context"}],
                "expectedRunId": "run_1"
            })
        )
    );
    assert_eq!(steer["messageId"], "steer_1");
    assert_eq!(
        calls[4],
        (
            "_goose/unstable/session/rename".to_string(),
            json!({"sessionId": "s1", "title": "title"})
        )
    );
    assert_eq!(
        calls[5],
        (
            "_goose/unstable/session/conversation/truncate".to_string(),
            json!({"sessionId": "s1", "truncateFrom": 3})
        )
    );
}

#[tokio::test]
async fn remove_extension_retries_with_name_on_param_shape_error() {
    let mock = MockClient::new(|_, params| {
        if params.get("extensionKey").is_some() {
            Err(AcpError::Rpc {
                code: -32602,
                message: "invalid params: missing field `name`".into(),
                data: None,
            })
        } else {
            Ok(json!({}))
        }
    });
    remove_session_extension(&mock, "s1", "fetch").await.unwrap();
    let calls = mock.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[0].1,
        json!({"sessionId": "s1", "extensionKey": "fetch"})
    );
    assert_eq!(calls[1].1, json!({"sessionId": "s1", "name": "fetch"}));
}

#[tokio::test]
async fn remove_extension_does_not_retry_on_real_errors() {
    let mock = MockClient::new(|_, _| {
        Err(AcpError::Rpc {
            code: -32603,
            message: "unknown extension".into(),
            data: None,
        })
    });
    assert!(remove_session_extension(&mock, "s1", "fetch").await.is_err());
    assert_eq!(mock.calls().len(), 1);
}

// Suppress unused import warning for AcpClient (used via RequestClient impl).
fn _assert_trait_impl(_c: &AcpClient) {
    fn takes(_r: &dyn RequestClient) {}
    takes(_c);
}
