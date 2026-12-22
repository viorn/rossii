//! The model menu's entries: goose's list merged with the provider JSON's
//! models, ordered by the project's usage history.

use std::collections::{HashMap, HashSet};

use crate::util::format_number;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelMenuItem {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
}

/// One `configOptions.model.options` entry as goose reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GooseModelOption {
    pub value: String,
    pub name: Option<String>,
}

/// One entry of a custom provider's `models` array.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomProviderModelOption {
    pub name: String,
    pub context_limit: Option<u64>,
    pub supports_vision: bool,
    pub supports_reasoning: bool,
    /// Input modalities from the provider JSON's `modalities` array
    /// (`text`, `image`, …). Empty when the JSON has no list.
    pub modalities: Vec<String>,
}

/// goose's options first — their order and labels are goose's business — then
/// the ones only the provider JSON knows about, de-duplicated by id.
pub fn merge_model_options(
    goose_options: &[GooseModelOption],
    custom_models: &[CustomProviderModelOption],
) -> Vec<ModelMenuItem> {
    let mut known: HashSet<String> = goose_options.iter().map(|o| o.value.clone()).collect();
    let mut extras = Vec::new();
    for model in custom_models {
        if !known.insert(model.name.clone()) {
            continue;
        }
        let mut details = Vec::new();
        if let Some(limit) = model.context_limit.filter(|limit| *limit > 0) {
            details.push(format!("context: {}", format_number(limit)));
        }
        if model.supports_vision {
            details.push("vision".into());
        }
        if model.supports_reasoning {
            details.push("reasoning".into());
        }
        if !model.modalities.is_empty() {
            details.push(format!("modalities: {}", model.modalities.join(",")));
        }
        extras.push(ModelMenuItem {
            value: model.name.clone(),
            label: model.name.clone(),
            description: if details.is_empty() {
                None
            } else {
                Some(details.join(" · "))
            },
        });
    }

    let mut result: Vec<ModelMenuItem> = goose_options
        .iter()
        .map(|option| ModelMenuItem {
            value: option.value.clone(),
            label: option.name.clone().unwrap_or_else(|| option.value.clone()),
            description: None,
        })
        .collect();
    result.extend(extras);
    result
}

/// Move the entries this project used most recently to the front, in usage
/// order (`history[0]` = last used). Stable: untouched entries keep their order.
pub fn order_by_usage<T: Clone>(
    items: &[T],
    history: &[String],
    value: impl Fn(&T) -> &str,
) -> Vec<T> {
    if history.is_empty() {
        return items.to_vec();
    }
    let mut rank: HashMap<&str, usize> = HashMap::new();
    for (index, entry) in history.iter().enumerate() {
        rank.entry(entry.as_str()).or_insert(index);
    }
    let mut ordered = items.to_vec();
    ordered.sort_by_key(|item| rank.get(value(item)).copied().unwrap_or(usize::MAX));
    ordered
}

/// The model menu's entries for one provider: the project's history first
/// (last used on top), then goose's list, then the provider JSON's extras.
pub fn order_model_menu(
    items: &[ModelMenuItem],
    history: &[String],
) -> Vec<ModelMenuItem> {
    if history.is_empty() {
        return items.to_vec();
    }
    let known: HashMap<&str, &ModelMenuItem> =
        items.iter().map(|item| (item.value.as_str(), item)).collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut ordered = Vec::new();
    for value in history {
        if !seen.insert(value.clone()) {
            continue;
        }
        if let Some(item) = known.get(value.as_str()) {
            ordered.push((*item).clone());
        } else {
            ordered.push(ModelMenuItem {
                value: value.clone(),
                label: value.clone(),
                description: Some("history".into()),
            });
        }
    }
    for item in items {
        if !seen.insert(item.value.clone()) {
            continue;
        }
        ordered.push(item.clone());
    }
    ordered
}
