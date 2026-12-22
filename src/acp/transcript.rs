//! Streaming transcript state and session-update rendering (port of
//! `chat-stream.ts`): answers, thoughts, tool calls, `Working` segments, turn
//! separators, `/think` / `/tool` / `/work` toggles and loader phases.
//!
//! Everything here is pure state — the TUI layer later renders the entries.

use std::collections::HashMap;

use serde_json::Value;

use crate::acp::block_mode::BlockMode;
use crate::acp::blocks::{
    ThoughtAction, ThoughtBlock, ToolAction, ToolCallBlock, ToolsGroup, WorkingChild, WorkingGroup,
    parse_thought_command, parse_tool_command,
};
use crate::acp::chat_context::{answer_label, format_cost};
pub use crate::acp::loader::CANCELLING;
use crate::acp::loader::{loader_message, turn_hint};
use crate::acp::slash_commands::{GooseCommand, parse_available_commands};
use crate::acp::steer::{RunIdMeta, active_run_id_from_meta};
use crate::acp::token_speed::{SPEED_REFRESH_MS, tokens_per_second};
use crate::acp::tool_content::{tool_call_payload, tool_detail_from_raw_input};

/// Whitespace and zero-width characters that carry no visible answer.
fn is_invisible(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{feff}')
}

/// Does this chunk contain anything a reader would see?
pub fn has_visible_answer_text(text: &str) -> bool {
    text.chars().any(|ch| !is_invisible(ch))
}

/// A `tool_call_update` that carries only labels/metadata for an existing
/// call (goose's LLM title enrichment, `toolChainSummary`): no status, no
/// content, no `rawInput` and no `_meta.toolNotification`.
fn is_metadata_only_tool_update(update: &Value) -> bool {
    update.get("status").is_none()
        && update.get("content").is_none()
        && update.get("rawInput").is_none()
        && update
            .get("_meta")
            .and_then(|meta| meta.get("toolNotification"))
            .is_none()
}

/// The current agent answer block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerState {
    pub label: String,
    pub text: String,
    pub chars: usize,
    pub elapsed_ms: Option<u64>,
}

/// One root child of the transcript.
#[derive(Debug, Clone)]
pub enum Entry {
    TurnSeparator { time_ms: i64 },
    UserLine { text: String },
    Answer(AnswerState),
    Working(WorkingGroup),
    Notice(String),
    /// Provisional steering line: shown while a steer request is in flight or
    /// queued, removed once goose delivers it (or the turn abandons it).
    Steer {
        id: u64,
        text: String,
        acked: bool,
    },
}

/// What a rendered transcript line toggles when clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickTarget {
    Working { entry: usize },
    Thought { entry: usize, child: usize },
    Tools { entry: usize, child: usize },
    Tool { entry: usize, child: usize, tool: usize },
}

#[derive(Debug, Clone, Default)]
struct UsageFields {
    used: String,
    size: String,
    cost: String,
}

#[derive(Debug, Clone, Copy)]
struct ToolLocation {
    entry: usize,
    group: usize,
    tool: usize,
}

/// Streaming conversation state.
#[derive(Debug, Clone)]
pub struct Transcript {
    entries: Vec<Entry>,
    block_mode: BlockMode,
    clickable: bool,

    // Core flags
    busy: bool,
    cancel_requested: bool,
    loader_phase: String,
    steering_enabled: bool,
    steer_supported: bool,

    // Session info (survives `reset`)
    session_title: Option<String>,
    active_run_id: Option<String>,
    goose_commands: Vec<GooseCommand>,
    config_options: Option<Vec<Value>>,

    // Timing / speed
    now_ms: i64,
    last_agent_activity: i64,
    stream_started_at: Option<i64>,
    stream_chars: usize,
    tokens_per_sec: Option<f64>,
    speed_shown_at: i64,
    usage_part: String,
    usage_fields: Option<UsageFields>,

    // Answer streaming
    pending_answer: String,
    current_message_id: Option<String>,
    answer_entry: Option<usize>,
    answer_chars: usize,
    answer_wait_started_at: Option<i64>,
    answer_elapsed_ms: Option<u64>,

    // Provisional steer lines
    next_steer_id: u64,

    // User line merging
    turns_started: usize,
    user_line: Option<usize>,
    user_buffer: String,
    user_message_id: Option<String>,

    // Working / tool tree locations
    work_groups: Vec<usize>,
    tool_groups: Vec<(usize, usize)>,
    tool_order: Vec<ToolLocation>,
    tool_locations: HashMap<String, ToolLocation>,
    current_work: Option<usize>,
    current_thought: Option<(usize, usize)>,
    current_tool_group: Option<usize>,
}

impl Transcript {
    pub fn new(block_mode: BlockMode) -> Self {
        Self::with_clickable(block_mode, true)
    }

