//! The chat composer: a multi-line draft buffer with a character cursor,
//! submission history and `/` command completion.

use unicode_width::UnicodeWidthChar;

use crate::acp::command_complete::{
    AutocompleteItem, AutocompleteSuggestions, apply_command_completion, command_suggestions,
};
use crate::tui::render::display_width;

#[derive(Debug, Clone)]
pub struct Composer {
    lines: Vec<String>,
    cursor_line: usize,
    /// Cursor column in characters (not bytes).
    cursor_col: usize,
    history: Vec<String>,
    history_index: Option<usize>,
}

impl Default for Composer {
    fn default() -> Self {
        Self::new()
    }
}

impl Composer {
    pub fn new() -> Self {
        Self {
            lines: vec![String::new()],
            cursor_line: 0,
            cursor_col: 0,
            history: Vec::new(),
            history_index: None,
        }
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.cursor_line, self.cursor_col)
    }

    pub fn history(&self) -> &[String] {
        &self.history
    }

    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|line| line.is_empty())
    }

    pub fn set_text(&mut self, text: &str) {
        self.lines = text.split('\n').map(str::to_string).collect();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.cursor_line = self.lines.len() - 1;
        self.cursor_col = self.lines[self.cursor_line].chars().count();
        self.history_index = None;
    }

    fn line_len(&self, line: usize) -> usize {
        self.lines.get(line).map(|l| l.chars().count()).unwrap_or(0)
    }

    fn char_to_byte(line: &str, char_index: usize) -> usize {
        line.char_indices()
            .nth(char_index)
            .map(|(byte, _)| byte)
            .unwrap_or(line.len())
    }

    pub fn insert_char(&mut self, ch: char) {
        let line = &mut self.lines[self.cursor_line];
        let byte = Self::char_to_byte(line, self.cursor_col);
        line.insert(byte, ch);
        self.cursor_col += 1;
    }

    /// Insert text, treating `\n` as a line break.
    pub fn insert_str(&mut self, text: &str) {
        for ch in text.chars() {
            if ch == '\n' {
                self.insert_newline();
            } else {
                self.insert_char(ch);
            }
        }
    }

    pub fn insert_newline(&mut self) {
        let line = &mut self.lines[self.cursor_line];
        let byte = Self::char_to_byte(line, self.cursor_col);
        let tail = line.split_off(byte);
        self.lines.insert(self.cursor_line + 1, tail);
        self.cursor_line += 1;
        self.cursor_col = 0;
    }

    /// The character right before the cursor on its logical line, if any.
    pub fn char_before_cursor(&self) -> Option<char> {
        let line = self.lines.get(self.cursor_line)?;
        if self.cursor_col == 0 {
            return None;
        }
        line.chars().nth(self.cursor_col - 1)
    }

    pub fn backspace(&mut self) {
        if self.cursor_col > 0 {
            let line = &mut self.lines[self.cursor_line];
            let byte = Self::char_to_byte(line, self.cursor_col - 1);
            line.remove(byte);
            self.cursor_col -= 1;
            return;
        }
        if self.cursor_line == 0 {
            return;
        }
        let current = self.lines.remove(self.cursor_line);
        let previous = &mut self.lines[self.cursor_line - 1];
        let previous_chars = previous.chars().count();
        previous.push_str(&current);
        self.cursor_line -= 1;
        self.cursor_col = previous_chars;
    }

    pub fn delete_forward(&mut self) {
        let line_chars = self.line_len(self.cursor_line);
        if self.cursor_col < line_chars {
            let line = &mut self.lines[self.cursor_line];
            let byte = Self::char_to_byte(line, self.cursor_col);
            line.remove(byte);
            return;
        }
        if self.cursor_line + 1 < self.lines.len() {
            let next = self.lines.remove(self.cursor_line + 1);
            self.lines[self.cursor_line].push_str(&next);
        }
    }

    pub fn move_left(&mut self) {
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
        } else if self.cursor_line > 0 {
            self.cursor_line -= 1;
            self.cursor_col = self.line_len(self.cursor_line);
        }
    }

    pub fn move_right(&mut self) {
        if self.cursor_col < self.line_len(self.cursor_line) {
            self.cursor_col += 1;
        } else if self.cursor_line + 1 < self.lines.len() {
            self.cursor_line += 1;
            self.cursor_col = 0;
        }
    }

    pub fn move_up(&mut self) {
        if self.cursor_line > 0 {
            self.cursor_line -= 1;
            self.cursor_col = self.cursor_col.min(self.line_len(self.cursor_line));
        }
    }

    pub fn move_down(&mut self) {
        if self.cursor_line + 1 < self.lines.len() {
            self.cursor_line += 1;
            self.cursor_col = self.cursor_col.min(self.line_len(self.cursor_line));
        }
    }

    pub fn move_home(&mut self) {
        self.cursor_col = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor_col = self.line_len(self.cursor_line);
    }

    /// Finish the draft: trim, clear the buffer and record non-empty text in
    /// history. Returns `None` for an empty/whitespace-only draft.
    pub fn submit(&mut self) -> Option<String> {
        let text = self.text().trim().to_string();
        self.lines = vec![String::new()];
        self.cursor_line = 0;
        self.cursor_col = 0;
        self.history_index = None;
        if text.is_empty() {
            return None;
        }
        self.history.push(text.clone());
        Some(text)
    }

    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let index = match self.history_index {
            None => self.history.len() - 1,
            Some(index) => index.saturating_sub(1),
        };
        self.history_index = Some(index);
        self.set_text(&self.history[index].clone());
        self.history_index = Some(index);
    }

    pub fn history_next(&mut self) {
        let Some(index) = self.history_index else {
            return;
        };
        if index + 1 < self.history.len() {
            self.history_index = Some(index + 1);
            self.set_text(&self.history[index + 1].clone());
            self.history_index = Some(index + 1);
        } else {
            self.history_index = None;
            self.lines = vec![String::new()];
            self.cursor_line = 0;
            self.cursor_col = 0;
        }
    }

    /// `/…` completion for the text before the cursor (first line only).
    pub fn suggestions(&self, items: &[AutocompleteItem]) -> Option<AutocompleteSuggestions> {
        if self.cursor_line != 0 {
            return None;
        }
        let before: String = self.lines[0].chars().take(self.cursor_col).collect();
        command_suggestions(&before, items)
    }

    /// Apply a picked command, replacing the typed token and trailing space.
    pub fn apply_completion(&mut self, item: &AutocompleteItem, prefix: &str) -> bool {
        let result =
            apply_command_completion(&self.lines, self.cursor_line, self.cursor_col, item, prefix);
        self.lines = result.lines;
        self.cursor_line = result.cursor_line;
        self.cursor_col = result.cursor_col;
        true
    }
}


