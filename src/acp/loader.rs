//! The turn spinner line above the composer (port of `loader.ts`).
//!
//! The loader shows the phase of the running turn (`thinking…`, `answering…`,
//! `running shell…`, `waiting for permission…`, …), and `cancelling…` once
//! the turn is being cancelled. The keyboard hints (`Enter — add to this
//! turn · Esc — cancel`) belong to the composer, so they are drawn as the
//! composer's placeholder while it is empty, not on this line.

/// The phase text that owns the line while a cancel is in flight.
pub const CANCELLING: &str = "cancelling…";

/// Keyboard hints for the running turn, shown as the composer's placeholder.
pub fn turn_hint(steering_enabled: bool, steer_supported: bool) -> &'static str {
    if !steering_enabled {
        ""
    } else if !steer_supported {
        "Esc — cancel"
    } else {
        "Enter — add to this turn · Esc — cancel"
    }
}

/// The phase text alone — hints moved to the composer placeholder.
pub fn loader_message(phase: &str) -> String {
    phase.to_string()
}
