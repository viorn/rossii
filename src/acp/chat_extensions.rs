//! Extension plan management for the chat (port of `chat-extensions.ts`).
//!
//! A session set (or the Default profile) produces an [`ExtensionPlan`]: the
//! typed `_meta.enabledExtensions` list, the additive `mcpServers` list, and
//! the desired/protected names used when reconciling a live session.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde_json::{Value, json};

use super::client::{AcpError, RequestClient};
use super::custom::{
    add_session_extension, list_session_extensions, remove_session_extension,
    set_session_system_prompt,
};
use super::chat_context::{LEGACY_PROMPT_KEY, PROMPT_KEY};
use super::extensions::{
    GooseExtensionSpecs, GooseExtensionsPlan, McpServer, ProfileExtensionsPlan,
    build_mcp_servers, diff_extensions, extension_name, listed_extension_name,
    plan_goose_extensions, plan_profile_extensions,
};
use crate::goose_extensions::{
    GooseExtension, build_extension_args, profile_entries,
};
use crate::rossii_config::SessionSet;

/// Everything needed to create and reconcile a session's extensions.
#[derive(Debug, Clone)]
pub struct ExtensionPlan {
    /// The typed list for `session/new._meta.enabledExtensions`.
    pub plan: GooseExtensionsPlan,
    /// Additive `session/new.mcpServers`.
    pub mcp_servers: Vec<McpServer>,
    /// Whether the typed list can be sent as-is (no inline-env fallback).
    pub exact_set: bool,
    /// Present when the Default profile is selected.
    pub profile_plan: Option<ProfileExtensionsPlan>,
    /// The extension list this session must end up with.
    pub desired_extensions: Vec<Value>,
    /// Enabled profile extensions ACP cannot carry (inline env): left untouched.
    pub protected_names: HashSet<String>,
}

impl ExtensionPlan {
    /// None: exactly no extensions.
    pub fn empty() -> Self {
        Self {
            plan: GooseExtensionsPlan {
                extensions: Vec::new(),
                unsupported: Vec::new(),
            },
            mcp_servers: Vec::new(),
            exact_set: true,
            profile_plan: None,
            desired_extensions: Vec::new(),
            protected_names: HashSet::new(),
        }
    }

    /// Extensions the session is allowed to have on top of the desired list.
    pub fn allowed_names(&self) -> HashSet<String> {
        let mut allowed: HashSet<String> = self
            .desired_extensions
            .iter()
            .map(extension_name)
            .collect();
        allowed.insert("developer".into());
        allowed
    }
}

impl Default for ExtensionPlan {
    fn default() -> Self {
        Self::empty()
    }
}

fn push_unique(target: &mut Vec<String>, values: &[String]) {
    for value in values {
        if !target.contains(value) {
            target.push(value.clone());
        }
    }
}

/// Build the plan for a set (or the Default profile) and the resolution
/// warnings to show.
pub fn plan_for_set(
    set: Option<&SessionSet>,
    use_default: bool,
    profile: &[GooseExtension],
    config_path: &Path,
) -> (ExtensionPlan, Vec<String>) {
    let args = match set {
        Some(set) => build_extension_args(
            profile,
            set.extensions.as_deref().unwrap_or(&[]),
            config_path,
        ),
        None => Default::default(),
    };

    let mut builtins = set.map(|set| set.builtins.clone()).unwrap_or_default();
    push_unique(&mut builtins, &args.builtins);
    let mut stdio = set
        .and_then(|set| set.stdio_extensions.clone())
        .unwrap_or_default();
    push_unique(&mut stdio, &args.stdio);
    let http = args.http.clone();

    let plan = plan_goose_extensions(GooseExtensionSpecs {
        builtins,
        stdio: stdio.clone(),
        http: http.clone(),
    });
    let mcp_servers = build_mcp_servers(&stdio, &http);
    let profile_plan = if use_default {
        Some(plan_profile_extensions(&profile_entries(profile)))
    } else {
        None
    };
    let desired_extensions = match &profile_plan {
        Some(profile_plan) => profile_plan.extensions.clone(),
        None => plan.extensions.clone(),
    };
    let protected_names = profile_plan
        .as_ref()
        .map(|profile_plan| {
            profile_plan
                .unsupported
                .iter()
                .map(|entry| entry.name.clone())
                .collect()
        })
        .unwrap_or_default();
    let exact_set = !use_default && plan.unsupported.is_empty();

    (
        ExtensionPlan {
            plan,
            mcp_servers,
            exact_set,
            profile_plan,
            desired_extensions,
            protected_names,
        },
        args.warnings,
    )
}

