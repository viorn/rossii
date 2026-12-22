//! Collapsible transcript blocks: state, modes and bar labels (ports of
//! `thought.ts`, `tool-call-block.ts`, `tools-group.ts`, `working-group.ts`).
//!
//! The state machine is pure: the renderer later reads the text and
//! `is_expanded()`. Automatic expanded/collapsed state follows
//! `ROSSII_ACP_BLOCKS`; a manual toggle outranks the mode.

use crate::acp::block_mode::{
    BlockMode, ends_expanded, starts_expanded, tool_ends_expanded, tool_starts_expanded,
};
use crate::util::format_char_count;

/// Status icon mapping — the icon carries the status, the bar never repeats it.
pub struct StatusIconMap {
    pub pending: &'static str,
    pub in_progress: &'static str,
    pub completed: &'static str,
    pub failed: &'static str,
}

pub const STATUS_ICON: StatusIconMap = StatusIconMap {
    pending: "⏳",
    in_progress: "🔄",
    completed: "✅",
    failed: "❌",
};

/// Icon for a tool-call status; unknown statuses fall back to 🔨.
pub fn status_icon(status: &str) -> &'static str {
    match status {
        "pending" => STATUS_ICON.pending,
        "in_progress" => STATUS_ICON.in_progress,
        "completed" => STATUS_ICON.completed,
        "failed" => STATUS_ICON.failed,
        _ => "🔨",
    }
}

// ─── Command parsing ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThoughtAction {
    Toggle,
    Expand,
    Collapse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThoughtCommand {
    pub action: ThoughtAction,
    pub all: bool,
}