    pub fn with_clickable(block_mode: BlockMode, clickable: bool) -> Self {
        Self {
            entries: Vec::new(),
            block_mode,
            clickable,
            busy: false,
            cancel_requested: false,
            loader_phase: String::new(),
            steering_enabled: true,
            steer_supported: true,
            session_title: None,
            active_run_id: None,
            goose_commands: Vec::new(),
            config_options: None,
            now_ms: 0,
            last_agent_activity: 0,
            stream_started_at: None,
            stream_chars: 0,
            tokens_per_sec: None,
            speed_shown_at: 0,
            usage_part: String::new(),
            usage_fields: None,
            pending_answer: String::new(),
            current_message_id: None,
            answer_entry: None,
            answer_chars: 0,
            answer_wait_started_at: None,
            answer_elapsed_ms: None,
            next_steer_id: 0,
            turns_started: 0,
            user_line: None,
            user_buffer: String::new(),
            user_message_id: None,
            work_groups: Vec::new(),
            tool_groups: Vec::new(),
            tool_order: Vec::new(),
            tool_locations: HashMap::new(),
            current_work: None,
            current_thought: None,
            current_tool_group: None,
        }
    }

    // ─── Accessors ──────────────────────────────────────────────────────────

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Toggle the block a left click on that line points at. Returns `true`
    /// when the target exists and was toggled.
    pub fn toggle_at(&mut self, target: ClickTarget) -> bool {
        match target {
            ClickTarget::Working { entry } => match self.entries.get_mut(entry) {
                Some(Entry::Working(work)) => {
                    work.toggle();
                    true
                }
                _ => false,
            },
            ClickTarget::Thought { entry, child } => match self.entries.get_mut(entry) {
                Some(Entry::Working(work)) => match work.entries_mut().get_mut(child) {
                    Some(WorkingChild::Thought(block)) => {
                        block.toggle();
                        true
                    }
                    _ => false,
                },
                _ => false,
            },
            ClickTarget::Tools { entry, child } => match self.entries.get_mut(entry) {
                Some(Entry::Working(work)) => match work.entries_mut().get_mut(child) {
                    Some(WorkingChild::Tools(group)) => {
                        group.toggle();
                        true
                    }
                    _ => false,
                },
                _ => false,
            },
            ClickTarget::Tool {
                entry,
                child,
                tool,
            } => match self.entries.get_mut(entry) {
                Some(Entry::Working(work)) => match work.entries_mut().get_mut(child) {
                    Some(WorkingChild::Tools(group)) => {
                        match group.tools_mut().get_mut(tool) {
                            Some(block) => {
                                block.toggle();
                                true
                            }
                            None => false,
                        }
                    }
                    _ => false,
                },
                _ => false,
            },
        }
    }

    pub fn set_now(&mut self, ms: i64) {
        self.now_ms = ms;
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn set_cancel_requested(&mut self, value: bool) {
        self.cancel_requested = value;
    }

    pub fn cancel_requested(&self) -> bool {
        self.cancel_requested
    }

    /// The title of the first tool call that has not finished yet, if any.
    pub fn running_tool_name(&self) -> Option<String> {
        for index in 0..self.tool_order.len() {
            let block = self.tool_block(index);
            if !block.is_finished() {
                let title = block.title();
                return Some(if title.is_empty() {
                    "tool".to_string()
                } else {
                    title.to_string()
                });
            }
        }
        None
    }

    pub fn set_answer_wait_started_at(&mut self, at: Option<i64>) {
        self.answer_wait_started_at = at;
    }

    pub fn last_agent_activity(&self) -> i64 {
        self.last_agent_activity
    }

    pub fn loader_phase(&self) -> &str {
        &self.loader_phase
    }

    pub fn loader_message(&self) -> String {
        loader_message(&self.loader_phase)
    }

    /// Placeholder for the empty composer while a turn is running: the turn's
    /// keyboard hints, hidden while cancelling (the spinner owns that state).
    pub fn composer_hint(&self) -> &'static str {
        if !self.busy || self.loader_phase == CANCELLING {
            return "";
        }
        turn_hint(self.steering_enabled, self.steer_supported)
    }

    pub fn set_steering_enabled(&mut self, enabled: bool) {
        self.steering_enabled = enabled;
    }

    pub fn set_steer_supported(&mut self, supported: bool) {
        self.steer_supported = supported;
    }

    pub fn steer_supported(&self) -> bool {
        self.steer_supported
    }

    pub fn add_steer_line(&mut self, text: &str) -> u64 {
        let id = self.next_steer_id;
        self.next_steer_id += 1;
        self.entries.push(Entry::Steer {
            id,
            text: text.to_string(),
            acked: false,
        });
        id
    }

    pub fn mark_steer_acked(&mut self, id: u64) -> bool {
        if let Some(Entry::Steer { acked, .. }) = self
            .entries
            .iter_mut()
            .find(|entry| matches!(entry, Entry::Steer { id: entry_id, .. } if *entry_id == id))
        {
            if *acked {
                return false;
            }
            *acked = true;
            return true;
        }
        false
    }

