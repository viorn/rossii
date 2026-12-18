//! Drag-selection of transcript text and the OSC 52 clipboard sequence used to
//! copy it out (port of the `pi-tui` `TuiAltScreen` selection model).

use unicode_width::UnicodeWidthChar;

use crate::tui::render::{RenderedLine, display_width};

/// A caret in document coordinates: a rendered transcript line plus a display
/// cell offset inside it (wide glyphs count as two cells).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct SelectionPoint {
    pub line: usize,
    pub col: usize,
}

impl SelectionPoint {
    pub fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

/// Anchor/focus pair of the active text selection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextSelection {
    anchor: Option<SelectionPoint>,
    focus: Option<SelectionPoint>,
}

impl TextSelection {
    /// Start a selection at `point` (a primary-button press).
    pub fn begin(&mut self, point: SelectionPoint) {
        self.anchor = Some(point);
        self.focus = Some(point);
    }

    /// Extend the selection to `point` while the button is held.
    pub fn drag_to(&mut self, point: SelectionPoint) {
        if self.anchor.is_some() {
            self.focus = Some(point);
        }
    }

    pub fn clear(&mut self) {
        self.anchor = None;
        self.focus = None;
    }

    pub fn anchor(&self) -> Option<SelectionPoint> {
        self.anchor
    }

    /// Whether the drag covers at least one cell (a plain press is not a
    /// selection).
    pub fn has_range(&self) -> bool {
        self.bounds().is_some()
    }

    /// Ordered `(start, end)` corners of the selection.
    pub fn bounds(&self) -> Option<(SelectionPoint, SelectionPoint)> {
        let anchor = self.anchor?;
        let focus = self.focus?;
        if anchor == focus {
            return None;
        }
        Some(if anchor <= focus {
            (anchor, focus)
        } else {
            (focus, anchor)
        })
    }

    /// Display-cell span `[from, to)` to highlight on `line`, if the selection
    /// touches that line.
    pub fn line_span(&self, line: usize, line_width: usize) -> Option<(usize, usize)> {
        let (start, end) = self.bounds()?;
        if line < start.line || line > end.line {
            return None;
        }
        let from = if line == start.line { start.col } else { 0 };
        let to = if line == end.line {
            end.col.min(line_width)
        } else {
            line_width
        };
        let from = from.min(line_width);
        if from >= to {
            return None;
        }
        Some((from, to))
    }

    /// Selected text, lines joined with `\n`.
    pub fn extract(&self, lines: &[RenderedLine]) -> String {
        let Some((start, end)) = self.bounds() else {
            return String::new();
        };
        let mut out = Vec::new();
        for line_index in start.line..=end.line {
            let Some(line) = lines.get(line_index) else {
                break;
            };
            let from = if line_index == start.line { start.col } else { 0 };
            let to = if line_index == end.line {
                end.col
            } else {
                usize::MAX
            };
            out.push(slice_cells(&line.text, from, to));
        }
        out.join("\n")
    }
}

/// Cut a string by display-cell range `[from, to)`; wide glyphs count as two
/// cells, zero-width marks stick to the glyph before them.
fn slice_cells(text: &str, from: usize, to: usize) -> String {
    let mut out = String::new();
    let mut cell = 0usize;
    for ch in text.chars() {
        let width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if width == 0 {
            if !out.is_empty() {
                out.push(ch);
            }
            continue;
        }
        let end = cell + width;
        if end > from && cell < to {
            out.push(ch);
        }
        cell = end;
    }
    out
}

/// Split `text` into `(before, selected, after)` display-cell spans so the TUI
/// layer can paint the selection without losing styles. `None` when the span is
/// empty or misses the text.
pub fn selection_line_with_spans(
    text: &str,
    span: Option<(usize, usize)>,
) -> Option<(String, String, String)> {
    let (from, to) = span?;
    let width = display_width(text);
    let from = from.min(width);
    let to = to.min(width);
    if from >= to {
        return None;
    }
    Some((
        slice_cells(text, 0, from),
        slice_cells(text, from, to),
        slice_cells(text, to, usize::MAX),
    ))
}

/// OSC 52 sequence that puts `text` on the terminal's clipboard.
pub fn osc52_copy_sequence(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64_encode(text.as_bytes()))
}

fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(triple >> 18) as usize & 0x3f] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 0x3f] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(triple >> 6) as usize & 0x3f] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[triple as usize & 0x3f] as char);
        } else {
            out.push('=');
        }
    }
    out
}
