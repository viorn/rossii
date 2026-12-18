//! Small shared util helpers (port of `src/utils.ts`).

use std::collections::HashMap;

// ─── Environment ────────────────────────────────────────────────────────────

/// Reads `ROSSII_*` settings with the pre-rename `CGOOSE_*` fallback.
pub trait Environment {
    /// Value of a setting by its logical suffix (`ACP_BLOCKS`), preferring
    /// `ROSSII_<name>` over `CGOOSE_<name>`.
    fn get(&self, name: &str) -> Option<String>;
    /// The spelling actually present (`ROSSII_<name>` or `CGOOSE_<name>`).
    fn var_name(&self, name: &str) -> Option<String>;
}

/// The process environment.
pub struct ProcessEnv;

impl Environment for ProcessEnv {
    fn get(&self, name: &str) -> Option<String> {
        env_value(name)
    }

    fn var_name(&self, name: &str) -> Option<String> {
        env_var_name(name)
    }
}

/// A fixed map of full variable names, for tests and pure callers.
pub struct MapEnv {
    vars: HashMap<String, String>,
}

impl MapEnv {
    pub fn new(pairs: &[(&str, &str)]) -> Self {
        Self {
            vars: pairs
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
        }
    }
}

impl Environment for MapEnv {
    fn get(&self, name: &str) -> Option<String> {
        self.vars
            .get(&format!("ROSSII_{name}"))
            .or_else(|| self.vars.get(&format!("CGOOSE_{name}")))
            .cloned()
    }

    fn var_name(&self, name: &str) -> Option<String> {
        for prefix in ["ROSSII_", "CGOOSE_"] {
            let key = format!("{prefix}{name}");
            if self.vars.contains_key(&key) {
                return Some(key);
            }
        }
        None
    }
}

/// Read a `ROSSII_*` setting from the process environment, falling back to
/// the legacy `CGOOSE_*` spelling.
pub fn env_value(name: &str) -> Option<String> {
    std::env::var(format!("ROSSII_{name}"))
        .ok()
        .or_else(|| std::env::var(format!("CGOOSE_{name}")).ok())
}

/// The spelling a setting is present under in the process environment.
pub fn env_var_name(name: &str) -> Option<String> {
    let current = format!("ROSSII_{name}");
    if std::env::var_os(&current).is_some() {
        return Some(current);
    }
    let legacy = format!("CGOOSE_{name}");
    if std::env::var_os(&legacy).is_some() {
        return Some(legacy);
    }
    None
}

/// Group thousands with plain ASCII spaces: `1000000` → `"1 000 000"`.
pub fn format_number(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    let len = digits.len();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (len - index) % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

/// Compact elapsed time for labels: `500ms`, `2.5s`, `46s`, `2m 05s`, `1h 02m`.
/// Mirrors `formatDuration` in `src/utils.ts` (empty for `None`).
pub fn format_elapsed(ms: Option<u64>) -> String {
    let Some(ms) = ms else {
        return String::new();
    };
    if ms < 1000 {
        return format!("{ms}ms");
    }
    let seconds = ms as f64 / 1000.0;
    if seconds < 10.0 {
        return format!("{seconds:.1}s");
    }
    if seconds < 60.0 {
        return format!("{}s", seconds.round() as u64);
    }
    let total_seconds = seconds.round() as u64;
    let minutes = total_seconds / 60;
    if minutes < 60 {
        return format!("{minutes}m {:02}s", total_seconds % 60);
    }
    let hours = minutes / 60;
    format!("{hours}h {:02}m", minutes % 60)
}

/// Threshold at which a character count switches from raw digits to the k suffix.
const CHAR_COUNT_THRESHOLD: usize = 1000;

/// Compact character count: `1234` → `"1.2k"`.
pub fn format_char_count(chars: usize) -> String {
    if chars < CHAR_COUNT_THRESHOLD {
        return chars.to_string();
    }
    let thousands = chars as f64 / CHAR_COUNT_THRESHOLD as f64;
    if thousands < 10.0 {
        format!("{thousands:.1}k")
    } else {
        format!("{}k", thousands.round() as u64)
    }
}
