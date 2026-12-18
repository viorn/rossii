//! Watchdog configuration for a chat turn (pure part: parsing, precedence,
//! guard decision).
//!
//!  - **idle** (`ROSSII_ACP_IDLE_TIMEOUT_MS`, default 5 min): no `session/update`
//!    from the agent for this long → cancel the turn.
//!  - **tool** (`ROSSII_ACP_TOOL_TIMEOUT_MS`, default 30 min): same while a tool
//!    call is still running.
//!  - **hard** (`ROSSII_ACP_PROMPT_TIMEOUT_MS`, default 4 h): absolute cap on a
//!    single turn, passed to `AcpClient::prompt`.
//!
//! Precedence: environment > project file > set > built-in.

pub const IDLE_TIMEOUT_ENV: &str = "ROSSII_ACP_IDLE_TIMEOUT_MS";
pub const TURN_TIMEOUT_ENV: &str = "ROSSII_ACP_PROMPT_TIMEOUT_MS";
pub const TOOL_TIMEOUT_ENV: &str = "ROSSII_ACP_TOOL_TIMEOUT_MS";

pub const DEFAULT_IDLE_TIMEOUT_MS: u64 = 5 * 60_000;
pub const DEFAULT_TURN_TIMEOUT_MS: u64 = 4 * 60 * 60_000;
pub const DEFAULT_TOOL_TIMEOUT_MS: u64 = 30 * 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeoutSource {
    Env,
    Project,
    Set,
    Default,
}