    pub fn remove_steer_line(&mut self, id: u64) -> bool {
        let Some(index) = self
            .entries
            .iter()
            .position(|entry| matches!(entry, Entry::Steer { id: entry_id, .. } if *entry_id == id))
        else {
            return false;
        };
        self.remove_entry_at(index);
        true
    }

    /// Remove an entry and keep every stored entry index in sync.
    fn remove_entry_at(&mut self, index: usize) {
        self.entries.remove(index);
        let shift = |value: &mut usize| {
            if *value > index {
                *value -= 1;
            }
        };
        if let Some(answer) = &mut self.answer_entry {
            shift(answer);
        }
        if let Some(user) = &mut self.user_line {
            shift(user);
        }
        for work in &mut self.work_groups {
            shift(work);
        }
        for (entry, _) in &mut self.tool_groups {
            shift(entry);
        }
        for location in &mut self.tool_order {
            shift(&mut location.entry);
        }
    }

    pub fn tokens_per_sec(&self) -> Option<f64> {
        self.tokens_per_sec
    }

    pub fn usage_part(&self) -> &str {
        &self.usage_part
    }

    /// Replace the context limit shown in the usage part without touching the
    /// used tokens or cost. Starts at `0 used` when no `usage_update` arrived.
    pub fn set_usage_size(&mut self, size: u64) {
        let fields = self.usage_fields.get_or_insert_with(|| UsageFields {
            used: "0".into(),
            size: String::new(),
            cost: String::new(),
        });
        fields.size = size.to_string();
        self.render_usage_part();
    }

    /// Drop the whole usage part (e.g. after a model switch whose limit is
    /// unknown: the old number belongs to another model).
    pub fn clear_usage(&mut self) {
        self.usage_fields = None;
        self.usage_part.clear();
    }

    fn render_usage_part(&mut self) {
        self.usage_part = match &self.usage_fields {
            Some(fields) => format!("tokens {}/{}{}", fields.used, fields.size, fields.cost),
            None => String::new(),
        };
    }

    pub fn pending_answer(&self) -> &str {
        &self.pending_answer
    }

    pub fn answer_entry_index(&self) -> Option<usize> {
        self.answer_entry
    }

    pub fn turns_started(&self) -> usize {
        self.turns_started
    }

    pub fn session_title(&self) -> Option<&str> {
        self.session_title.as_deref()
    }

    pub fn active_run_id(&self) -> Option<&str> {
        self.active_run_id.as_deref()
    }

    pub fn goose_commands(&self) -> &[GooseCommand] {
        &self.goose_commands
    }

    pub fn config_options(&self) -> Option<&[Value]> {
        self.config_options.as_deref()
    }

    pub fn work_group_count(&self) -> usize {
        self.work_groups.len()
    }

    pub fn work_group(&self, index: usize) -> &WorkingGroup {
        let entry = self.work_groups[index];
        match &self.entries[entry] {
            Entry::Working(work) => work,
            _ => unreachable!("work group location points at a working entry"),
        }
    }

    pub fn work_group_mut(&mut self, index: usize) -> &mut WorkingGroup {
        let entry = self.work_groups[index];
        match &mut self.entries[entry] {
            Entry::Working(work) => work,
            _ => unreachable!("work group location points at a working entry"),
        }
    }

    pub fn current_work_group(&self) -> Option<&WorkingGroup> {
        self.current_work.map(|index| self.work_group(index))
    }

    pub fn current_work_group_index(&self) -> Option<usize> {
        self.current_work
    }

    pub fn current_tool_group(&self) -> Option<&ToolsGroup> {
        self.current_tool_group.map(|index| self.tool_group(index))
    }

    pub fn current_tool_group_index(&self) -> Option<usize> {
        self.current_tool_group
    }

    pub fn current_thought(&self) -> Option<&ThoughtBlock> {
        let (work, child) = self.current_thought?;
        let entry = self.work_groups[work];
        match &self.entries[entry] {
            Entry::Working(group) => group.entries()[child].as_thought(),
            _ => None,
        }
    }

    pub fn tool_group_count(&self) -> usize {
        self.tool_groups.len()
    }

    pub fn tool_group(&self, index: usize) -> &ToolsGroup {
        let (entry, child) = self.tool_groups[index];
        self.work_child(entry, child)
    }

    pub fn tool_group_mut(&mut self, index: usize) -> &mut ToolsGroup {
        let (entry, child) = self.tool_groups[index];
        self.work_child_mut(entry, child)
    }

    pub fn tool_block_count(&self) -> usize {
        self.tool_order.len()
    }

    pub fn tool_block(&self, index: usize) -> &ToolCallBlock {
        let location = self.tool_order[index];
        self.block_at(location)
    }

