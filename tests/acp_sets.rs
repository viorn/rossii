//! Tests for applying a session set to a live ACP session: extension plans,
//! system prompts and reconciliation (port of `chat-extensions.ts`).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use rossii::acp::chat_extensions::{
    ExtensionPlan, apply_system_prompt, plan_for_set, reconcile_session_extensions,
    verify_session_extensions,
};
use rossii::acp::client::{AcpError, RequestClient};
use rossii::acp::custom::GooseMethods;
use rossii::acp::extensions::{extension_name, listed_extension_name};
use rossii::goose_extensions::{GooseExtension, profile_entries};
use rossii::rossii_config::SessionSet;
use serde_json::{Value, json};

// ─── Fixtures ───────────────────────────────────────────────────────────────

fn profile_extension(
    key: &str,
    ext_type: &str,
    cmd: Option<&str>,
    uri: Option<&str>,
    envs: Option<BTreeMap<String, String>>,
) -> GooseExtension {
    GooseExtension {
        key: key.into(),
        name: key.into(),
        ext_type: ext_type.into(),
        enabled: true,
        cmd: cmd.map(str::to_string),
        args: cmd.map(|_| vec!["server".to_string()]),
        envs,
        uri: uri.map(str::to_string),
        ..Default::default()
    }
}

fn profile() -> Vec<GooseExtension> {
    vec![
        profile_extension("developer", "builtin", None, None, None),
        profile_extension("fetch", "stdio", Some("uvx"), None, None),
        profile_extension("remote", "streamable_http", None, Some("https://mcp.example.com/sse"), None),
        profile_extension(
            "with_env",
            "stdio",
            Some("uvx"),
            None,
            Some(BTreeMap::from([("TOKEN".into(), "x".into())])),
        ),
    ]
}

fn set(name: &str) -> SessionSet {
    SessionSet {
        name: name.into(),
        title: name.into(),
        system_prompt: format!("prompt {name}"),
        builtins: vec!["developer".into()],
        extensions: Some(vec!["fetch".into(), "developer".into(), "remote".into()]),
        stdio_extensions: Some(vec!["godot:godot-mcp-server".into()]),
        ..Default::default()
    }
}

fn names(extensions: &[Value]) -> Vec<String> {
    extensions.iter().map(extension_name).collect()
}

// ─── Plans ──────────────────────────────────────────────────────────────────

#[test]
fn none_is_an_exact_empty_plan() {
    let (plan, warnings) = plan_for_set(None, false, &profile(), Path::new("/cfg/config.yaml"));
    assert!(plan.plan.extensions.is_empty());
    assert!(plan.desired_extensions.is_empty());
    assert!(plan.mcp_servers.is_empty());
    assert!(plan.exact_set, "None means exactly no extensions");
    assert!(plan.profile_plan.is_none());
    assert!(warnings.is_empty());
}