/// Parse `/think [toggle|expand|collapse] [all]`.
pub fn parse_thought_command(args: &[&str]) -> Option<ThoughtCommand> {
    let mut action = ThoughtAction::Toggle;
    let mut all = false;
    for arg in args {
        match arg.to_lowercase().as_str() {
            "all" => all = true,
            "toggle" => action = ThoughtAction::Toggle,
            "expand" => action = ThoughtAction::Expand,
            "collapse" => action = ThoughtAction::Collapse,
            _ => return None,
        }
    }
    Some(ThoughtCommand { action, all })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolAction {
    Toggle,
    Expand,
    Collapse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolCommand {
    pub action: ToolAction,
    pub all: bool,
}

/// Parse `/tool [toggle|expand|collapse] [all]`.
pub fn parse_tool_command(args: &[&str]) -> Option<ToolCommand> {
    let mut action = ToolAction::Toggle;
    let mut all = false;
    for arg in args {
        match arg.to_lowercase().as_str() {
            "all" => all = true,
            "toggle" => action = ToolAction::Toggle,
            "expand" => action = ToolAction::Expand,
            "collapse" => action = ToolAction::Collapse,
            _ => return None,
        }
    }
    Some(ToolCommand { action, all })
}

// ─── ThoughtBlock ───────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ThoughtBlock {
    mode: BlockMode,
    clickable: bool,
    text: String,
    chars: usize,
    finished: bool,
    expanded: bool,
    user_toggled: bool,
}

impl ThoughtBlock {
    pub fn new(mode: BlockMode) -> Self {
        Self::with_clickable(mode, true)
    }

    pub fn with_clickable(mode: BlockMode, clickable: bool) -> Self {
        Self {
            mode,
            clickable,
            text: String::new(),
            chars: 0,
            finished: false,
            expanded: starts_expanded(mode),
            user_toggled: false,
        }
    }

    /// Append a streaming chunk to the buffer.
    pub fn append(&mut self, chunk: &str) {
        self.text.push_str(chunk);
        self.chars += chunk.chars().count();
    }

    /// Mark the block as finished: it takes the mode's resting state unless
    /// the user toggled it by hand.
    pub fn set_finished(&mut self) {
        self.finished = true;
        if !self.user_toggled {
            self.expanded = ends_expanded(self.mode);
        }
    }

    pub fn toggle(&mut self) {
        self.set_expanded(!self.expanded);
    }

    /// Expand or collapse explicitly (a user choice).
    pub fn set_expanded(&mut self, expanded: bool) {
        self.user_toggled = true;
        if self.expanded == expanded {
            return;
        }
        self.expanded = expanded;
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn char_count(&self) -> usize {
        self.chars
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn clickable(&self) -> bool {
        self.clickable
    }

    /// The single-line bar: `💭 Thinking… · 10 chars · click to collapse`.
    pub fn bar_label(&self) -> String {
        let state = if self.finished { "Thought" } else { "Thinking…" };
        let hint = self.hint(!self.expanded);
        format!(
            "💭 {state} · {} chars · {hint}",
            format_char_count(self.chars)
        )
    }

    fn hint(&self, collapsed: bool) -> &'static str {
        if self.clickable {
            if collapsed {
                "click to expand"
            } else {
                "click to collapse"
            }
        } else if collapsed {
            "/think expand"
        } else {
            "/think collapse"
        }
    }
}

// ─── ToolCallBlock ──────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ToolCallBlock {
    mode: BlockMode,
    clickable: bool,
    title: String,
    status: String,
    detail: Option<String>,
    text: String,
    chars: usize,
    finished: bool,
    expanded: bool,
    user_toggled: bool,
}

impl ToolCallBlock {
    pub fn new(mode: BlockMode) -> Self {
        Self::with_clickable(mode, true)
    }

    pub fn with_clickable(mode: BlockMode, clickable: bool) -> Self {
        Self {
            mode,
            clickable,
            title: String::new(),
            status: String::new(),
            detail: None,
            text: String::new(),
            chars: 0,
            finished: false,
            expanded: tool_starts_expanded(mode),
            user_toggled: false,
        }
    }

    pub fn set_title(&mut self, title: &str) {
        self.title = title.to_string();
    }

    pub fn set_status(&mut self, status: &str) {
        self.status = status.to_string();
    }

    /// Set the full command / path from `rawInput`. `None` keeps the
    /// title-derived detail.
    pub fn set_detail(&mut self, detail: Option<&str>) {
        if let Some(detail) = detail {
            self.detail = Some(detail.to_string());
        }
    }

    /// Replace the whole buffer — the final `content` restates the full output.
    pub fn set_content(&mut self, text: &str) {
        self.text = text.to_string();
        self.chars = text.chars().count();
    }

    /// Append a chunk to the buffer.
    pub fn append_content(&mut self, chunk: &str) {
        self.text.push_str(chunk);
        self.chars += chunk.chars().count();
    }

    pub fn set_finished(&mut self) {
        self.finished = true;
        if !self.user_toggled {
            self.expanded = tool_ends_expanded(self.mode);
        }
    }

    pub fn toggle(&mut self) {
        self.set_expanded(!self.expanded);
    }

    pub fn set_expanded(&mut self, expanded: bool) {
        self.user_toggled = true;
        if self.expanded == expanded {
            return;
        }
        self.expanded = expanded;
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn char_count(&self) -> usize {
        self.chars
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn status(&self) -> &str {
        &self.status
    }

    pub fn status_icon(&self) -> &'static str {
        status_icon(&self.status)
    }

    /// `shell · printf hi` → `shell`; goose flattens name and detail into one line.
    pub fn tool_name(&self) -> &str {
        let name = self.title.split(" · ").next().unwrap_or("");
        if name.is_empty() {
            &self.title
        } else {
            name
        }
    }

    /// The full detail when goose sent the arguments, else its truncated title.
    pub fn detail_text(&self) -> Option<String> {
        if let Some(detail) = &self.detail {
            return Some(detail.clone());
        }
        let mut parts = self.title.splitn(2, " · ");
        let _name = parts.next();
        parts.next().map(str::to_string)
    }

    /// The one-line bar: `🔄 · shell · 10 chars · click to expand`.
    pub fn bar_label(&self) -> String {
        let mut parts = vec![self.status_icon().to_string(), self.tool_name().to_string()];
        if self.chars > 0 {
            parts.push(format!("{} chars", format_char_count(self.chars)));
        }
        let hint = self.hint(!self.expanded);
        parts.push(hint.to_string());
        parts.join(" · ")
    }

    fn hint(&self, collapsed: bool) -> &'static str {
        if self.clickable {
            if collapsed {
                "click to expand"
            } else {
                "click to collapse"
            }
        } else if collapsed {
            "/tool expand"
        } else {
            "/tool collapse"
        }
    }
}

// ─── ToolsGroup ─────────────────────────────────────────────────────────────

/// Width of the tree prefix on every child line: `  ├─ ` / `  │  ` / `     `.
pub const PREFIX_WIDTH: usize = 5;

/// Aggregated statuses, in the order they are printed on the bar.
const SUMMARY_ORDER: [(&str, &str); 4] = [
    ("completed", "✅"),
    ("failed", "❌"),
    ("in_progress", "🔄"),
    ("pending", "⏳"),
];

/// `✅ 2 · ❌ 1` — only statuses that actually occur in the group.
pub fn summarize_statuses(statuses: &[&str]) -> String {
    let mut counts = std::collections::HashMap::new();
    for status in statuses {
        if status.is_empty() {
            continue;
        }
        *counts.entry(*status).or_insert(0usize) += 1;
    }
    SUMMARY_ORDER
        .iter()
        .filter_map(|(status, icon)| {
            let count = counts.get(status).copied().unwrap_or(0);
            (count > 0).then(|| format!("{icon} {count}"))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

#[derive(Debug, Clone)]
pub struct ToolsGroup {
    mode: BlockMode,
    clickable: bool,
    children: Vec<ToolCallBlock>,
    finished: bool,
    expanded: bool,
    user_toggled: bool,
}

impl ToolsGroup {
    pub fn new(mode: BlockMode) -> Self {
        Self::with_clickable(mode, true)
    }

    pub fn with_clickable(mode: BlockMode, clickable: bool) -> Self {
        Self {
            mode,
            clickable,
            children: Vec::new(),
            finished: false,
            expanded: starts_expanded(mode),
            user_toggled: false,
        }
    }

    pub fn add_child(&mut self, block: ToolCallBlock) {
        self.children.push(block);
    }

    pub fn tools(&self) -> &[ToolCallBlock] {
        &self.children
    }

    pub fn tools_mut(&mut self) -> &mut [ToolCallBlock] {
        &mut self.children
    }

    pub fn child_count(&self) -> usize {
        self.children.len()
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn set_finished(&mut self) {
        self.finished = true;
        if !self.user_toggled {
            self.expanded = ends_expanded(self.mode);
        }
    }

    pub fn toggle(&mut self) {
        self.set_expanded(!self.expanded);
    }

    pub fn set_expanded(&mut self, expanded: bool) {
        self.user_toggled = true;
        if self.expanded == expanded {
            return;
        }
        self.expanded = expanded;
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    pub fn clickable(&self) -> bool {
        self.clickable
    }

    /// `▸ Tools · 3 · ✅ 2 · ❌ 1 · click to expand`.
    pub fn bar_label(&self) -> String {
        let arrow = if self.expanded { "▾" } else { "▸" };
        let mut parts = vec![format!("{arrow} Tools · {}", self.children.len())];
        let statuses: Vec<&str> = self.children.iter().map(|t| t.status()).collect();
        let summary = summarize_statuses(&statuses);
        if !summary.is_empty() {
            parts.push(summary);
        }
        parts.push(self.hint(!self.expanded).to_string());
        parts.join(" · ")
    }

    fn hint(&self, collapsed: bool) -> &'static str {
        if self.clickable {
            if collapsed {
                "click to expand"
            } else {
                "click to collapse"
            }
        } else if collapsed {
            "/tool group expand"
        } else {
            "/tool group collapse"
        }
    }
}

// ─── WorkingGroup ───────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub enum WorkingChild {
    Thought(ThoughtBlock),
    Tools(ToolsGroup),
}

impl WorkingChild {
    pub fn as_thought(&self) -> Option<&ThoughtBlock> {
        match self {
            WorkingChild::Thought(block) => Some(block),
            WorkingChild::Tools(_) => None,
        }
    }

    pub fn as_thought_mut(&mut self) -> Option<&mut ThoughtBlock> {
        match self {
            WorkingChild::Thought(block) => Some(block),
            WorkingChild::Tools(_) => None,
        }
    }

    pub fn as_tools(&self) -> Option<&ToolsGroup> {
        match self {
            WorkingChild::Tools(group) => Some(group),
            WorkingChild::Thought(_) => None,
        }
    }

    pub fn as_tools_mut(&mut self) -> Option<&mut ToolsGroup> {
        match self {
            WorkingChild::Tools(group) => Some(group),
            WorkingChild::Thought(_) => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorkingGroup {
    mode: BlockMode,
    clickable: bool,
    children: Vec<WorkingChild>,
    finished: bool,
    expanded: bool,
    user_toggled: bool,
}

impl WorkingGroup {
    pub fn new(mode: BlockMode) -> Self {
        Self::with_clickable(mode, true)
    }

    pub fn with_clickable(mode: BlockMode, clickable: bool) -> Self {
        Self {
            mode,
            clickable,
            children: Vec::new(),
            finished: false,
            expanded: starts_expanded(mode),
            user_toggled: false,
        }
    }

    pub fn add_child(&mut self, child: WorkingChild) {
        self.children.push(child);
    }

    pub fn entries(&self) -> &[WorkingChild] {
        &self.children
    }

    pub fn entries_mut(&mut self) -> &mut [WorkingChild] {
        &mut self.children
    }

    pub fn child_count(&self) -> usize {
        self.children.len()
    }

    /// Total reasoning length across the direct thought children.
    pub fn thought_chars(&self) -> usize {
        self.children
            .iter()
            .filter_map(WorkingChild::as_thought)
            .map(ThoughtBlock::char_count)
            .sum()
    }

    /// Number of tool calls across every direct `Tools` group.
    pub fn tool_count(&self) -> usize {
        self.children
            .iter()
            .filter_map(WorkingChild::as_tools)
            .map(ToolsGroup::child_count)
            .sum()
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn set_finished(&mut self) {
        self.finished = true;
        if !self.user_toggled {
            self.expanded = ends_expanded(self.mode);
        }
    }

    pub fn toggle(&mut self) {
        self.set_expanded(!self.expanded);
    }

    pub fn set_expanded(&mut self, expanded: bool) {
        self.user_toggled = true;
        if self.expanded == expanded {
            return;
        }
        self.expanded = expanded;
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    pub fn clickable(&self) -> bool {
        self.clickable
    }

    /// `▾ Working · Thoughts: 34 chars · Tools: ✅ 2 · ❌ 1 · click to collapse`.
    pub fn bar_label(&self) -> String {
        let arrow = if self.expanded { "▾" } else { "▸" };
        let mut parts = vec![format!("{arrow} Working")];

        let thoughts = self
            .children
            .iter()
            .filter_map(WorkingChild::as_thought)
            .count();
        if thoughts > 0 {
            parts.push(format!(
                "Thoughts: {} chars",
                format_char_count(self.thought_chars())
            ));
        }

        let tool_statuses: Vec<&str> = self
            .children
            .iter()
            .filter_map(WorkingChild::as_tools)
            .flat_map(|group| group.tools().iter().map(ToolCallBlock::status))
            .collect();
        if !tool_statuses.is_empty() {
            let summary = summarize_statuses(&tool_statuses);
            if summary.is_empty() {
                parts.push(format!("Tools: {}", tool_statuses.len()));
            } else {
                parts.push(format!("Tools: {summary}"));
            }
        }

        parts.push(self.hint(!self.expanded).to_string());
        parts.join(" · ")
    }

    fn hint(&self, collapsed: bool) -> &'static str {
        if self.clickable {
            if collapsed {
                "click to expand"
            } else {
                "click to collapse"
            }
        } else if collapsed {
            "/work expand"
        } else {
            "/work collapse"
        }
    }
}