    pub fn tool_block_mut(&mut self, index: usize) -> &mut ToolCallBlock {
        let location = self.tool_order[index];
        self.block_at_mut(location)
    }

    pub fn tool_block_by_id(&self, id: &str) -> Option<&ToolCallBlock> {
        let location = *self.tool_locations.get(id)?;
        Some(self.block_at(location))
    }

    /// All thought blocks in conversation order.
    pub fn thought_count(&self) -> usize {
        self.thought_targets().len()
    }

    pub fn thought(&self, index: usize) -> &ThoughtBlock {
        let (work, child) = self.thought_targets()[index];
        let entry = self.work_groups[work];
        match &self.entries[entry] {
            Entry::Working(group) => group.entries()[child]
                .as_thought()
                .expect("thought target"),
            _ => unreachable!(),
        }
    }

    fn work_child(&self, entry: usize, child: usize) -> &ToolsGroup {
        match &self.entries[entry] {
            Entry::Working(group) => group.entries()[child]
                .as_tools()
                .expect("tool group location"),
            _ => unreachable!("tool group location points at a working entry"),
        }
    }

    fn work_child_mut(&mut self, entry: usize, child: usize) -> &mut ToolsGroup {
        match &mut self.entries[entry] {
            Entry::Working(group) => group.entries_mut()[child]
                .as_tools_mut()
                .expect("tool group location"),
            _ => unreachable!("tool group location points at a working entry"),
        }
    }

    fn block_at(&self, location: ToolLocation) -> &ToolCallBlock {
        &self.work_child(location.entry, self.tool_groups[location.group].1).tools()[location.tool]
    }

    fn block_at_mut(&mut self, location: ToolLocation) -> &mut ToolCallBlock {
        let (entry, child) = self.tool_groups[location.group];
        &mut self.work_child_mut(entry, child).tools_mut()[location.tool]
    }

    fn thought_targets(&self) -> Vec<(usize, usize)> {
        let mut targets = Vec::new();
        for (work_index, &entry) in self.work_groups.iter().enumerate() {
            if let Entry::Working(group) = &self.entries[entry] {
                for (child_index, child) in group.entries().iter().enumerate() {
                    if matches!(child, WorkingChild::Thought(_)) {
                        targets.push((work_index, child_index));
                    }
                }
            }
        }
        targets
    }

    fn push_notice(&mut self, text: impl Into<String>) {
        self.entries.push(Entry::Notice(text.into()));
    }

    /// Public notice entry (warnings, help, local command output).
    pub fn notice(&mut self, text: impl Into<String>) {
        self.push_notice(text);
    }

    pub fn set_config_options(&mut self, options: &[Value]) {
        self.config_options = Some(options.to_vec());
    }

    pub fn set_session_title(&mut self, title: &str) {
        self.session_title = Some(title.to_string());
    }

    /// Begin a user-initiated turn: busy/thinking state, the turn separator
    /// (before every turn, including the first) and the user's line.
    pub fn begin_prompt(&mut self, text: &str) {
        self.busy = true;
        self.cancel_requested = false;
        self.last_agent_activity = self.now_ms;
        self.answer_wait_started_at = Some(self.now_ms);
        self.answer_elapsed_ms = None;
        self.close_thought();
        self.close_message();
        self.close_working_segment();
        self.close_tool_blocks();
        self.close_user();
        self.begin_turn();
        self.entries.push(Entry::UserLine {
            text: text.to_string(),
        });
        self.loader_phase = "thinking…".to_string();
    }

    /// The prompt request has settled (response or error): clear busy and
    /// close all streaming blocks.
    pub fn finish_prompt(&mut self) {
        self.busy = false;
        self.cancel_requested = false;
        self.close_user();
        self.close_thought();
        self.close_message();
        self.close_working_segment();
        self.close_tool_blocks();
        self.end_stream_burst();
    }

    // ─── Streaming helpers ──────────────────────────────────────────────────

    pub fn set_loader_phase(&mut self, phase: &str) {
        if !self.busy || self.cancel_requested {
            return;
        }
        if self.loader_phase == CANCELLING || self.loader_phase == phase {
            return;
        }
        self.loader_phase = phase.to_string();
    }

    pub fn set_loader_cancelling(&mut self) {
        self.loader_phase = CANCELLING.to_string();
    }

    pub fn flush_stream(&mut self, _force: bool) {
        if let Some(index) = self.answer_entry {
            let label = answer_label(self.answer_chars, self.answer_elapsed_ms);
            if let Entry::Answer(answer) = &mut self.entries[index] {
                answer.label = label;
                answer.elapsed_ms = self.answer_elapsed_ms;
            }
        }
    }

    pub fn flush_thought(&mut self) {
        // The block holds its live text; the render frame is throttled by the TUI.
    }