#[test]
fn set_merges_builtins_extensions_and_stdio() {
    let (plan, warnings) = plan_for_set(
        Some(&set("dev")),
        false,
        &profile(),
        Path::new("/cfg/config.yaml"),
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(plan.exact_set);
    assert!(plan.profile_plan.is_none());
    assert_eq!(
        names(&plan.plan.extensions),
        vec!["developer", "godot", "fetch", "mcp.example.com-sse"],
        "builtins, then the set's stdio, then the profile stdio/http"
    );
    assert_eq!(plan.desired_extensions, plan.plan.extensions);
    assert_eq!(plan.mcp_servers.len(), 3);
    assert_eq!(
        plan.mcp_servers
            .iter()
            .map(|server| server.name().to_string())
            .collect::<Vec<_>>(),
        vec!["godot", "fetch", "mcp.example.com-sse"]
    );
    assert!(plan.protected_names.is_empty());
}

#[test]
fn inline_env_or_unknown_extension_keeps_the_set_additive() {
    let mut with_inline = set("env");
    with_inline.extensions = Some(vec!["with_env".into(), "missing".into()]);
    let (plan, warnings) = plan_for_set(
        Some(&with_inline),
        false,
        &profile(),
        Path::new("/cfg/config.yaml"),
    );
    assert!(!plan.exact_set, "inline env cannot be expressed via enabledExtensions");
    assert_eq!(names(&plan.plan.extensions), vec!["developer", "godot"]);
    assert_eq!(plan.mcp_servers.len(), 2, "godot + with_env go through mcpServers");
    assert!(warnings.iter().any(|w| w.contains("\"missing\" not found")), "{warnings:?}");
}

#[test]
fn default_profile_rebuilds_goose_config_and_protects_unsupported() {
    let mut entries = profile_entries(&profile());
    let with_env_entry = entries.iter_mut().find(|e| e.key == "with_env").unwrap();
    with_env_entry.enabled = true;
    let (plan, _) = plan_for_set(
        None,
        true,
        &profile(),
        Path::new("/cfg/config.yaml"),
    );
    assert!(!plan.exact_set);
    let profile_plan = plan.profile_plan.as_ref().expect("profile plan");
    assert_eq!(
        plan.desired_extensions, profile_plan.extensions,
        "the profile is the desired list in Default mode"
    );
    assert!(plan.protected_names.contains("with_env"));
    assert!(
        plan.plan.extensions.is_empty(),
        "the selected set is ignored in Default mode"
    );
    assert_eq!(names(&plan.desired_extensions), vec!["developer", "fetch", "remote"]);
}

#[test]
fn extension_plan_is_reusable_for_manual_construction() {
    let plan = ExtensionPlan::empty();
    assert!(plan.exact_set);
    assert!(plan.desired_extensions.is_empty());
    assert_eq!(
        plan.allowed_names(),
        ["developer".to_string()].into_iter().collect()
    );
    assert_eq!(listed_extension_name(&json!({"name": "x"})), Some("x".into()));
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

// ─── System prompt ──────────────────────────────────────────────────────────

#[tokio::test]
async fn apply_system_prompt_sets_and_clears_the_legacy_key() {
    let mock = MockClient::new(|_, _| Ok(json!({})));
    apply_system_prompt(&mock, "sid", "Be nice.").await.unwrap();
    let calls = mock.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, GooseMethods::SET_SYSTEM_PROMPT);
    assert_eq!(calls[0].1["sessionId"], json!("sid"));
    assert_eq!(calls[0].1["mode"], json!("set"));
    assert_eq!(calls[0].1["key"], json!("rossii"));
    assert_eq!(calls[0].1["text"], json!("Be nice."));
    assert_eq!(calls[1].1["mode"], json!("append"));
    assert_eq!(calls[1].1["key"], json!("cgoose"));
    assert_eq!(calls[1].1["text"], json!(""));

    // The legacy cleanup is best-effort.
    let mock = MockClient::new(|method, _| {
        if method == GooseMethods::SET_SYSTEM_PROMPT {
            Err(AcpError::Handler("no legacy key".into()))
        } else {
            Ok(json!({}))
        }
    });
    let error = apply_system_prompt(&mock, "sid", "").await.unwrap_err();
    assert!(error.to_string().contains("no legacy key"), "{error}");
    assert_eq!(mock.calls().len(), 1, "the first call failed, the second was not tried");
}

// ─── Verification ───────────────────────────────────────────────────────────

fn listed(key: &str, name: &str) -> Value {
    json!({"extensionKey": key, "extension": {"type": "builtin", "name": name}})
}

#[tokio::test]
async fn verify_reports_leaked_and_missing_extensions() {
    let desired = vec![json!({"type": "builtin", "name": "developer"})];
    let mock = MockClient::new(move |_, _| {
        Ok(json!({"extensions": [listed("developer", "developer"), listed("scheduler", "scheduler")]}))
    });
    let warnings = verify_session_extensions(&mock, "sid", &desired).await;
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("ignored \"enabledExtensions\"") && warnings[0].contains("scheduler"),
        "{warnings:?}"
    );
    assert_eq!(mock.calls()[0].0, GooseMethods::LIST_SESSION_EXTENSIONS);

    let mock = MockClient::new(|_, _| Ok(json!({"extensions": []})));
    let warnings = verify_session_extensions(&mock, "sid", &desired).await;
    assert_eq!(warnings, vec!["the agent did not load: developer".to_string()]);

    let mock = MockClient::new(|_, _| Err(AcpError::Handler("nope".into())));
    let warnings = verify_session_extensions(&mock, "sid", &desired).await;
    assert!(
        warnings[0].starts_with("cannot verify the session extension set: "),
        "{warnings:?}"
    );
}

