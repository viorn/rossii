//! Launch flags (port of the single-letter tmux-style flags from
//! `../cgoose/src/index.ts` + `wizard-launch.ts`).
//!
//! The chat-only Rust port handles the launch modes that make sense without
//! the wizard: `s` opens the session picker (the default — bare `rossii`),
//! `a` resumes the last project session, `n` skips the picker and starts a
//! new one, and `e` rolls a session back to an earlier user message. Worktree
//! flags (`m`, `w` and their pairs) are accepted and collapse to the plain
//! mode — the port has no worktrees.

/// What the TUI should do right after `initialize`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupMode {
    /// `rossii n` — go straight to `session/new`, without the picker.
    New,
    /// `rossii a` — resume the latest session of this project (or its
    /// rossii-managed worktrees); fall back to a new session when there is
    /// none.
    ResumeLast,
    /// Default (bare `rossii`, also `rossii s`): show the session picker
    /// before starting; a new session is created when the user picks
    /// "New Session" or cancels.
    PickSession,
    /// `rossii e` — pick a session and one of its user messages, roll the
    /// conversation back to before it (`_goose/unstable/session/conversation/truncate`),
    /// then open the session at that point.
    Edit,
}

/// Collapse the legacy chat-mode aliases (`ac`, `nc`, `sc`, …) to their base
/// flag, like the original CLI does, so old muscle memory keeps working.
fn canonical_flag(flag: &str) -> &str {
    match flag {
        "ac" | "ca" => "a",
        "sc" | "cs" => "s",
        "nc" | "cn" => "n",
        "mc" => "m",
        "wc" => "w",
        _ => flag,
    }
}

/// Resolve the startup mode from positional arguments. Leading dashes are
/// stripped (`rossii -a` works), legacy aliases are collapsed, and the
/// `m`/`w` prefixes (`ma`, `ws`, `me`, …) map to their base flag like in the
/// original CLI. Precedence: `e` overrides everything, then `a`, then `s`,
/// then `n`; anything else opens the session picker.
pub fn startup_mode_from_args<I, S>(args: I) -> StartupMode
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let flags: Vec<String> = args
        .into_iter()
        .map(|arg| arg.as_ref().trim_start_matches('-').to_ascii_lowercase())
        .filter(|flag| !flag.is_empty())
        .map(|flag| canonical_flag(&flag).to_string())
        .collect();
    let has = |names: &[&str]| flags.iter().any(|flag| names.contains(&flag.as_str()));

    if has(&["e", "me", "we"]) {
        StartupMode::Edit
    } else if has(&["a", "ma", "wa"]) {
        StartupMode::ResumeLast
    } else if has(&["s", "ms", "ws"]) {
        StartupMode::PickSession
    } else if has(&["n", "mn", "wn"]) {
        StartupMode::New
    } else {
        StartupMode::PickSession
    }
}