    /// Count a streamed output chunk towards the live speed estimate.
    pub fn note_streamed_output(&mut self, chars: usize) {
        if chars == 0 {
            return;
        }
        let now = self.now_ms;
        if self.stream_started_at.is_none() {
            self.stream_started_at = Some(now);
            self.stream_chars = 0;
        }
        self.stream_chars += chars;
        let elapsed = (now - self.stream_started_at.unwrap_or(now)).max(0) as f64;
        let Some(tps) = tokens_per_second(self.stream_chars as f64, elapsed) else {
            return;
        };
        self.tokens_per_sec = Some(tps);
        if now - self.speed_shown_at < SPEED_REFRESH_MS as i64 {
            return;
        }
        self.speed_shown_at = now;
        // The status line reads `tokens_per_sec` when it repaints.
    }

    /// The burst is over: the measured figure stays, the window is discarded.
    pub fn end_stream_burst(&mut self) {
        self.stream_started_at = None;
        self.stream_chars = 0;
        self.speed_shown_at = 0;
    }

    // ─── Close helpers ──────────────────────────────────────────────────────

    pub fn close_thought(&mut self) {
        let Some((work, child)) = self.current_thought.take() else {
            return;
        };
        let entry = self.work_groups[work];
        if let Entry::Working(group) = &mut self.entries[entry] {
            if let Some(WorkingChild::Thought(block)) = group.entries_mut().get_mut(child) {
                block.set_finished();
            }
        }
    }

    pub fn close_tool_group(&mut self) {
        let Some(group_index) = self.current_tool_group.take() else {
            return;
        };
        let (entry, child) = self.tool_groups[group_index];
        self.work_child_mut(entry, child).set_finished();
    }

    pub fn close_work_group(&mut self) {
        let Some(work_index) = self.current_work.take() else {
            return;
        };
        let entry = self.work_groups[work_index];
        if let Entry::Working(group) = &mut self.entries[entry] {
            group.set_finished();
        }
    }

    /// Close both working layers (tool group + `Working` node).
    pub fn close_working_segment(&mut self) {
        self.close_tool_group();
        self.close_work_group();
    }

    pub fn close_tool_blocks(&mut self) {
        for index in 0..self.tool_order.len() {
            let location = self.tool_order[index];
            let block = self.block_at_mut(location);
            if !block.is_finished() {
                block.set_finished();
            }
        }
    }

    pub fn close_user(&mut self) {
        self.user_line = None;
        self.user_buffer.clear();
        self.user_message_id = None;
    }

    pub fn close_message(&mut self) {
        if self.answer_entry.is_some() {
            self.flush_stream(true);
            self.answer_entry = None;
        }
        self.answer_chars = 0;
        self.answer_elapsed_ms = None;
        self.pending_answer.clear();
        self.current_message_id = None;
    }

    /// Wipe the transcript and every per-conversation streaming ref.
    pub fn reset(&mut self) {
        self.current_thought = None;
        self.end_stream_burst();
        self.tokens_per_sec = None;
        self.clear_usage();
        self.answer_entry = None;
        self.answer_chars = 0;
        self.answer_elapsed_ms = None;
        self.answer_wait_started_at = None;
        self.pending_answer.clear();
        self.current_message_id = None;
        self.user_line = None;
        self.user_buffer.clear();
        self.user_message_id = None;
        self.work_groups.clear();
        self.tool_groups.clear();
        self.tool_order.clear();
        self.tool_locations.clear();
        self.current_work = None;
        self.current_tool_group = None;
        self.turns_started = 0;
        self.entries.clear();
    }

    // ─── Tree creation ──────────────────────────────────────────────────────

    fn ensure_work_group(&mut self) -> usize {
        if let Some(index) = self.current_work {
            return index;
        }
        let entry = self.entries.len();
        self.entries.push(Entry::Working(WorkingGroup::with_clickable(
            self.block_mode,
            self.clickable,
        )));
        self.work_groups.push(entry);
        let index = self.work_groups.len() - 1;
        self.current_work = Some(index);
        index
    }

    fn ensure_tool_group(&mut self) -> usize {
        if let Some(index) = self.current_tool_group {
            return index;
        }
        let work_index = self.ensure_work_group();
        let entry = self.work_groups[work_index];
        let group = ToolsGroup::with_clickable(self.block_mode, self.clickable);
        let child = match &mut self.entries[entry] {
            Entry::Working(work) => {
                work.add_child(WorkingChild::Tools(group));
                work.child_count() - 1
            }
            _ => unreachable!(),
        };
        self.tool_groups.push((entry, child));
        let index = self.tool_groups.len() - 1;
        self.current_tool_group = Some(index);
        index
    }

    /// Open a new turn: draw the separator and count the turn. Every turn
    /// gets one, including the first of a session.
    fn begin_turn(&mut self) {
        self.entries.push(Entry::TurnSeparator {
            time_ms: self.now_ms,
        });
        self.turns_started += 1;
    }

