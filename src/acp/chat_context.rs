//! Shared chat-context helpers (port of the pure parts of `chat-context.ts`).

use serde_json::Value;

use crate::util::{format_char_count, format_elapsed};

/// Session-prompt key in goose's `system_prompt_extras` map.
pub const PROMPT_KEY: &str = "rossii";
pub const LEGACY_PROMPT_KEY: &str = "cgoose";

/// ACP `fs/read_text_file` default window.
pub const DEFAULT_READ_LIMIT: usize = 2000;

/// Header of a streaming answer: `💬 Answer · 7 chars` plus an optional
/// elapsed time.
pub fn answer_label(chars: usize, elapsed_ms: Option<u64>) -> String {
    let elapsed = format_elapsed(elapsed_ms);
    let mut label = format!("💬 Answer · {} chars", format_char_count(chars));
    if !elapsed.is_empty() {
        label.push_str(&format!(" · {elapsed}"));
    }
    label
}

/// Render an ACP `Cost` object (`{ amount, currency }`) for the status line.
pub fn format_cost(cost: Option<&Value>) -> String {
    let Some(cost) = cost else {
        return String::new();
    };
    let Some(amount) = cost.get("amount").and_then(Value::as_f64) else {
        return String::new();
    };
    let amount = format!("{amount:.4}");
    let currency = cost.get("currency").and_then(Value::as_str);
    match currency {
        None => format!(" · {amount}"),
        Some(currency) if currency.is_empty() => format!(" · {amount}"),
        Some(currency) if currency.eq_ignore_ascii_case("usd") => format!(" · ${amount}"),
        Some(currency) => format!(" · {amount} {currency}"),
    }
}
