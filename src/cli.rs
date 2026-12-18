//! Launch flags (port of the single-letter tmux-style flags from
//! `../cgoose/src/index.ts` + `wizard-launch.ts`).
//!
//! Only the flags that make sense for the chat-only Rust port are handled
//! here: `a` resumes the last project session, `s` opens the session picker.
//! Everything else starts a new session (chat is the default).

/// What the TUI should do right after `initialize`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupMode {
    /// Default: `session/new`.
    New,
    /// `rossii a` — resume the latest session of this project (or its
    /// rossii-managed worktrees); fall back to a new session when there is
    /// none.
    ResumeLast,
    /// `rossii s` — show the session picker before starting; a new session is
    /// created when the user picks "New Session" or cancels.
    PickSession,
}

/// Resolve the startup mode from positional arguments. Leading dashes are
/// stripped (`rossii -a` works), legacy chat pairs (`ac`/`ca`, `sc`/`cs`) and
/// the `m`/`w` prefixes (`ma`, `wa`, `ms`, `ws`) map to their base flag, like
/// in the original CLI. `a` wins over `s` when both are present.
pub fn startup_mode_from_args<I, S>(args: I) -> StartupMode
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let flags: Vec<String> = args
        .into_iter()
        .map(|arg| arg.as_ref().trim_start_matches('-').to_ascii_lowercase())
        .filter(|flag| !flag.is_empty())
        .collect();
    let has = |names: &[&str]| flags.iter().any(|flag| names.contains(&flag.as_str()));

    if has(&["a", "ma", "wa", "ac", "ca"]) {
        StartupMode::ResumeLast
    } else if has(&["s", "ms", "ws", "sc", "cs"]) {
        StartupMode::PickSession
    } else {
        StartupMode::New
    }
}