    // ─── Toggle commands ────────────────────────────────────────────────────

    /// Ctrl+T: collapse every block when any top-level `Working` segment is
    /// expanded, otherwise expand every layer (Working, thoughts, tool
    /// groups and individual tool calls). Visibility is decided by the
    /// top-level segments, so manually collapsed bars with still-expanded
    /// children count as collapsed.
    pub fn toggle_all_blocks(&mut self) {
        let collapse = self.work_groups.iter().any(|&entry| {
            matches!(&self.entries[entry], Entry::Working(work) if work.is_expanded())
        });
        let expanded = !collapse;
        for entry in &mut self.entries {
            let Entry::Working(work) = entry else {
                continue;
            };
            work.set_expanded(expanded);
            for child in work.entries_mut() {
                match child {
                    WorkingChild::Thought(block) => block.set_expanded(expanded),
                    WorkingChild::Tools(group) => {
                        group.set_expanded(expanded);
                        for tool in group.tools_mut() {
                            tool.set_expanded(expanded);
                        }
                    }
                }
            }
        }
    }

    pub fn toggle_all_thoughts(&mut self, args: &[&str]) {
        let Some(command) = parse_thought_command(args) else {
            self.push_notice("⚠ Usage: /think [toggle|expand|collapse] [all]");
            return;
        };
        let blocks = self.thought_targets();
        if blocks.is_empty() {
            self.push_notice("No thoughts in this conversation yet.");
            return;
        }
        let targets: Vec<(usize, usize)> = if command.all {
            blocks
        } else {
            vec![*blocks.last().unwrap()]
        };
        for (work, child) in targets {
            if command.action == ThoughtAction::Collapse {
                let entry = self.work_groups[work];
                if let Entry::Working(group) = &mut self.entries[entry] {
                    if let Some(WorkingChild::Thought(block)) = group.entries_mut().get_mut(child) {
                        block.set_expanded(false);
                    }
                }
                continue;
            }
            if !self.work_group(work).is_expanded() {
                self.work_group_mut(work).set_expanded(true);
            }
            let entry = self.work_groups[work];
            if let Entry::Working(group) = &mut self.entries[entry] {
                if let Some(WorkingChild::Thought(block)) = group.entries_mut().get_mut(child) {
                    match command.action {
                        ThoughtAction::Expand => block.set_expanded(true),
                        ThoughtAction::Toggle | ThoughtAction::Collapse => block.toggle(),
                    }
                }
            }
        }
    }

    pub fn toggle_all_tools(&mut self, args: &[&str]) {
        if args.first() == Some(&"group") {
            self.toggle_all_tool_groups(&args[1..]);
            return;
        }
        let Some(command) = parse_tool_command(args) else {
            self.push_notice(
                "⚠ Usage: /tool [toggle|expand|collapse] [all] · /tool group [toggle|expand|collapse] [all]",
            );
            return;
        };
        if self.tool_order.is_empty() {
            self.push_notice("No tool calls in this conversation yet.");
            return;
        }
        let targets: Vec<ToolLocation> = if command.all {
            self.tool_order.clone()
        } else {
            vec![*self.tool_order.last().unwrap()]
        };
        for location in targets {
            if command.action == ToolAction::Collapse {
                self.block_at_mut(location).set_expanded(false);
                continue;
            }
            self.reveal_tool_group(location.group);
            let block = self.block_at_mut(location);
            match command.action {
                ToolAction::Expand => block.set_expanded(true),
                ToolAction::Toggle | ToolAction::Collapse => block.toggle(),
            }
        }
    }

    fn toggle_all_tool_groups(&mut self, args: &[&str]) {
        let Some(command) = parse_tool_command(args) else {
            self.push_notice("⚠ Usage: /tool group [toggle|expand|collapse] [all]");
            return;
        };
        if self.tool_groups.is_empty() {
            self.push_notice("No tool groups in this conversation yet.");
            return;
        }
        let targets: Vec<usize> = if command.all {
            (0..self.tool_groups.len()).collect()
        } else {
            vec![self.tool_groups.len() - 1]
        };
        for group_index in targets {
            if command.action == ToolAction::Collapse {
                self.tool_group_mut(group_index).set_expanded(false);
                continue;
            }
            let entry = self.tool_groups[group_index].0;
            self.reveal_work_for_entry(entry);
            let group = self.tool_group_mut(group_index);
            match command.action {
                ToolAction::Expand => group.set_expanded(true),
                ToolAction::Toggle | ToolAction::Collapse => group.toggle(),
            }
        }
    }

