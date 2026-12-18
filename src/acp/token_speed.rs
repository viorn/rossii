//! How fast the model generates, estimated on the client from chunk arrival.

/// Average characters per token. Used ONLY for this estimate.
pub const CHARS_PER_TOKEN: f64 = 3.6;

/// Shortest window worth reporting.
pub const MIN_SPEED_WINDOW_MS: f64 = 400.0;

/// How often a *new* estimate may repaint the status bar.
pub const SPEED_REFRESH_MS: u64 = 250;

/// Estimated tokens for a character count.
pub fn estimate_tokens(chars: f64) -> f64 {
    if !chars.is_finite() || chars <= 0.0 {
        return 0.0;
    }
    chars / CHARS_PER_TOKEN
}

/// Tokens per second over a measured window, or `None` while the window is too
/// short to mean anything (or when no characters were streamed at all).
pub fn tokens_per_second(chars: f64, elapsed_ms: f64) -> Option<f64> {
    if !chars.is_finite() || chars <= 0.0 {
        return None;
    }
    if !elapsed_ms.is_finite() || elapsed_ms < MIN_SPEED_WINDOW_MS {
        return None;
    }
    let seconds = elapsed_ms / 1000.0;
    if seconds <= 0.0 {
        return None;
    }
    Some(estimate_tokens(chars) / seconds)
}

/// Status-bar fragment: `⚡ ~38 tok/s`, or `""` when nothing has been measured.
pub fn format_token_speed(tps: Option<f64>) -> String {
    let Some(tps) = tps else {
        return String::new();
    };
    if !tps.is_finite() || tps <= 0.0 {
        return String::new();
    }
    let text = if tps < 10.0 {
        format!("{tps:.1}")
    } else {
        format!("{}", tps.round() as i64)
    };
    format!("⚡ ~{text} tok/s")
}