// ─── Visual wrapping (port of pi-tui `wordWrapLine`) ────────────────────────

/// One visual row of the composer: a slice of a logical line after word
/// wrapping. `start` is the char offset of `text` inside that logical line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisualLine {
    pub line: usize,
    pub start: usize,
    pub text: String,
}

/// Word-wrap every logical composer line to `width` display cells; words
/// longer than `width` are broken by character.
pub fn wrap_composer_lines(lines: &[String], width: usize) -> Vec<VisualLine> {
    let mut rows = Vec::new();
    for (line_index, line) in lines.iter().enumerate() {
        let chars: Vec<char> = line.chars().collect();
        if width == 0 || display_width(line) <= width {
            rows.push(VisualLine {
                line: line_index,
                start: 0,
                text: line.clone(),
            });
            continue;
        }
        let mut start = 0usize;
        let mut current_width = 0usize;
        let mut wrap_opportunity: Option<(usize, usize)> = None;
        for (index, &ch) in chars.iter().enumerate() {
            let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
            if current_width + ch_width > width {
                let mut pushed = false;
                if let Some((opp_index, opp_width)) = wrap_opportunity {
                    if current_width - opp_width + ch_width <= width {
                        rows.push(VisualLine {
                            line: line_index,
                            start,
                            text: chars[start..opp_index].iter().collect(),
                        });
                        start = opp_index;
                        current_width -= opp_width;
                        pushed = true;
                    }
                }
                if !pushed && start < index {
                    rows.push(VisualLine {
                        line: line_index,
                        start,
                        text: chars[start..index].iter().collect(),
                    });
                    start = index;
                    current_width = 0;
                }
                wrap_opportunity = None;
            }
            current_width += ch_width;
            let next_is_word = chars
                .get(index + 1)
                .map(|next| !next.is_whitespace())
                .unwrap_or(false);
            if ch.is_whitespace() && next_is_word {
                wrap_opportunity = Some((index + 1, current_width));
            }
        }
        rows.push(VisualLine {
            line: line_index,
            start,
            text: chars[start..].iter().collect(),
        });
    }
    if rows.is_empty() {
        rows.push(VisualLine {
            line: 0,
            start: 0,
            text: String::new(),
        });
    }
    rows
}

/// Map a logical composer caret `(line, char_col)` to `(visual_row,
/// display_col)` inside the wrapped rows.
pub fn visual_cursor(
    rows: &[VisualLine],
    cursor_line: usize,
    cursor_col: usize,
) -> (usize, usize) {
    let mut fallback = None;
    for (row_index, row) in rows.iter().enumerate() {
        if row.line != cursor_line {
            continue;
        }
        let len = row.text.chars().count();
        if cursor_col >= row.start && cursor_col < row.start + len {
            let prefix: String = row.text.chars().take(cursor_col - row.start).collect();
            return (row_index, display_width(&prefix));
        }
        if cursor_col >= row.start {
            fallback = Some((row_index, display_width(&row.text)));
        }
    }
    fallback.unwrap_or((rows.len().saturating_sub(1), 0))
}