/// Apply the set's system prompt and drop the one stored under the pre-3.0
/// `cgoose` key (mode `append` + empty text; `mode: "set"` ignores `key`).
pub async fn apply_system_prompt(
    client: &dyn RequestClient,
    session_id: &str,
    text: &str,
) -> Result<(), AcpError> {
    set_session_system_prompt(
        client,
        session_id,
        super::custom::SystemPromptOptions {
            mode: Some("set".into()),
            key: Some(PROMPT_KEY.into()),
            text: text.to_string(),
        },
    )
    .await?;
    let _ = set_session_system_prompt(
        client,
        session_id,
        super::custom::SystemPromptOptions {
            mode: Some("append".into()),
            key: Some(LEGACY_PROMPT_KEY.into()),
            text: String::new(),
        },
    )
    .await;
    Ok(())
}

/// New session: did the agent actually apply the typed list? Returns warnings.
pub async fn verify_session_extensions(
    client: &dyn RequestClient,
    session_id: &str,
    desired: &[Value],
) -> Vec<String> {
    let actual = match list_session_extensions(client, session_id).await {
        Ok(actual) => actual,
        Err(error) => {
            return vec![format!("cannot verify the session extension set: {error}")];
        }
    };
    let mut allowed: HashSet<String> = desired.iter().map(extension_name).collect();
    allowed.insert("developer".into());
    let required: HashSet<String> = desired.iter().map(extension_name).collect();
    let present: HashSet<String> = actual
        .iter()
        .filter_map(listed_extension_name)
        .collect();

    let mut leaked: Vec<String> = present
        .iter()
        .filter(|name| !allowed.contains(*name))
        .cloned()
        .collect();
    leaked.sort();
    let mut missing: Vec<String> = required
        .iter()
        .filter(|name| !present.contains(*name))
        .cloned()
        .collect();
    missing.sort();

    if !leaked.is_empty() {
        return vec![format!(
            "this goose version ignored \"enabledExtensions\" — the default profile is loaded too ({})",
            leaked.join(", ")
        )];
    }
    if !missing.is_empty() {
        return vec![format!("the agent did not load: {}", missing.join(", "))];
    }
    Vec::new()
}

/// Result of reconciling the live session with the desired extension plan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReconcileOutcome {
    pub warnings: Vec<String>,
    pub notice: Option<String>,
}

/// Resume/switch/set change: `session/load` keeps the stored extension list, so
/// the selected plan is applied by diffing against what the session reports.
pub async fn reconcile_session_extensions(
    client: &dyn RequestClient,
    session_id: &str,
    plan: &ExtensionPlan,
    context: &str,
) -> ReconcileOutcome {
    let mut outcome = ReconcileOutcome::default();
    let actual = match list_session_extensions(client, session_id).await {
        Ok(actual) => actual,
        Err(error) => {
            outcome
                .warnings
                .push(format!("cannot read the session's extensions: {error}"));
            return outcome;
        }
    };
    let desired = &plan.desired_extensions;
    let desired_names: HashSet<String> = desired.iter().map(extension_name).collect();
    let mut expected = desired.clone();
    if !desired_names.contains("developer") {
        expected.push(json!({"type": "builtin", "name": "developer"}));
    }
    let considered: Vec<Value> = actual
        .iter()
        .filter(|entry| match listed_extension_name(entry) {
            Some(name) => !plan.protected_names.contains(&name),
            None => true,
        })
        .cloned()
        .collect();
    let diff = diff_extensions(&expected, &considered);
    let add: Vec<Value> = diff
        .add
        .into_iter()
        .filter(|extension| desired_names.contains(&extension_name(extension)))
        .collect();
    let remove = diff.remove;

    for entry in &remove {
        if let Err(error) = remove_session_extension(client, session_id, &entry.key).await {
            outcome.warnings.push(format!(
                "could not remove extension \"{}\": {error}",
                entry.name
            ));
        }
    }
    for extension in &add {
        if let Err(error) = add_session_extension(client, session_id, extension).await {
            outcome.warnings.push(format!(
                "could not add extension \"{}\": {error}",
                extension_name(extension)
            ));
        }
    }
    if !add.is_empty() || !remove.is_empty() {
        let mut parts: Vec<String> = Vec::new();
        if !add.is_empty() {
            let names: Vec<String> = add.iter().map(extension_name).collect();
            parts.push(format!("added {}", names.join(", ")));
        }
        if !remove.is_empty() {
            let names: Vec<String> = remove.iter().map(|entry| entry.name.clone()).collect();
            parts.push(format!("removed {}", names.join(", ")));
        }
        let scope = if plan.profile_plan.is_some() {
            "default profile"
        } else {
            "set"
        };
        outcome.notice = Some(format!(
            "{scope} applied to the {context}: {}",
            parts.join("; ")
        ));
    }
    outcome
}

// Keep the `BTreeMap` import used by the fixture-facing signature helpers.
#[allow(dead_code)]
type _EnvMap = BTreeMap<String, String>;