// ─── Reconciliation ─────────────────────────────────────────────────────────

#[tokio::test]
async fn reconcile_adds_missing_removes_extra_and_reports() {
    let mock = MockClient::new(|method, _| {
        if method == GooseMethods::LIST_SESSION_EXTENSIONS {
            Ok(json!({"extensions": [listed("old", "old")]}))
        } else {
            Ok(json!({}))
        }
    });
    let mut plan = ExtensionPlan::empty();
    plan.desired_extensions = vec![json!({"type": "builtin", "name": "developer"})];
    let outcome = reconcile_session_extensions(&mock, "sid", &plan, "running session").await;
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    assert_eq!(
        outcome.notice.as_deref(),
        Some("set applied to the running session: added developer; removed old")
    );
    let calls = mock.calls();
    assert_eq!(calls[0].0, GooseMethods::LIST_SESSION_EXTENSIONS);
    assert_eq!(calls[1].0, GooseMethods::REMOVE_SESSION_EXTENSION);
    assert_eq!(calls[1].1["extensionKey"], json!("old"));
    assert_eq!(calls[2].0, GooseMethods::ADD_SESSION_EXTENSION);
    assert_eq!(calls[2].1["extension"], json!({"type": "builtin", "name": "developer"}));
}

#[tokio::test]
async fn reconcile_skips_protected_extensions_and_default_notice() {
    let mock = MockClient::new(|method, _| {
        if method == GooseMethods::LIST_SESSION_EXTENSIONS {
            Ok(json!({"extensions": [listed("scheduler", "scheduler")]}))
        } else {
            Ok(json!({}))
        }
    });
    let mut plan = ExtensionPlan::empty();
    plan.exact_set = false;
    plan.profile_plan = Some(rossii::acp::extensions::ProfileExtensionsPlan {
        extensions: vec![],
        unsupported: vec![],
    });
    plan.protected_names.insert("scheduler".into());
    let outcome = reconcile_session_extensions(&mock, "sid", &plan, "resumed session").await;
    assert!(outcome.notice.is_none(), "{:?}", outcome.notice);
    assert_eq!(mock.calls().len(), 1, "protected extension: list only");
}

#[tokio::test]
async fn reconcile_warns_about_failures() {
    let mock = MockClient::new(|method, _| {
        if method == GooseMethods::LIST_SESSION_EXTENSIONS {
            Ok(json!({"extensions": [listed("old", "old")]}))
        } else {
            Err(AcpError::Handler("denied".into()))
        }
    });
    let mut plan = ExtensionPlan::empty();
    plan.desired_extensions = vec![json!({"type": "builtin", "name": "developer"})];
    let outcome = reconcile_session_extensions(&mock, "sid", &plan, "running session").await;
    assert_eq!(outcome.warnings.len(), 2, "{:?}", outcome.warnings);
    assert!(
        outcome.warnings[0].starts_with("could not remove extension \"old\": "),
        "{:?}",
        outcome.warnings
    );
    assert!(
        outcome.warnings[1].starts_with("could not add extension \"developer\": "),
        "{:?}",
        outcome.warnings
    );
    assert_eq!(
        outcome.notice.as_deref(),
        Some("set applied to the running session: added developer; removed old")
    );
}
