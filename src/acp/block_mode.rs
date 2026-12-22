//! `ROSSII_ACP_BLOCKS` — how collapsible thought/tool blocks behave.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockMode {
    Live,
    Open,
    /// Like `Open`, but each individual tool call stays collapsed.
    OpenWithoutTools,
    Done,
    Closed,
}

impl BlockMode {
    pub fn as_str(self) -> &'static str {
        match self {
            BlockMode::Live => "live",
            BlockMode::Open => "open",
            BlockMode::OpenWithoutTools => "open-without-tools",
            BlockMode::Done => "done",
            BlockMode::Closed => "closed",
        }
    }
}

pub const BLOCK_MODE_ENV: &str = "ROSSII_ACP_BLOCKS";
pub const DEFAULT_BLOCK_MODE: BlockMode = BlockMode::OpenWithoutTools;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedBlockMode {
    pub mode: BlockMode,
    /// Human-readable warning when the environment value was unusable.
    pub invalid: Option<String>,
}

/// Read the mode from its raw setting, falling back to the default **with a
/// warning** — a typo must not silently change how the transcript renders.
pub fn parse_block_mode(raw: Option<&str>) -> ResolvedBlockMode {
    let value = raw.map(|s| s.trim().to_lowercase()).unwrap_or_default();
    if value.is_empty() {
        return ResolvedBlockMode {
            mode: DEFAULT_BLOCK_MODE,
            invalid: None,
        };
    }

    let mode = match value.as_str() {
        "1" | "live" | "stream" => Some(BlockMode::Live),
        "2" | "open" | "expanded" | "expand" => Some(BlockMode::Open),
        "open-without-tools" => Some(BlockMode::OpenWithoutTools),
        "3" | "done" | "finished" | "finish" | "after" => Some(BlockMode::Done),
        "4" | "closed" | "collapsed" | "collapse" => Some(BlockMode::Closed),
        _ => None,
    };

    match mode {
        Some(mode) => ResolvedBlockMode {
            mode,
            invalid: None,
        },
        None => ResolvedBlockMode {
            mode: DEFAULT_BLOCK_MODE,
            invalid: Some(format!(
                "{BLOCK_MODE_ENV}=\"{}\" is not live|open|open-without-tools|done|closed (1–4) — using {}",
                raw.unwrap_or(""),
                DEFAULT_BLOCK_MODE.as_str()
            )),
        },
    }
}

/// Whether a block starts expanded — it is streaming until it finishes.
/// `open-without-tools` expands everything except individual tool calls.
pub fn starts_expanded(mode: BlockMode) -> bool {
    matches!(
        mode,
        BlockMode::Live | BlockMode::Open | BlockMode::OpenWithoutTools
    )
}

/// Whether a block is expanded once its chunks stop arriving.
pub fn ends_expanded(mode: BlockMode) -> bool {
    matches!(
        mode,
        BlockMode::Open | BlockMode::OpenWithoutTools | BlockMode::Done
    )
}

/// Whether an individual tool call starts expanded. In `open-without-tools`
/// the tool bar stays visible while its body remains collapsed.
pub fn tool_starts_expanded(mode: BlockMode) -> bool {
    matches!(mode, BlockMode::Live | BlockMode::Open)
}

/// Whether an individual tool call is expanded once it finishes.
pub fn tool_ends_expanded(mode: BlockMode) -> bool {
    matches!(mode, BlockMode::Open | BlockMode::Done)
}
