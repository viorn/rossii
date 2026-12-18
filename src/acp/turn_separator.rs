//! The dashed rule that separates one turn from the next (port of
//! `turn-separator.ts`).

/// Box-drawing "light quadruple dash horizontal".
const DASH: &str = "┈";

/// Left indent of the line — the transcript's one-column indent.
const INDENT: usize = 1;

/// Local `HH:MM:SS` of a moment.
pub fn format_turn_time(hour: u32, minute: u32, second: u32) -> String {
    format!("{hour:02}:{minute:02}:{second:02}")
}

/// Local `YYYY-MM-DD HH:MM:SS` — the label in the middle of the rule.
pub fn format_turn_timestamp(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> String {
    format!(
        "{year:04}-{month:02}-{day:02} {}",
        format_turn_time(hour, minute, second)
    )
}

/// One dim dashed line with the turn's date and time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnSeparator {
    timestamp: String,
    time: String,
}

impl TurnSeparator {
    pub fn new(timestamp: impl Into<String>, time: impl Into<String>) -> Self {
        Self {
            timestamp: timestamp.into(),
            time: time.into(),
        }
    }

    pub fn from_local_parts(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> Self {
        Self::new(
            format_turn_timestamp(year, month, day, hour, minute, second),
            format_turn_time(hour, minute, second),
        )
    }

    pub fn timestamp(&self) -> &str {
        &self.timestamp
    }

    pub fn time(&self) -> &str {
        &self.time
    }

    pub fn render(&self, width: usize) -> Vec<String> {
        let inner = width.saturating_sub(INDENT);
        if inner == 0 {
            return vec![String::new()];
        }
        vec![format!("{}{}", " ".repeat(INDENT), self.rule(inner))]
    }

    /// `┈┈ 2026-12-18 00:43:07 ┈┈` centred in `inner` columns: a narrow viewport
    /// drops the date, then the label itself.
    fn rule(&self, inner: usize) -> String {
        let full = format!(" {} ", self.timestamp);
        let short = format!(" {} ", self.time);
        let label: Option<&str> = if inner >= full.chars().count() + 2 {
            Some(&full)
        } else if inner >= short.chars().count() + 2 {
            Some(&short)
        } else {
            None
        };
        let Some(label) = label else {
            return DASH.repeat(inner);
        };
        let free = inner - label.chars().count();
        let left = free / 2;
        let right = free - left;
        format!("{}{}{}", DASH.repeat(left), label, DASH.repeat(right))
    }
}
