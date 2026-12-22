//! Application state of the chat TUI: the transcript, the composer, the
//! completion menu and key handling (no terminal I/O here).

use std::cell::Cell;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::acp::block_mode::BlockMode;
use crate::acp::command_complete::{AutocompleteItem, build_command_items};
use crate::acp::handlers::PermissionPrompt;
use crate::acp::slash_commands::GooseCommand;
use crate::acp::token_speed::format_token_speed;
use crate::rossii_config::ScrollPage;
use crate::acp::transcript::Transcript;
use crate::tui::composer::Composer;
use crate::tui::selection::{SelectionPoint, TextSelection};

/// Fallback PageUp/PageDown step until the first render reports the viewport
/// height (`ScrollPage::Page` then uses `height - PAGE_SCROLL_OVERLAP`).
const SCROLL_PAGE: usize = 10;
/// Lines a full-page scroll keeps visible from the previous screen (matches
/// pi-tui's `PAGE_SCROLL_OVERLAP`).
const PAGE_SCROLL_OVERLAP: usize = 4;
/// Default lines per mouse-wheel notch. The original `pi-tui` alt-screen
/// defaults `wheelScrollLines` to 1 (and the app does not override it).
const DEFAULT_SCROLL_WHEEL: usize = 1;
/// Default multiplier for Shift+wheel scrolling.
const DEFAULT_SCROLL_SHIFT_MULTIPLIER: usize = 3;
/// Rows a chooser menu shows at once (also one page step for PageUp/PageDown).
const CHOICE_MAX_ROWS: usize = 10;
const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
/// Ticks (~120 ms each) the "Copied!" flash stays on screen — about a second,
/// like the original `AltScreenFlashContainer` default.
const FLASH_TICKS: u8 = 8;
/// Lines scrolled per tick while a drag-selection sits on a transcript edge
/// (the original scrolls one line every 50 ms; we tick at ~120 ms).
const SELECTION_AUTOSCROLL_STEP: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppAction {
    None,
    /// Text to hand to the ACP client (a prompt or a goose slash command).
    Submit(String),
    /// Esc while a turn is running.
    CancelTurn,
    /// Answer to the active permission prompt (`None` = cancelled).
    Permission(Option<String>),
    /// Answer to a searchable chooser menu (`None` = cancelled).
    Choice(Option<String>),
    /// Enter hands the composer text to a one-shot prompt overlay (`None`
    /// cancels, just like the chooser menus).
    CancelPrompt,
    /// Compose the prompt in an external editor (draft preloaded).
    Edit(String),
    /// Esc while a session title is being typed.
    CancelRename,
    Exit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceItem {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
}

/// A searchable overlay menu: typing narrows the list (substring match on
/// `value` + `label`), arrows/Enter/Esc behave as a plain select list. In
/// multi mode (used by the session deletion dialog) Space toggles the item
/// under the cursor and Enter returns every checked value joined by `\n`.
#[derive(Debug, Clone)]
pub struct ChoiceMenu {
    title: String,
    items: Vec<ChoiceItem>,
    filter: String,
    selected: usize,
    multi: bool,
    checked: std::collections::BTreeSet<String>,
}

impl ChoiceMenu {
    pub fn new(title: impl Into<String>, items: Vec<ChoiceItem>) -> Self {
        Self {
            title: title.into(),
            items,
            filter: String::new(),
            selected: 0,
            multi: false,
            checked: std::collections::BTreeSet::new(),
        }
    }

    /// Multi-select variant: Space toggles items, Enter confirms them all.
    pub fn multi(title: impl Into<String>, items: Vec<ChoiceItem>) -> Self {
        Self {
            multi: true,
            ..Self::new(title, items)
        }
    }

    /// Seed the checked set (modalities the model already has).
    pub fn with_checked(mut self, values: Vec<String>) -> Self {
        self.checked = values.into_iter().collect();
        self
    }

    pub fn is_multi(&self) -> bool {
        self.multi
    }

    pub fn is_checked(&self, value: &str) -> bool {
        self.checked.contains(value)
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn matching(&self) -> Vec<&ChoiceItem> {
        let needle = self.filter.trim().to_lowercase();
        if needle.is_empty() {
            return self.items.iter().collect();
        }
        self.items
            .iter()
            .filter(|item| {
                format!("{} {}", item.value, item.label)
                    .to_lowercase()
                    .contains(&needle)
            })
            .collect()
    }

    fn selected_value(&self) -> Option<String> {
        self.matching()
            .get(self.selected)
            .map(|item| item.value.clone())
    }

    /// Space in multi mode: toggle the item under the cursor.
    fn toggle_selected(&mut self) {
        if let Some(value) = self.selected_value() {
            if !self.checked.remove(&value) {
                self.checked.insert(value);
            }
        }
    }

    /// Enter in multi mode: checked values in list order, joined by `\n`
    /// (empty string when nothing is checked).
    fn checked_values(&self) -> String {
        self.items
            .iter()
            .filter(|item| self.checked.contains(&item.value))
            .map(|item| item.value.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn select_prev(&mut self) {
        let len = self.matching().len();
        if len == 0 {
            return;
        }
        self.selected = if self.selected == 0 {
            len - 1
        } else {
            self.selected - 1
        };
    }

    fn select_next(&mut self) {
        let len = self.matching().len();
        if len == 0 {
            return;
        }
        self.selected = (self.selected + 1) % len;
    }

    fn push_char(&mut self, ch: char) {
        self.filter.push(ch);
        self.selected = 0;
    }

    /// Append a pasted / burst-typed run of printable characters to the
    /// filter (the bun SearchableList accepts a pasted run as filter text).
    fn push_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.filter.push_str(text);
        self.selected = 0;
    }

    fn backspace(&mut self) {
        if self.filter.pop().is_some() {
            self.selected = 0;
        }
    }

    /// PageUp/PageDown move by one visible page, clamped to the list bounds
    /// (same as pi-tui's `getSelectPageIndex`).
    fn select_page_prev(&mut self) {
        let len = self.matching().len();
        if len == 0 {
            return;
        }
        self.selected = self.selected.saturating_sub(CHOICE_MAX_ROWS);
    }

    fn select_page_next(&mut self) {
        let len = self.matching().len();
        if len == 0 {
            return;
        }
        self.selected = (self.selected + CHOICE_MAX_ROWS).min(len - 1);
    }
}

#[derive(Debug, Clone)]
pub struct Menu {
    pub items: Vec<AutocompleteItem>,
    pub prefix: String,
    pub selected: usize,
}

impl Menu {
    fn new(items: Vec<AutocompleteItem>, prefix: String) -> Self {
        Self {
            items,
            prefix,
            selected: 0,
        }
    }

    fn select_prev(&mut self) {
        if self.items.is_empty() {
            return;
        }
        self.selected = if self.selected == 0 {
            self.items.len() - 1
        } else {
            self.selected - 1
        };
    }

    fn select_next(&mut self) {
        if self.items.is_empty() {
            return;
        }
        self.selected = (self.selected + 1) % self.items.len();
    }

    pub fn selected_item(&self) -> Option<&AutocompleteItem> {
        self.items.get(self.selected)
    }
}

#[derive(Debug, Clone)]
pub struct ChatApp {
    transcript: Transcript,
    composer: Composer,
    items: Vec<AutocompleteItem>,
    menu: Option<Menu>,
    /// Offset of the viewport from the bottom in rendered transcript lines.
    /// `0` means the view follows the bottom as new content streams in.
    scroll_from_bottom: Cell<usize>,
    /// Lines moved by one mouse-wheel notch (configurable in Settings).
    scroll_wheel_lines: usize,
    /// Multiplier applied to the wheel step while Shift is held.
    scroll_shift_multiplier: usize,
    /// PageUp/PageDown step (configurable in Settings).
    scroll_page: ScrollPage,
    exit_armed: bool,
    provider: String,
    model: String,
    cwd: String,
    set_label: Option<String>,
    permission: Option<PermissionPrompt>,
    choice: Option<ChoiceMenu>,
    agent_dead: bool,
    awaiting_rename: bool,
    /// A free-text overlay (context-window size, …) is waiting on the composer.
    text_prompt_active: bool,
    spinner_frame: usize,
    selection: TextSelection,
    /// While a drag sits on the transcript's top/bottom row: keep scrolling and
    /// extend the selection into the lines revealed by the scroll.
    selection_autoscroll: Option<SelectionAutoScroll>,
    /// Size of the transcript viewport recorded by the last render
    /// (`rendered_len`, `height`) — needed by the timer tick to scroll.
    transcript_geometry: Cell<Option<(usize, usize)>>,
    flash: Option<(String, u8)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SelectionAutoScroll {
    up: bool,
    /// Pointer column in display cells from the transcript's left edge.
    col: usize,
}

impl ChatApp {
    pub fn new(block_mode: BlockMode) -> Self {
        Self {
            transcript: Transcript::new(block_mode),
            composer: Composer::new(),
            items: build_command_items(&[]),
            menu: None,
            scroll_from_bottom: Cell::new(0),
            scroll_wheel_lines: DEFAULT_SCROLL_WHEEL,
            scroll_shift_multiplier: DEFAULT_SCROLL_SHIFT_MULTIPLIER,
            scroll_page: ScrollPage::Page,
            exit_armed: false,
            provider: String::new(),
            model: String::new(),
            cwd: String::new(),
            set_label: None,
            permission: None,
            choice: None,
            agent_dead: false,
            awaiting_rename: false,
            text_prompt_active: false,
            spinner_frame: 0,
            selection: TextSelection::default(),
            selection_autoscroll: None,
            transcript_geometry: Cell::new(None),
            flash: None,
        }
    }

    // ─── Accessors ──────────────────────────────────────────────────────────

    pub fn transcript(&self) -> &Transcript {
        &self.transcript
    }

    pub fn transcript_mut(&mut self) -> &mut Transcript {
        &mut self.transcript
    }

    pub fn composer(&self) -> &Composer {
        &self.composer
    }

    pub fn composer_mut(&mut self) -> &mut Composer {
        &mut self.composer
    }

    pub fn menu(&self) -> Option<&Menu> {
        self.menu.as_ref()
    }

    pub fn scroll_from_bottom(&self) -> usize {
        self.scroll_from_bottom.get()
    }

    pub fn scroll_wheel_lines(&self) -> usize {
        self.scroll_wheel_lines
    }

    pub fn scroll_shift_multiplier(&self) -> usize {
        self.scroll_shift_multiplier
    }

    pub fn scroll_page(&self) -> ScrollPage {
        self.scroll_page
    }

    pub fn set_scroll_wheel_lines(&mut self, lines: usize) {
        self.scroll_wheel_lines = lines.clamp(1, 10);
    }

    pub fn set_scroll_shift_multiplier(&mut self, multiplier: usize) {
        self.scroll_shift_multiplier = multiplier.clamp(1, 10);
    }

    pub fn set_scroll_page(&mut self, page: ScrollPage) {
        self.scroll_page = match page {
            ScrollPage::Page => ScrollPage::Page,
            ScrollPage::Lines(lines) => ScrollPage::Lines(lines.clamp(1, 500)),
        };
    }

    /// PageUp/PageDown step: a viewport minus the overlap (pi-tui behaves this
    /// way) or the fixed line count from settings.
    fn page_scroll_step(&self) -> usize {
        match self.scroll_page {
            ScrollPage::Lines(lines) => lines.clamp(1, 500),
            ScrollPage::Page => self
                .transcript_geometry
                .get()
                .map(|(_, height)| height.saturating_sub(PAGE_SCROLL_OVERLAP).max(1))
                .unwrap_or(SCROLL_PAGE),
        }
    }

    /// Jump back to the bottom of the transcript (e.g. after a session switch).
    pub fn reset_scroll(&mut self) {
        self.scroll_from_bottom.set(0);
    }

    /// Active drag-selection of transcript text.
    pub fn selection(&self) -> &TextSelection {
        &self.selection
    }

    pub fn selection_mut(&mut self) -> &mut TextSelection {
        &mut self.selection
    }

    pub fn clear_selection(&mut self) {
        self.selection.clear();
        self.selection_autoscroll = None;
    }

    /// Record the visible transcript extents from the last paint so the timer
    /// tick can auto-scroll a drag-selection at an edge. Also keeps a scrolled
    /// up view anchored to the same top line when content grows or the
    /// viewport resizes: follow only while at the bottom (pi-tui's
    /// `ScrollView(follow: "end")` semantics).
    pub fn set_transcript_geometry(&self, rendered_len: usize, height: usize) {
        if let Some((old_len, old_height)) = self.transcript_geometry.get() {
            if old_len != rendered_len || old_height != height {
                let scroll = self.scroll_from_bottom.get();
                // At the bottom (or with everything fitting on screen) new
                // content keeps following the end.
                if scroll == 0 || old_len <= old_height {
                    self.scroll_from_bottom.set(0);
                } else {
                    let old_scroll = scroll.min(old_len.saturating_sub(old_height));
                    let top = old_len
                        .saturating_sub(old_scroll)
                        .saturating_sub(old_height);
                    let new_scroll =
                        rendered_len.saturating_sub(top.saturating_add(height));
                    self.scroll_from_bottom.set(new_scroll);
                }
            }
        }
        self.transcript_geometry.set(Some((rendered_len, height)));
    }

    /// Start/stop edge auto-scroll for the active drag-selection.
    pub fn start_selection_autoscroll(&mut self, up: bool, col: usize) {
        self.selection_autoscroll = Some(SelectionAutoScroll { up, col });
    }

    pub fn stop_selection_autoscroll(&mut self) {
        self.selection_autoscroll = None;
    }

    /// One timer tick of edge auto-scroll: scroll the transcript towards the
    /// pointer and drag the selection focus along so off-screen lines join it.
    /// Returns whether anything changed.
    pub fn tick_selection_autoscroll(&mut self) -> bool {
        let Some(auto) = self.selection_autoscroll else {
            return false;
        };
        if self.selection.anchor().is_none() {
            self.selection_autoscroll = None;
            return false;
        }
        let Some((rendered_len, height)) = self.transcript_geometry.get() else {
            return false;
        };
        if height == 0 || rendered_len == 0 {
            return false;
        }
        let max_scroll = rendered_len.saturating_sub(height);
        let mut scroll = self.scroll_from_bottom.get().min(max_scroll);
        let before = scroll;
        for _ in 0..SELECTION_AUTOSCROLL_STEP {
            if auto.up {
                if scroll >= max_scroll {
                    break;
                }
                scroll += 1;
            } else {
                if scroll == 0 {
                    break;
                }
                scroll -= 1;
            }
        }
        if scroll == before {
            self.selection_autoscroll = None;
            return false;
        }
        self.scroll_from_bottom.set(scroll);
        let end = rendered_len - scroll;
        let start = end.saturating_sub(height);
        let line = if auto.up {
            start
        } else {
            end.saturating_sub(1)
        };
        self.selection
            .drag_to(SelectionPoint::new(line, auto.col));
        true
    }

    pub fn exit_armed(&self) -> bool {
        self.exit_armed
    }

    pub fn permission_prompt(&self) -> Option<&PermissionPrompt> {
        self.permission.as_ref()
    }

    pub fn set_permission_prompt(&mut self, prompt: Option<PermissionPrompt>) {
        self.permission = prompt;
    }

    pub fn choice_menu(&self) -> Option<&ChoiceMenu> {
        self.choice.as_ref()
    }

    pub fn set_choice_menu(&mut self, menu: Option<ChoiceMenu>) {
        if menu.is_some() {
            // A modal owns the screen; a lingering completion popup underneath
            // would stay visible after Esc closes the modal.
            self.menu = None;
        }
        self.choice = menu;
    }

    pub fn agent_dead(&self) -> bool {
        self.agent_dead
    }

    pub fn set_agent_dead(&mut self, dead: bool) {
        self.agent_dead = dead;
    }

    pub fn awaiting_rename(&self) -> bool {
        self.awaiting_rename
    }

    pub fn set_awaiting_rename(&mut self, awaiting: bool) {
        self.awaiting_rename = awaiting;
    }

    pub fn text_prompt_active(&self) -> bool {
        self.text_prompt_active
    }

    pub fn set_text_prompt_active(&mut self, active: bool) {
        self.text_prompt_active = active;
    }

    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn set_provider_model(&mut self, provider: &str, model: &str) {
        self.provider = provider.to_string();
        self.model = model.to_string();
    }

    pub fn cwd(&self) -> &str {
        &self.cwd
    }

    pub fn set_cwd(&mut self, cwd: &str) {
        self.cwd = cwd.to_string();
    }

    pub fn set_set_label(&mut self, label: Option<&str>) {
        self.set_label = label.map(str::to_string);
    }

    pub fn set_goose_commands(&mut self, commands: &[GooseCommand]) {
        self.items = build_command_items(commands);
        self.refresh_menu();
    }

    pub fn set_command_items(&mut self, items: Vec<AutocompleteItem>) {
        self.items = items;
        self.refresh_menu();
    }

    // ─── Header / status ────────────────────────────────────────────────────

    pub fn header_text(&self) -> String {
        let title = self
            .transcript
            .session_title()
            .map(|title| format!("  · {title}"))
            .unwrap_or_default();
        format!("{}{}", self.cwd, title)
    }

    /// Status bar pieces: provider/model, set label, token usage, speed.
    pub fn status_parts(&self) -> Vec<String> {
        let mut parts = vec![format!("{}/{}", self.provider, self.model)];
        if let Some(label) = &self.set_label {
            parts.push(format!("set: {label}"));
        }
        if !self.transcript.usage_part().is_empty() {
            parts.push(self.transcript.usage_part().to_string());
        }
        let speed = format_token_speed(self.transcript.tokens_per_sec());
        if !speed.is_empty() {
            parts.push(speed);
        }
        parts
    }

    pub fn status_text(&self) -> String {
        self.status_parts().join("  ")
    }

    pub fn loader_frame(&self) -> &'static str {
        SPINNER_FRAMES[self.spinner_frame % SPINNER_FRAMES.len()]
    }

    /// Advance the loader spinner; only animates while a turn is running.
    /// Returns whether the frame changed.
    pub fn tick_spinner(&mut self) -> bool {
        if self.transcript.is_busy() {
            self.spinner_frame = (self.spinner_frame + 1) % SPINNER_FRAMES.len();
            true
        } else {
            false
        }
    }

    /// Show a transient message (the top-right flash, e.g. "Copied!").
    pub fn flash(&mut self, message: impl Into<String>) {
        self.flash = Some((message.into(), FLASH_TICKS));
    }

    pub fn flash_message(&self) -> Option<&str> {
        self.flash.as_ref().map(|(message, _)| message.as_str())
    }

    /// Age the flash by one spinner tick. Returns `true` while it is visible
    /// so the event loop keeps repainting until it disappears.
    pub fn tick_flash(&mut self) -> bool {
        let Some((_, remaining)) = self.flash.as_mut() else {
            return false;
        };
        *remaining = remaining.saturating_sub(1);
        if *remaining == 0 {
            self.flash = None;
        }
        true
    }

    pub fn loader_text(&self) -> Option<String> {
        if self.transcript.is_busy() {
            Some(self.transcript.loader_message())
        } else {
            None
        }
    }

    /// Placeholder for the empty composer: the running turn's key hints.
    pub fn composer_hint(&self) -> &'static str {
        self.transcript.composer_hint()
    }

    /// Insert pasted text (bracketed paste) into the composer as one block.
    /// Newlines become line breaks; a modal owns the keyboard and swallows it.
    pub fn handle_paste(&mut self, text: &str) {
        if self.permission.is_some() {
            return;
        }
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        if let Some(menu) = &mut self.choice {
            // The bun SearchableList accepts a pasted run of printable text as
            // filter input; control characters (a multi-line paste) are not
            // printable and are ignored, exactly like its isPrintable() check.
            let printable = !normalized.is_empty()
                && !normalized
                    .chars()
                    .any(|ch| (ch as u32) < 0x20 || ch == '\u{7f}');
            if printable {
                menu.push_text(&normalized);
            }
            return;
        }
        self.composer.insert_str(&normalized);
        self.refresh_menu();
    }

    // ─── Menu ───────────────────────────────────────────────────────────────

    fn refresh_menu(&mut self) {
        self.menu = self.composer.suggestions(&self.items).map(|suggestions| {
            Menu::new(suggestions.items, suggestions.prefix)
        });
    }

    fn apply_selected_completion(&mut self) {
        let Some(menu) = &self.menu else {
            return;
        };
        let Some(item) = menu.selected_item().cloned() else {
            self.menu = None;
            return;
        };
        let prefix = menu.prefix.clone();
        self.composer.apply_completion(&item, &prefix);
        self.menu = None;
        self.refresh_menu();
    }

    fn scroll_up(&mut self, lines: usize) {
        self.scroll_from_bottom
            .set(self.scroll_from_bottom.get().saturating_add(lines));
    }

    fn scroll_down(&mut self, lines: usize) {
        self.scroll_from_bottom
            .set(self.scroll_from_bottom.get().saturating_sub(lines));
    }

    /// Mouse wheel scroll over the transcript.
    pub fn scroll_by_wheel(&mut self, up: bool) {
        self.scroll_by_wheel_with_shift(up, false);
    }

    /// Mouse wheel scroll with an optional Shift modifier: Shift multiplies
    /// the normal wheel step by `scroll_shift_multiplier`.
    pub fn scroll_by_wheel_with_shift(&mut self, up: bool, shift: bool) {
        let base = self.scroll_wheel_lines.max(1);
        let lines = if shift {
            base.saturating_mul(self.scroll_shift_multiplier.max(1))
        } else {
            base
        };
        if up {
            self.scroll_up(lines);
        } else {
            self.scroll_down(lines);
        }
    }

    // ─── Key handling ───────────────────────────────────────────────────────

    pub fn handle_key(&mut self, key: KeyEvent) -> AppAction {
        use KeyCode::*;

        if key.modifiers.contains(KeyModifiers::CONTROL) {
            if let Char('c') = key.code {
                return AppAction::Exit;
            }
        }

        if let Some(prompt) = &mut self.permission {
            match key.code {
                Esc => {
                    self.permission = None;
                    return AppAction::Permission(None);
                }
                Up => {
                    if !prompt.options.is_empty() {
                        prompt.selected = if prompt.selected == 0 {
                            prompt.options.len() - 1
                        } else {
                            prompt.selected - 1
                        };
                    }
                    return AppAction::None;
                }
                Down => {
                    if !prompt.options.is_empty() {
                        prompt.selected = (prompt.selected + 1) % prompt.options.len();
                    }
                    return AppAction::None;
                }
                Enter => {
                    let answer = match prompt.options.get(prompt.selected) {
                        Some(option) => AppAction::Permission(Some(option.option_id.clone())),
                        None => AppAction::Permission(None),
                    };
                    self.permission = None;
                    return answer;
                }
                _ => return AppAction::None,
            }
        }

        if let Some(menu) = &mut self.choice {
            match key.code {
                Esc => {
                    self.choice = None;
                    self.menu = None;
                    return AppAction::Choice(None);
                }
                Up => {
                    menu.select_prev();
                    return AppAction::None;
                }
                Down => {
                    menu.select_next();
                    return AppAction::None;
                }
                PageUp => {
                    menu.select_page_prev();
                    return AppAction::None;
                }
                PageDown => {
                    menu.select_page_next();
                    return AppAction::None;
                }
                Char('x') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    // Diagnostics fallback like the bun SearchableList: Ctrl+X
                    // cancels the menu when Esc does not reach the terminal.
                    self.choice = None;
                    self.menu = None;
                    return AppAction::Choice(None);
                }
                Enter => {
                    if menu.is_multi() {
                        let values = menu.checked_values();
                        self.choice = None;
                        return AppAction::Choice(Some(values));
                    }
                    let selected = menu.selected_value();
                    if selected.is_some() {
                        self.choice = None;
                    }
                    return match selected {
                        Some(value) => AppAction::Choice(Some(value)),
                        None => AppAction::None,
                    };
                }
                Backspace => {
                    menu.backspace();
                    return AppAction::None;
                }
                Char(' ')
                    if menu.is_multi()
                        && !key.modifiers.contains(KeyModifiers::ALT)
                        && !key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    menu.toggle_selected();
                    return AppAction::None;
                }
                Char(ch)
                    if !key.modifiers.contains(KeyModifiers::ALT)
                        && !key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    menu.push_char(ch);
                    return AppAction::None;
                }
                _ => return AppAction::None,
            }
        }

        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                Char('d') if self.composer.is_empty() => return AppAction::Exit,
                Char('e') => return AppAction::Edit(self.composer.text().to_string()),
                Char('p') => {
                    self.menu = None;
                    return AppAction::Submit("/config".into());
                }
                Char('o') => {
                    self.menu = None;
                    return AppAction::Submit("/model".into());
                }
                // Portable newline: terminals without Shift+Enter still send Ctrl+J.
                Char('j') => {
                    self.composer.insert_newline();
                    self.refresh_menu();
                    return AppAction::None;
                }
                // Collapse/expand every transcript block (children included).
                Char('t') => {
                    self.transcript.toggle_all_blocks();
                    return AppAction::None;
                }
                _ => return AppAction::None,
            }
        }

        if self.menu.is_some() {
            match key.code {
                Esc => {
                    self.menu = None;
                    return AppAction::None;
                }
                Up => {
                    if let Some(menu) = &mut self.menu {
                        menu.select_prev();
                    }
                    return AppAction::None;
                }
                Down => {
                    if let Some(menu) = &mut self.menu {
                        menu.select_next();
                    }
                    return AppAction::None;
                }
                Tab => {
                    self.apply_selected_completion();
                    return AppAction::None;
                }
                Enter if key.modifiers.contains(KeyModifiers::SHIFT) => {}
                Enter => {
                    self.apply_selected_completion();
                    return self.submit_draft();
                }
                _ => {}
            }
        }

        match key.code {
            Enter if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.composer.insert_newline();
                self.refresh_menu();
            }
            Enter => return self.submit_or_newline(),
            Char(ch) if !key.modifiers.contains(KeyModifiers::ALT) => {
                self.composer.insert_char(ch);
                self.refresh_menu();
            }
            Backspace => {
                self.composer.backspace();
                self.refresh_menu();
            }
            Delete => {
                self.composer.delete_forward();
                self.refresh_menu();
            }
            Left => self.composer.move_left(),
            Right => self.composer.move_right(),
            Up => self.composer.move_up(),
            Down => self.composer.move_down(),
            Home => self.composer.move_home(),
            End => self.composer.move_end(),
            PageUp => {
                let step = self.page_scroll_step();
                self.scroll_up(step);
            }
            PageDown => {
                let step = self.page_scroll_step();
                self.scroll_down(step);
            }
            Esc => {
                if self.agent_dead {
                    return AppAction::Exit;
                }
                if self.awaiting_rename {
                    self.awaiting_rename = false;
                    self.text_prompt_active = false;
                    self.composer.set_text("");
                    return AppAction::CancelRename;
                }
                if self.text_prompt_active {
                    self.text_prompt_active = false;
                    self.composer.set_text("");
                    return AppAction::CancelPrompt;
                }
                if self.transcript.is_busy() {
                    return AppAction::CancelTurn;
                }
                if !self.composer.is_empty() {
                    self.composer.set_text("");
                    self.refresh_menu();
                    return AppAction::None;
                }
                if self.exit_armed {
                    return AppAction::Exit;
                }
                self.exit_armed = true;
            }
            _ => {}
        }
        AppAction::None
    }

    /// Enter: a trailing `\` turns it into a newline (terminals without
    /// Shift+Enter support), otherwise the draft is submitted.
    fn submit_or_newline(&mut self) -> AppAction {
        if self.composer.char_before_cursor() == Some('\\') {
            self.composer.backspace();
            self.composer.insert_newline();
            self.refresh_menu();
            return AppAction::None;
        }
        self.submit_draft()
    }

    fn submit_draft(&mut self) -> AppAction {
        self.menu = None;
        self.exit_armed = false;
        let Some(text) = self.composer.submit() else {
            return AppAction::None;
        };
        let parts: Vec<&str> = text.split_whitespace().collect();
        match parts.first().copied() {
            Some("/think") => {
                self.transcript.toggle_all_thoughts(&parts[1..]);
                return AppAction::None;
            }
            Some("/tool") => {
                self.transcript.toggle_all_tools(&parts[1..]);
                return AppAction::None;
            }
            Some("/work") => {
                self.transcript.toggle_all_work(&parts[1..]);
                return AppAction::None;
            }
            _ => {}
        }
        if text.trim() == "/edit" {
            return AppAction::Edit(String::new());
        }
        AppAction::Submit(text)
    }
}