impl TimeoutSource {
    pub fn as_str(self) -> &'static str {
        match self {
            TimeoutSource::Env => "env",
            TimeoutSource::Project => "project",
            TimeoutSource::Set => "set",
            TimeoutSource::Default => "default",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverriddenTimeout {
    pub ms: u64,
    pub source: TimeoutSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTimeout {
    /// Milliseconds; `0` means "no limit".
    pub ms: u64,
    /// Human-readable warning when an environment value was unusable.
    pub invalid: Option<String>,
    pub source: TimeoutSource,
    /// The variable that supplied the value (`source == Env`).
    pub env: Option<String>,
    /// A saved value the environment is shadowing, when one is configured.
    pub overridden: Option<OverriddenTimeout>,
}

#[derive(Debug, Clone)]
pub struct TimeoutLayers {
    /// Raw environment value: plain milliseconds (None/"" = not set).
    pub env: Option<String>,
    /// Variable name for messages (`ROSSII_…` or the legacy `CGOOSE_…`).
    pub env_name: String,
    /// Value saved for this project, from `/timeout`.
    pub project: Option<u64>,
    /// Value the session set declares.
    pub set: Option<u64>,
    pub fallback_ms: u64,
}

fn saved_layer(layers: &TimeoutLayers) -> Option<(u64, TimeoutSource)> {
    if let Some(ms) = layers.project {
        return Some((ms, TimeoutSource::Project));
    }
    if let Some(ms) = layers.set {
        return Some((ms, TimeoutSource::Set));
    }
    None
}

/// Pick the effective value from the four layers.
pub fn resolve_timeout(layers: TimeoutLayers) -> ResolvedTimeout {
    let saved = saved_layer(&layers);
    let fallback = match saved {
        Some((ms, source)) => ResolvedTimeout {
            ms,
            invalid: None,
            source,
            env: None,
            overridden: None,
        },
        None => ResolvedTimeout {
            ms: layers.fallback_ms,
            invalid: None,
            source: TimeoutSource::Default,
            env: None,
            overridden: None,
        },
    };

    let raw = layers
        .env
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(raw) = raw else {
        return fallback;
    };

    match raw.parse::<f64>() {
        Ok(parsed) if parsed.is_finite() && parsed >= 0.0 => ResolvedTimeout {
            ms: parsed.round() as u64,
            invalid: None,
            source: TimeoutSource::Env,
            env: Some(layers.env_name),
            overridden: saved.map(|(ms, source)| OverriddenTimeout { ms, source }),
        },
        _ => {
            let mut resolved = fallback;
            resolved.invalid = Some(format!(
                "{}=\"{}\" is not a non-negative number — ignored, using {}",
                layers.env_name,
                layers.env.as_deref().unwrap_or(""),
                format_duration(resolved.ms)
            ));
            resolved
        }
    }
}

/// Single-layer resolve (environment or default).
pub fn resolve_timeout_ms(
    raw: Option<&str>,
    fallback_ms: u64,
    env_name: &str,
) -> ResolvedTimeout {
    resolve_timeout(TimeoutLayers {
        env: raw.map(str::to_string),
        env_name: env_name.to_string(),
        project: None,
        set: None,
        fallback_ms,
    })
}

/// `0` → "off", `300000` → "5m", `5400000` → "1h 30m", `45000` → "45s".
pub fn format_duration(ms: u64) -> String {
    if ms == 0 {
        return "off".into();
    }
    if ms >= 3_600_000 {
        let hours = ms / 3_600_000;
        let minutes = ((ms % 3_600_000) as f64 / 60_000.0).round() as u64;
        return if minutes > 0 {
            format!("{hours}h {minutes}m")
        } else {
            format!("{hours}h")
        };
    }
    if ms >= 60_000 {
        let minutes = ms / 60_000;
        let seconds = ((ms % 60_000) as f64 / 1000.0).round() as u64;
        return if seconds > 0 {
            format!("{minutes}m {seconds}s")
        } else {
            format!("{minutes}m")
        };
    }
    if ms >= 1000 {
        return format!("{}s", (ms as f64 / 1000.0).round() as u64);
    }
    format!("{ms}ms")
}

/// One line about an effective value and its origin, for `/timeout` and `doctor`.
pub fn describe_timeout(resolved: &ResolvedTimeout) -> String {
    let value = format_duration(resolved.ms);
    if resolved.source == TimeoutSource::Env {
        let ignored = match &resolved.overridden {
            Some(overridden) if overridden.ms != resolved.ms => format!(
                "; {} {} is ignored",
                overridden.source.as_str(),
                format_duration(overridden.ms)
            ),
            _ => String::new(),
        };
        return format!(
            "{value} (env {}{ignored})",
            resolved.env.as_deref().unwrap_or("")
        );
    }
    format!("{value} ({})", resolved.source.as_str())
}

fn is_decimal_number(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let mut parts = text.split('.');
    let Some(head) = parts.next() else {
        return false;
    };
    if head.is_empty() || !head.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(tail) => {
            !tail.is_empty()
                && tail.bytes().all(|b| b.is_ascii_digit())
                && parts.next().is_none()
        }
    }
}

/// Parse one timeout value: `off`, `90s`, `30m`, `2h`, `600000` (plain ms).
/// Units are required for anything but milliseconds.
pub fn parse_timeout_spec(raw: &str) -> Result<u64, String> {
    let text = raw.trim().to_lowercase();
    if text.is_empty() {
        return Err(
            "expected a value: 90s, 30m, 2h, 600000 (milliseconds) or off".into(),
        );
    }
    if matches!(text.as_str(), "off" | "none" | "no" | "never") {
        return Ok(0);
    }

    for (suffix, factor) in [
        ("ms", 1.0_f64),
        ("s", 1000.0),
        ("m", 60_000.0),
        ("h", 3_600_000.0),
    ] {
        if let Some(number) = text.strip_suffix(suffix) {
            if is_decimal_number(number) {
                let value: f64 = number
                    .parse()
                    .map_err(|_| format!("invalid timeout: {}", raw.trim()))?;
                return Ok((value * factor).round() as u64);
            }
        }
    }
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(value) = text.parse::<u64>() {
            return Ok(value);
        }
    }

    Err(format!(
        "\"{}\" is not a timeout — use 90s, 30m, 2h, 600000 (ms), off or reset",
        raw.trim()
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeoutKind {
    Idle,
    Tool,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeoutAction {
    Show,
    Set,
    Reset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeoutCommand {
    pub kind: TimeoutKind,
    pub action: TimeoutAction,
    /// New value in milliseconds (`action == Set`).
    pub ms: Option<u64>,
}

/// Parse `/timeout` arguments.
pub fn parse_timeout_command(args: &[String]) -> Result<TimeoutCommand, String> {
    if args.is_empty() {
        return Ok(TimeoutCommand {
            kind: TimeoutKind::Both,
            action: TimeoutAction::Show,
            ms: None,
        });
    }

    let head = args[0].to_lowercase();

    if head == "reset" {
        let target = args.get(1).map(|s| s.to_lowercase());
        return match target.as_deref() {
            None => Ok(TimeoutCommand {
                kind: TimeoutKind::Both,
                action: TimeoutAction::Reset,
                ms: None,
            }),
            Some("idle") => Ok(TimeoutCommand {
                kind: TimeoutKind::Idle,
                action: TimeoutAction::Reset,
                ms: None,
            }),
            Some("tool") => Ok(TimeoutCommand {
                kind: TimeoutKind::Tool,
                action: TimeoutAction::Reset,
                ms: None,
            }),
            Some(_) => Err(format!(
                "/timeout reset takes \"idle\" or \"tool\", not \"{}\"",
                args[1]
            )),
        };
    }

    if head == "idle" || head == "tool" {
        if args.len() < 2 {
            return Err(format!(
                "/timeout {head} needs a value (90s, 30m, 2h, 600000, off)"
            ));
        }
        let ms = parse_timeout_spec(&args[1..].join(" "))?;
        let kind = if head == "idle" {
            TimeoutKind::Idle
        } else {
            TimeoutKind::Tool
        };
        return Ok(TimeoutCommand {
            kind,
            action: TimeoutAction::Set,
            ms: Some(ms),
        });
    }

    let ms = parse_timeout_spec(&args.join(" "))?;
    Ok(TimeoutCommand {
        kind: TimeoutKind::Idle,
        action: TimeoutAction::Set,
        ms: Some(ms),
    })
}

#[derive(Debug, Clone)]
pub struct IdleGuardInput {
    pub now: u64,
    pub last_activity: u64,
    pub busy: bool,
    pub has_session: bool,
    pub exiting: bool,
    pub agent_dead: bool,
    pub cancel_requested: bool,
    /// The user owes us an answer (permission prompt or open menu).
    pub awaiting_user: bool,
    /// Name of a tool call that has not finished yet, else `None`.
    pub running_tool: Option<String>,
    pub idle_ms: u64,
    pub tool_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdleGuardDecision {
    Wait,
    Cancel { reason: String },
}

/// Decide what the idle watchdog does on one tick.
pub fn plan_idle_action(input: &IdleGuardInput) -> IdleGuardDecision {
    if !input.busy || !input.has_session {
        return IdleGuardDecision::Wait;
    }
    if input.exiting || input.agent_dead || input.cancel_requested {
        return IdleGuardDecision::Wait;
    }
    if input.awaiting_user {
        return IdleGuardDecision::Wait;
    }

    let silent_ms = input.now.saturating_sub(input.last_activity);

    if let Some(tool) = &input.running_tool {
        if input.tool_ms == 0 || silent_ms < input.tool_ms {
            return IdleGuardDecision::Wait;
        }
        return IdleGuardDecision::Cancel {
            reason: format!(
                "tool \"{tool}\" produced no output for {} — cancelling the turn",
                format_duration(silent_ms)
            ),
        };
    }

    if input.idle_ms == 0 || silent_ms < input.idle_ms {
        return IdleGuardDecision::Wait;
    }
    IdleGuardDecision::Cancel {
        reason: format!(
            "no agent activity for {} — cancelling the turn",
            format_duration(silent_ms)
        ),
    }
}
