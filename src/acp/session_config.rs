//! Applying the wizard's provider/model to an ACP session via
//! `session/set_config_option`.

use std::time::Duration;

use serde_json::{Value, json};

use super::client::RequestClient;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionConfig {
    pub provider: Option<String>,
    pub model: Option<String>,
    /// `thinking_effort` — how hard the model reasons.
    pub thinking_effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfigStep {
    pub config_id: String,
    pub value: String,
}

fn non_empty(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|s| !s.is_empty())
}

/// The requests needed to turn `current` into `desired`.
/// Pure: ordering rules are pinned by tests.
pub fn plan_session_config(
    desired: &SessionConfig,
    current: &SessionConfig,
) -> Vec<SessionConfigStep> {
    let mut steps = Vec::new();

    let desired_provider = non_empty(&desired.provider);
    let current_provider = non_empty(&current.provider);
    let provider_changed = desired_provider.is_some() && desired_provider != current_provider;

    // Provider first: the switch makes goose pick the new provider's default
    // model, so a model applied before it would be thrown away.
    if provider_changed {
        steps.push(SessionConfigStep {
            config_id: "provider".into(),
            value: desired_provider.unwrap().to_string(),
        });
    }

    // After a provider change the model is re-applied even when it looks equal
    // to the old one — the provider switch just replaced it with its default.
    if let Some(model) = non_empty(&desired.model) {
        if provider_changed || Some(model) != non_empty(&current.model) {
            steps.push(SessionConfigStep {
                config_id: "model".into(),
                value: model.to_string(),
            });
        }
    }

    // The effort is independent of the provider switch, so it is applied last.
    if let Some(effort) = non_empty(&desired.thinking_effort) {
        if Some(effort) != non_empty(&current.thinking_effort) {
            steps.push(SessionConfigStep {
                config_id: "thinking_effort".into(),
                value: effort.to_string(),
            });
        }
    }

    steps
}

/// Read one option's current value out of a `configOptions` payload.
pub fn option_value(options: &Value, id: &str) -> Option<String> {
    options
        .as_array()?
        .iter()
        .find(|option| option.get("id").and_then(Value::as_str) == Some(id))?
        .get("currentValue")
        .and_then(Value::as_str)
        .map(str::to_string)
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionConfigOutcome {
    /// Effective pair as reported by the agent (falls back to what was requested).
    pub provider: Option<String>,
    pub model: Option<String>,
    pub thinking_effort: Option<String>,
    /// Requests actually sent, in order.
    pub applied: Vec<SessionConfigStep>,
    /// Refreshed `configOptions` the agent reported last.
    pub config_options: Option<Value>,
    /// Non-fatal problem to show in the chat.
    pub warning: Option<String>,
}

const CONFIG_TIMEOUT_MS: u64 = 60_000;

/// Apply `desired` to a live session. Never throws: a failure becomes a
/// warning, because a session with the wrong model is still usable.
pub async fn apply_session_config(
    client: &dyn RequestClient,
    session_id: &str,
    desired: &SessionConfig,
    current: &SessionConfig,
) -> SessionConfigOutcome {
    let steps = plan_session_config(desired, current);
    let mut provider = current.provider.clone();
    let mut model = current.model.clone();
    let mut thinking_effort = current.thinking_effort.clone();
    let mut config_options: Option<Value> = None;

    for (index, step) in steps.iter().enumerate() {
        let params = json!({
            "sessionId": session_id,
            "configId": step.config_id,
            "value": step.value,
        });
        match client
            .request(
                "session/set_config_option",
                params,
                Some(Duration::from_millis(CONFIG_TIMEOUT_MS)),
            )
            .await
        {
            Ok(response) => {
                let reported = option_value(
                    response.get("configOptions").unwrap_or(&Value::Null),
                    &step.config_id,
                );
                let effective = reported.unwrap_or_else(|| step.value.clone());
                match step.config_id.as_str() {
                    "provider" => provider = Some(effective),
                    "model" => model = Some(effective),
                    _ => thinking_effort = Some(effective),
                }
                if let Some(options) = response.get("configOptions").filter(|v| !v.is_null()) {
                    config_options = Some(options.clone());
                }
            }
            Err(error) => {
                let detail = error.to_string();
                let lower = detail.to_lowercase();
                let unsupported = lower.contains("unsupported config option")
                    || lower.contains("method not found")
                    || lower.contains("invalid params");
                let warning = format!(
                    "Could not apply {} \"{}\" via session/set_config_option: {}. {}",
                    step.config_id,
                    step.value,
                    detail,
                    if unsupported {
                        "This goose may not support switching it through ACP."
                    } else {
                        "The session keeps whatever the agent resolved on its own."
                    }
                );
                return SessionConfigOutcome {
                    provider,
                    model,
                    thinking_effort,
                    applied: steps[..index].to_vec(),
                    config_options,
                    warning: Some(warning),
                };
            }
        }
    }

    // The requested pair is what the wizard promised; say so when the agent
    // ended up somewhere else.
    let mut mismatches = Vec::new();
    if let Some(want) = non_empty(&desired.provider) {
        if let Some(have) = provider.as_deref() {
            if have != want {
                mismatches.push(format!("provider is {have}"));
            }
        }
    }
    if let Some(want) = non_empty(&desired.model) {
        if let Some(have) = model.as_deref() {
            if have != want {
                mismatches.push(format!("model is {have}"));
            }
        }
    }
    if let Some(want) = non_empty(&desired.thinking_effort) {
        if let Some(have) = thinking_effort.as_deref() {
            if have != want {
                mismatches.push(format!("thinking_effort is {have}"));
            }
        }
    }

    let warning = if mismatches.is_empty() {
        None
    } else {
        Some(format!(
            "Session runs with {} instead of the selected {}/{}",
            mismatches.join(", "),
            desired.provider.as_deref().unwrap_or(""),
            desired.model.as_deref().unwrap_or("")
        ))
    };

    SessionConfigOutcome {
        provider,
        model,
        thinking_effort,
        applied: steps,
        config_options,
        warning,
    }
}