    pub fn toggle_all_work(&mut self, args: &[&str]) {
        let Some(command) = parse_tool_command(args) else {
            self.push_notice("⚠ Usage: /work [toggle|expand|collapse] [all]");
            return;
        };
        if self.work_groups.is_empty() {
            self.push_notice("No working segments in this conversation yet.");
            return;
        }
        let targets: Vec<usize> = if command.all {
            (0..self.work_groups.len()).collect()
        } else {
            vec![self.work_groups.len() - 1]
        };
        for work_index in targets {
            let group = self.work_group_mut(work_index);
            match command.action {
                ToolAction::Expand => group.set_expanded(true),
                ToolAction::Collapse => group.set_expanded(false),
                ToolAction::Toggle => group.toggle(),
            }
        }
    }

    fn reveal_work_for_entry(&mut self, entry: usize) {
        let Some(work_index) = self.work_groups.iter().position(|&e| e == entry) else {
            return;
        };
        if !self.work_group(work_index).is_expanded() {
            self.work_group_mut(work_index).set_expanded(true);
        }
    }

    fn reveal_tool_group(&mut self, group_index: usize) {
        let entry = self.tool_groups[group_index].0;
        self.reveal_work_for_entry(entry);
        if !self.tool_group(group_index).is_expanded() {
            self.tool_group_mut(group_index).set_expanded(true);
        }
    }

    // ─── Session updates ────────────────────────────────────────────────────

    pub fn handle_session_update(&mut self, notification: &Value) {
        self.last_agent_activity = self.now_ms;
        let Some(update) = notification.get("update") else {
            return;
        };
        let Some(kind) = update.get("sessionUpdate").and_then(Value::as_str) else {
            return;
        };
        match kind {
            "agent_message_chunk" => self.handle_agent_message_chunk(update),
            "user_message_chunk" => self.handle_user_message_chunk(update),
            "agent_thought_chunk" => self.handle_agent_thought_chunk(update),
            "tool_call" | "tool_call_update" => self.handle_tool_call(update),
            "available_commands_update" => {
                self.goose_commands =
                    parse_available_commands(&update["availableCommands"]);
            }
            "config_option_update" => {
                if let Some(options) = update.get("configOptions").and_then(Value::as_array) {
                    self.config_options = Some(options.clone());
                }
            }
            "usage_update" => {
                let used = update
                    .get("used")
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                let size = update
                    .get("size")
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                let cost = format_cost(update.get("cost"));
                self.usage_fields = Some(UsageFields { used, size, cost });
                self.render_usage_part();
            }
            "session_info_update" => {
                if let Some(title) = update.get("title").and_then(Value::as_str) {
                    if !title.is_empty() {
                        self.session_title = Some(title.to_string());
                    }
                }
                let meta = update.get("_meta").cloned().unwrap_or(Value::Null);
                match active_run_id_from_meta(&meta) {
                    RunIdMeta::Absent => {}
                    RunIdMeta::Cleared => self.active_run_id = None,
                    RunIdMeta::Id(id) => self.active_run_id = Some(id),
                }
            }
            _ => {}
        }
    }

    fn text_content<'a>(update: &'a Value) -> Option<&'a str> {
        let content = update.get("content")?;
        if content.get("type").and_then(Value::as_str) != Some("text") {
            return None;
        }
        content.get("text").and_then(Value::as_str)
    }

    fn handle_agent_message_chunk(&mut self, update: &Value) {
        let Some(raw_text) = Self::text_content(update) else {
            return;
        };
        self.close_user();
        self.close_thought();

        let message_id = update
            .get("messageId")
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(id) = &message_id {
            if self.current_message_id.as_deref() != Some(id.as_str()) {
                self.close_message();
            }
            self.current_message_id = Some(id.clone());
        }

        let mut text = raw_text.to_string();
        if self.answer_entry.is_none() {
            if !has_visible_answer_text(&text) {
                self.pending_answer.push_str(&text);
                return;
            }
            if !self.pending_answer.is_empty() {
                text = format!("{}{}", self.pending_answer, text);
                self.pending_answer.clear();
            }
            self.close_working_segment();
            self.answer_chars = 0;
            self.answer_elapsed_ms = None;
            let label = answer_label(0, self.answer_elapsed_ms);
            self.entries.push(Entry::Answer(AnswerState {
                label,
                text: String::new(),
                chars: 0,
                elapsed_ms: None,
            }));
            self.answer_entry = Some(self.entries.len() - 1);
        }

        let chunk_chars = text.chars().count();
        self.answer_chars += chunk_chars;
        let elapsed = self
            .answer_wait_started_at
            .map(|start| (self.now_ms - start).max(0) as u64);
        self.answer_elapsed_ms = elapsed;
        if let Some(index) = self.answer_entry {
            if let Entry::Answer(answer) = &mut self.entries[index] {
                answer.text.push_str(&text);
                answer.chars = self.answer_chars;
                answer.label = answer_label(self.answer_chars, elapsed);
                answer.elapsed_ms = elapsed;
            }
        }
        self.set_loader_phase("answering…");
        self.note_streamed_output(chunk_chars);
        self.flush_stream(false);
    }

    fn handle_user_message_chunk(&mut self, update: &Value) {
        let Some(raw_text) = Self::text_content(update) else {
            return;
        };
        let steer_id = crate::acp::steer::steer_chunk_id(update);
        let is_steer = steer_id.is_some();
        if !is_steer && self.busy {
            return;
        }
        self.close_thought();
        self.close_message();
        self.close_working_segment();

        let message_id = steer_id.or_else(|| {
            update
                .get("messageId")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        if self.user_line.is_some()
            && message_id.is_some()
            && self.user_message_id.is_some()
            && message_id != self.user_message_id
        {
            self.close_user();
        }
        if self.user_line.is_none() {
            // Only a steer skips the turn separator.
            if !is_steer {
                self.begin_turn();
            }
            self.entries.push(Entry::UserLine {
                text: String::new(),
            });
            self.user_line = Some(self.entries.len() - 1);
            self.user_buffer.clear();
            self.user_message_id = message_id;
        }
        self.user_buffer.push_str(raw_text);
        if let Some(index) = self.user_line {
            if let Entry::UserLine { text } = &mut self.entries[index] {
                *text = self.user_buffer.clone();
            }
        }
    }

    fn handle_agent_thought_chunk(&mut self, update: &Value) {
        let Some(text) = Self::text_content(update) else {
            return;
        };
        self.set_loader_phase("thinking…");
        self.close_tool_group();
        if self.current_thought.is_none() {
            let work_index = self.ensure_work_group();
            let entry = self.work_groups[work_index];
            let block = ThoughtBlock::with_clickable(self.block_mode, self.clickable);
            let child = match &mut self.entries[entry] {
                Entry::Working(group) => {
                    group.add_child(WorkingChild::Thought(block));
                    group.child_count() - 1
                }
                _ => unreachable!(),
            };
            self.current_thought = Some((work_index, child));
        }
        if let Some((work_index, child)) = self.current_thought {
            let entry = self.work_groups[work_index];
            if let Entry::Working(group) = &mut self.entries[entry] {
                if let Some(WorkingChild::Thought(block)) = group.entries_mut().get_mut(child) {
                    block.append(text);
                }
            }
        }
        self.note_streamed_output(text.chars().count());
        self.flush_thought();
    }

    fn handle_tool_call(&mut self, update: &Value) {
        let id = update
            .get("toolCallId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let existing = self.tool_locations.get(&id).copied();

        // Goose's label enrichment (`spawn_tool_title_enrichment`) is a
        // title-only `tool_call_update` for an existing call. It is generated
        // asynchronously and may land in the middle of the next message's
        // stream, so it must not close the open user line / thought / answer
        // or touch the loader phase.
        if let Some(location) = existing {
            if is_metadata_only_tool_update(update) {
                if let Some(title) = update.get("title").and_then(Value::as_str) {
                    if !title.is_empty() {
                        self.block_at_mut(location).set_title(title);
                    }
                }
                return;
            }
        }

        self.close_user();
        self.close_thought();
        self.close_message();

        let existing_status = existing
            .map(|location| self.block_at(location).status().to_string())
            .unwrap_or_default();
        let existing_title = existing
            .map(|location| self.block_at(location).title().to_string())
            .unwrap_or_default();

        let status = update
            .get("status")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                if existing.is_some() {
                    existing_status
                } else {
                    String::new()
                }
            });
        let title = update
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                if existing.is_some() {
                    existing_title
                } else {
                    id.clone()
                }
            });

        if status == "completed" || status == "failed" {
            self.set_loader_phase("thinking…");
        } else {
            let tool_name = title.split(" · ").next().filter(|s| !s.is_empty()).unwrap_or(&title);
            let phase = format!("running {tool_name}…");
            self.set_loader_phase(&phase);
        }

        let location = match existing {
            Some(location) => location,
            None => {
                let group_index = self.ensure_tool_group();
                let (entry, child) = self.tool_groups[group_index];
                let tool_index = self.work_child(entry, child).child_count();
                let block = ToolCallBlock::with_clickable(self.block_mode, self.clickable);
                self.work_child_mut(entry, child).add_child(block);
                let location = ToolLocation {
                    entry,
                    group: group_index,
                    tool: tool_index,
                };
                self.tool_order.push(location);
                self.tool_locations.insert(id.clone(), location);
                self.end_stream_burst();
                location
            }
        };

        let detail = tool_detail_from_raw_input(update.get("rawInput"));
        let payload = tool_call_payload(update);
        let block = self.block_at_mut(location);
        block.set_title(&title);
        block.set_status(&status);
        block.set_detail(detail.as_deref());
        if let Some(replace) = payload.replace {
            block.set_content(&replace);
        }
        if let Some(append) = payload.append {
            block.append_content(&append);
        }
        if status == "completed" || status == "failed" {
            block.set_finished();
        }
    }
}
