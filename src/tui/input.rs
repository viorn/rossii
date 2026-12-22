//! Terminal input coalescing: an unbracketed paste (a terminal or a tmux
//! paste that sends the text as plain key events instead of wrapping it in
//! `ESC[200~ ... ESC[201~`) arrives as a burst of `Event::Key`s that all land
//! in the terminal's input buffer at once.
//!
//! If we forward that burst key-by-key, a newline inside the paste arrives as
//! `KeyCode::Enter` (crossterm maps raw `\r` to Enter) and submits the draft on
//! the first line, and a `/` at the start opens the completion menu while the
//! rest of the text feeds its filter instead of the composer. Folding the
//! burst into one `Event::Paste` routes it through `ChatApp::handle_paste`,
//! which inserts the whole text as a single block (and already normalizes
//! `\r\n` / `\r` to `\n`).

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

/// How the text a single key event contributes to a paste burst, if any.
/// Keys that are not plain text (arrows, Esc, Ctrl+letter other than the raw
/// `\n` byte, modifiers, mouse, ...) stop the burst.
pub fn key_event_text(key: &KeyEvent) -> Option<char> {
    if key.modifiers.contains(KeyModifiers::ALT) {
        return None;
    }
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        // In raw mode crossterm parses a pasted 0x0A as Ctrl+J; inside a paste
        // that byte is just a newline.
        return match key.code {
            KeyCode::Char('j') => Some('\n'),
            _ => None,
        };
    }
    match key.code {
        KeyCode::Char(ch) => Some(ch),
        // A raw `\r` in the pasted text — Enter in crossterm's parser. Kept
        // as `\r` so a CRLF pair (Enter + Ctrl+J) collapses to one newline
        // when the paste text is normalized.
        KeyCode::Enter => Some('\r'),
        KeyCode::Tab => Some('\t'),
        _ => None,
    }
}

fn event_text(event: &Event) -> Option<char> {
    match event {
        Event::Key(key) if key.kind != crossterm::event::KeyEventKind::Release => key_event_text(key),
        _ => None,
    }
}

/// Fold a run of key events that arrived together into one `Event::Paste`.
///
/// `first` is the event just read; `next` pulls further events that are
/// already buffered (the reader closes over a short non-blocking poll).
/// A single event is always returned untouched: one key press is not a paste.
/// Anything that is not a text key is passed through after flushing the text
/// collected so far, so nothing is ever dropped.
pub fn coalesce_burst(first: Event, mut next: impl FnMut() -> Option<Event>) -> Vec<Event> {
    let mut parts: Vec<(char, Event)> = Vec::new();
    let mut pending = Some(first);
    while let Some(event) = pending.take() {
        match event_text(&event) {
            Some(ch) => {
                parts.push((ch, event));
                pending = next();
            }
            None => {
                let mut out = flush(parts);
                out.push(event);
                return out;
            }
        }
    }
    flush(parts)
}

fn flush(parts: Vec<(char, Event)>) -> Vec<Event> {
    if parts.is_empty() {
        return Vec::new();
    }
    if parts.len() == 1 {
        let (_, event) = parts.into_iter().next().expect("checked len == 1");
        return vec![event];
    }
    let raw: String = parts.into_iter().map(|(ch, _)| ch).collect();
    // Same normalization `ChatApp::handle_paste` applies: CRLF and lone CR
    // become LF, so a terminal that sends `\r` for paste line breaks gets
    // one newline per line, not two.
    let text = raw.replace("\r\n", "\n").replace('\r', "\n");
    vec![Event::Paste(text)]
}

// ─── Raw byte reassembly ────────────────────────────────────────────────────
//
// crossterm's parser reads bytes from the tty and keeps partial CSI sequences
// in its buffer — except a lone `ESC` at the end of a read, which it turns
// into the Escape key immediately. Over SSH (or when a terminal splits a
// mouse sequence across reads) the rest of `ESC[<64;20;5M` then arrives as
// plain characters and gets typed into the composer as garbage. This buffer
// mirrors pi-tui's `StdinBuffer`: it keeps an incomplete escape sequence until
// the next chunk arrives, and only flushes it after a timeout.

use std::time::{Duration, Instant};

const ESC: u8 = 0x1b;
const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

const DEFAULT_ESCAPE_TIMEOUT_MS: u64 = 10;
const DEFAULT_SSH_ESCAPE_TIMEOUT_MS: u64 = 100;
const DEFAULT_SEQUENCE_TIMEOUT_MS: u64 = 50;
const DEFAULT_SSH_SEQUENCE_TIMEOUT_MS: u64 = 200;

enum Scan {
    Complete(usize),
    Incomplete,
    Invalid,
}

/// Reassembles raw tty bytes into complete sequences and `crossterm::Event`s.
pub struct InputBuffer {
    buffer: Vec<u8>,
    paste_mode: bool,
    deadline: Option<Instant>,
    escape_timeout: Duration,
    sequence_timeout: Duration,
}

impl InputBuffer {
    pub fn new(escape_timeout: Duration, sequence_timeout: Duration) -> Self {
        Self {
            buffer: Vec::new(),
            paste_mode: false,
            deadline: None,
            escape_timeout,
            sequence_timeout,
        }
    }

    /// pi-tui uses a longer escape window over SSH, where a sequence can be
    /// split across ssh channel packets.
    pub fn from_env() -> Self {
        let ssh = ["SSH_CONNECTION", "SSH_TTY", "SSH_CLIENT"]
            .iter()
            .any(|key| std::env::var_os(key).is_some());
        let (escape, sequence) = if ssh {
            (DEFAULT_SSH_ESCAPE_TIMEOUT_MS, DEFAULT_SSH_SEQUENCE_TIMEOUT_MS)
        } else {
            (DEFAULT_ESCAPE_TIMEOUT_MS, DEFAULT_SEQUENCE_TIMEOUT_MS)
        };
        Self::new(
            Duration::from_millis(escape),
            Duration::from_millis(sequence),
        )
    }

    /// When an incomplete sequence should be flushed without more input.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Append raw bytes and return every complete event they unlocked.
    pub fn feed(&mut self, bytes: &[u8], now: Instant) -> Vec<Event> {
        self.buffer.extend_from_slice(bytes);
        self.collect(now)
    }

    /// Flush an incomplete sequence once its timeout elapsed.
    pub fn tick(&mut self, now: Instant) -> Vec<Event> {
        if self.paste_mode {
            return Vec::new();
        }
        match self.deadline {
            Some(deadline) if now >= deadline => {}
            _ => return Vec::new(),
        }
        self.deadline = None;
        let buffer = std::mem::take(&mut self.buffer);
        if buffer.is_empty() {
            return Vec::new();
        }
        if buffer[0] == ESC {
            // A lone ESC is the Escape key; a truncated escape sequence is
            // dropped instead of turning its tail into typed garbage.
            vec![key_event(KeyCode::Esc, KeyModifiers::NONE)]
        } else {
            parse_text(&buffer)
        }
    }

    fn collect(&mut self, now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        loop {
            if self.buffer.is_empty() {
                break;
            }
            if self.paste_mode {
                let Some(pos) = find_subslice(&self.buffer, PASTE_END) else {
                    break;
                };
                let content: Vec<u8> = self.buffer.drain(..pos).collect();
                self.buffer.drain(..PASTE_END.len());
                self.paste_mode = false;
                events.push(Event::Paste(
                    String::from_utf8_lossy(&content).into_owned(),
                ));
                continue;
            }
            match scan_sequence(&self.buffer) {
                Scan::Complete(len) => {
                    let sequence: Vec<u8> = self.buffer.drain(..len).collect();
                    if sequence == PASTE_START {
                        self.paste_mode = true;
                        continue;
                    }
                    events.extend(parse_sequence(&sequence));
                }
                Scan::Incomplete => break,
                Scan::Invalid => {
                    self.buffer.drain(..1);
                }
            }
        }
        if self.buffer.is_empty() || self.paste_mode {
            self.deadline = None;
        } else {
            let timeout = if self.buffer == [ESC] {
                self.escape_timeout
            } else {
                self.sequence_timeout
            };
            self.deadline = Some(now + timeout);
        }
        events
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn utf8_len(byte: u8) -> Option<usize> {
    match byte {
        0x00..=0x7f => Some(1),
        0xc0..=0xdf => Some(2),
        0xe0..=0xef => Some(3),
        0xf0..=0xf7 => Some(4),
        _ => None,
    }
}

fn scan_sequence(buffer: &[u8]) -> Scan {
    let Some(&first) = buffer.first() else {
        return Scan::Incomplete;
    };
    if first != ESC {
        if first < 0x80 {
            return Scan::Complete(1);
        }
        let Some(len) = utf8_len(first) else {
            return Scan::Invalid;
        };
        return if buffer.len() < len {
            Scan::Incomplete
        } else {
            Scan::Complete(len)
        };
    }
    if buffer.len() == 1 {
        return Scan::Incomplete;
    }
    match buffer[1] {
        b'[' => scan_csi(buffer),
        b'O' => {
            if buffer.len() < 3 {
                Scan::Incomplete
            } else {
                Scan::Complete(3)
            }
        }
        b']' => scan_string(buffer, true),
        b'P' | b'_' => scan_string(buffer, false),
        ESC => Scan::Complete(1),
        other => {
            if other < 0x80 {
                Scan::Complete(2)
            } else {
                let Some(len) = utf8_len(other) else {
                    return Scan::Invalid;
                };
                if buffer.len() < 1 + len {
                    Scan::Incomplete
                } else {
                    Scan::Complete(1 + len)
                }
            }
        }
    }
}

fn scan_csi(buffer: &[u8]) -> Scan {
    if buffer.starts_with(b"\x1b[M") {
        return if buffer.len() >= 6 {
            Scan::Complete(6)
        } else {
            Scan::Incomplete
        };
    }
    if buffer.len() < 3 {
        return Scan::Incomplete;
    }
    if buffer[2] == b'[' {
        return if buffer.len() >= 4 {
            Scan::Complete(4)
        } else {
            Scan::Incomplete
        };
    }
    for (idx, &byte) in buffer.iter().enumerate().skip(2) {
        if (0x40..=0x7e).contains(&byte) {
            return Scan::Complete(idx + 1);
        }
        if byte < 0x20 {
            return Scan::Invalid;
        }
    }
    Scan::Incomplete
}

fn scan_string(buffer: &[u8], allow_bel: bool) -> Scan {
    let mut idx = 2;
    while idx < buffer.len() {
        let byte = buffer[idx];
        if allow_bel && byte == 0x07 {
            return Scan::Complete(idx + 1);
        }
        if byte == ESC {
            if idx + 1 >= buffer.len() {
                return Scan::Incomplete;
            }
            if buffer[idx + 1] == b'\\' {
                return Scan::Complete(idx + 2);
            }
        }
        if byte == 0x18 || byte == 0x1a {
            return Scan::Complete(idx + 1);
        }
        idx += 1;
    }
    Scan::Incomplete
}

fn parse_sequence(sequence: &[u8]) -> Vec<Event> {
    if sequence.is_empty() {
        return Vec::new();
    }
    if sequence[0] != ESC {
        return parse_text(sequence);
    }
    if sequence.len() == 1 {
        return vec![key_event(KeyCode::Esc, KeyModifiers::NONE)];
    }
    match sequence[1] {
        b'[' => parse_csi(sequence),
        b'O' => parse_ss3(sequence),
        b']' | b'P' | b'_' => Vec::new(),
        _ => {
            let mut events = parse_text(&sequence[1..]);
            for event in &mut events {
                if let Event::Key(key) = event {
                    key.modifiers |= KeyModifiers::ALT;
                }
            }
            events
        }
    }
}

fn parse_text(bytes: &[u8]) -> Vec<Event> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        if bytes.len() == 1 && bytes[0] < 0x80 {
            return vec![ascii_event(bytes[0])];
        }
        return text.chars().map(char_event).collect();
    }
    bytes.iter().map(|&byte| ascii_event(byte)).collect()
}

fn ascii_event(byte: u8) -> Event {
    match byte {
        b'\r' => key_event(KeyCode::Enter, KeyModifiers::NONE),
        b'\n' => key_event(KeyCode::Char('j'), KeyModifiers::CONTROL),
        b'\t' => key_event(KeyCode::Tab, KeyModifiers::NONE),
        0x7f => key_event(KeyCode::Backspace, KeyModifiers::NONE),
        0 => key_event(KeyCode::Char(' '), KeyModifiers::CONTROL),
        0x01..=0x1a => key_event(
            KeyCode::Char((b'a' + byte - 1) as char),
            KeyModifiers::CONTROL,
        ),
        0x1c..=0x1f => key_event(
            KeyCode::Char((b'4' + byte - 0x1c) as char),
            KeyModifiers::CONTROL,
        ),
        0x20..=0x7e => char_event(byte as char),
        _ => key_event(KeyCode::Char('\u{fffd}'), KeyModifiers::NONE),
    }
}

fn char_event(ch: char) -> Event {
    match ch {
        '\r' => key_event(KeyCode::Enter, KeyModifiers::NONE),
        '\n' => key_event(KeyCode::Char('j'), KeyModifiers::CONTROL),
        '\t' => key_event(KeyCode::Tab, KeyModifiers::NONE),
        '\x7f' => key_event(KeyCode::Backspace, KeyModifiers::NONE),
        ch if ('\x01'..='\x1a').contains(&ch) => key_event(
            KeyCode::Char((b'a' + ch as u8 - 1) as char),
            KeyModifiers::CONTROL,
        ),
        ch if ('\x1c'..='\x1f').contains(&ch) => key_event(
            KeyCode::Char((b'4' + ch as u8 - 0x1c) as char),
            KeyModifiers::CONTROL,
        ),
        ch => {
            let modifiers = if ch.is_uppercase() {
                KeyModifiers::SHIFT
            } else {
                KeyModifiers::NONE
            };
            key_event(KeyCode::Char(ch), modifiers)
        }
    }
}

fn key_event(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}

fn key_event_with_kind(code: KeyCode, modifiers: KeyModifiers, kind: KeyEventKind) -> Event {
    Event::Key(KeyEvent::new_with_kind(code, modifiers, kind))
}

fn parse_modifiers(mask: u8) -> KeyModifiers {
    let mask = mask.saturating_sub(1);
    let mut modifiers = KeyModifiers::NONE;
    if mask & 1 != 0 {
        modifiers |= KeyModifiers::SHIFT;
    }
    if mask & 2 != 0 {
        modifiers |= KeyModifiers::ALT;
    }
    if mask & 4 != 0 {
        modifiers |= KeyModifiers::CONTROL;
    }
    if mask & 8 != 0 {
        modifiers |= KeyModifiers::SUPER;
    }
    if mask & 16 != 0 {
        modifiers |= KeyModifiers::HYPER;
    }
    if mask & 32 != 0 {
        modifiers |= KeyModifiers::META;
    }
    modifiers
}

fn parse_kind(code: Option<u8>) -> KeyEventKind {
    match code {
        Some(2) => KeyEventKind::Repeat,
        Some(3) => KeyEventKind::Release,
        _ => KeyEventKind::Press,
    }
}

fn parse_modifier_part(part: Option<&str>) -> (KeyModifiers, KeyEventKind) {
    let Some(part) = part else {
        return (KeyModifiers::NONE, KeyEventKind::Press);
    };
    let mut pieces = part.split(':');
    let mask = pieces
        .next()
        .and_then(|value| value.parse::<u8>().ok())
        .unwrap_or(1);
    let kind = pieces.next().and_then(|value| value.parse::<u8>().ok());
    (parse_modifiers(mask), parse_kind(kind))
}

fn parse_modifier_tail(payload: &[u8]) -> (KeyModifiers, KeyEventKind) {
    let Ok(text) = std::str::from_utf8(payload) else {
        return (KeyModifiers::NONE, KeyEventKind::Press);
    };
    let mut parts = text.split(';');
    let _first = parts.next();
    parse_modifier_part(parts.next())
}

fn parse_ss3(sequence: &[u8]) -> Vec<Event> {
    let Some(&key) = sequence.get(2) else {
        return Vec::new();
    };
    let code = match key {
        b'A' => KeyCode::Up,
        b'B' => KeyCode::Down,
        b'C' => KeyCode::Right,
        b'D' => KeyCode::Left,
        b'H' => KeyCode::Home,
        b'F' => KeyCode::End,
        value @ b'P'..=b'S' => KeyCode::F(1 + value - b'P'),
        _ => return Vec::new(),
    };
    vec![key_event(code, KeyModifiers::NONE)]
}

fn parse_csi(sequence: &[u8]) -> Vec<Event> {
    if sequence.starts_with(b"\x1b[M") && sequence.len() == 6 {
        return parse_x10_mouse(sequence);
    }
    if sequence.len() < 3 {
        return Vec::new();
    }
    let final_byte = sequence[sequence.len() - 1];
    if sequence.starts_with(b"\x1b[<") {
        return parse_sgr_mouse(sequence, final_byte);
    }
    let payload = &sequence[2..sequence.len() - 1];
    match final_byte {
        b'A' | b'B' | b'C' | b'D' | b'H' | b'F' => {
            let code = match final_byte {
                b'A' => KeyCode::Up,
                b'B' => KeyCode::Down,
                b'C' => KeyCode::Right,
                b'D' => KeyCode::Left,
                b'H' => KeyCode::Home,
                _ => KeyCode::End,
            };
            let (modifiers, kind) = parse_modifier_tail(payload);
            vec![key_event_with_kind(code, modifiers, kind)]
        }
        b'Z' => vec![key_event_with_kind(
            KeyCode::BackTab,
            KeyModifiers::SHIFT,
            KeyEventKind::Press,
        )],
        b'~' => parse_special_key(payload),
        b'u' => parse_csi_u(payload),
        b'M' => parse_rxvt_mouse(payload),
        b'I' => vec![Event::FocusGained],
        b'O' => vec![Event::FocusLost],
        _ => Vec::new(),
    }
}

fn parse_special_key(payload: &[u8]) -> Vec<Event> {
    let Ok(text) = std::str::from_utf8(payload) else {
        return Vec::new();
    };
    let mut parts = text.split(';');
    let Some(first) = parts.next().and_then(|value| value.parse::<u8>().ok()) else {
        return Vec::new();
    };
    let (modifiers, kind) = parse_modifier_part(parts.next());
    let code = match first {
        1 | 7 => KeyCode::Home,
        2 => KeyCode::Insert,
        3 => KeyCode::Delete,
        4 | 8 => KeyCode::End,
        5 => KeyCode::PageUp,
        6 => KeyCode::PageDown,
        11..=15 => KeyCode::F(first - 10),
        17..=21 => KeyCode::F(first - 11),
        23..=26 => KeyCode::F(first - 12),
        28..=29 => KeyCode::F(first - 15),
        31..=34 => KeyCode::F(first - 17),
        _ => return Vec::new(),
    };
    vec![key_event_with_kind(code, modifiers, kind)]
}

fn parse_csi_u(payload: &[u8]) -> Vec<Event> {
    let Ok(text) = std::str::from_utf8(payload) else {
        return Vec::new();
    };
    let mut parts = text.split(';');
    let Some(codepoint) = parts
        .next()
        .and_then(|value| value.split(':').next())
        .and_then(|value| value.parse::<u32>().ok())
    else {
        return Vec::new();
    };
    let (modifiers, kind) = parse_modifier_part(parts.next());
    let code = match codepoint {
        13 => KeyCode::Enter,
        27 => KeyCode::Esc,
        9 => {
            if modifiers.contains(KeyModifiers::SHIFT) {
                KeyCode::BackTab
            } else {
                KeyCode::Tab
            }
        }
        127 => KeyCode::Backspace,
        _ => match char::from_u32(codepoint) {
            Some('\r') => KeyCode::Enter,
            Some('\t') => KeyCode::Tab,
            Some('\x7f') => KeyCode::Backspace,
            Some(ch) => KeyCode::Char(ch),
            None => return Vec::new(),
        },
    };
    vec![key_event_with_kind(code, modifiers, kind)]
}

fn parse_sgr_mouse(sequence: &[u8], final_byte: u8) -> Vec<Event> {
    let Ok(text) = std::str::from_utf8(&sequence[3..sequence.len() - 1]) else {
        return Vec::new();
    };
    let mut parts = text.split(';');
    let (Some(cb), Some(column), Some(row)) = (
        parts.next().and_then(|value| value.parse::<u8>().ok()),
        parts.next().and_then(|value| value.parse::<u16>().ok()),
        parts.next().and_then(|value| value.parse::<u16>().ok()),
    ) else {
        return Vec::new();
    };
    let Some((mut kind, modifiers)) = parse_cb(cb) else {
        return Vec::new();
    };
    if final_byte == b'm' {
        kind = match kind {
            MouseEventKind::Down(button) => MouseEventKind::Up(button),
            other => other,
        };
    }
    vec![mouse_event(kind, column, row, modifiers)]
}

fn parse_rxvt_mouse(payload: &[u8]) -> Vec<Event> {
    let Ok(text) = std::str::from_utf8(payload) else {
        return Vec::new();
    };
    let mut parts = text.split(';');
    let (Some(cb), Some(column), Some(row)) = (
        parts
            .next()
            .and_then(|value| value.parse::<u8>().ok())
            .map(|value| value.saturating_sub(32)),
        parts.next().and_then(|value| value.parse::<u16>().ok()),
        parts.next().and_then(|value| value.parse::<u16>().ok()),
    ) else {
        return Vec::new();
    };
    let Some((kind, modifiers)) = parse_cb(cb) else {
        return Vec::new();
    };
    vec![mouse_event(kind, column, row, modifiers)]
}

fn parse_x10_mouse(sequence: &[u8]) -> Vec<Event> {
    let cb = sequence[3].saturating_sub(32);
    let column = u16::from(sequence[4].saturating_sub(32));
    let row = u16::from(sequence[5].saturating_sub(32));
    let Some((kind, modifiers)) = parse_cb(cb) else {
        return Vec::new();
    };
    vec![mouse_event(kind, column, row, modifiers)]
}

fn mouse_event(
    kind: MouseEventKind,
    column: u16,
    row: u16,
    modifiers: KeyModifiers,
) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        column: column.saturating_sub(1),
        row: row.saturating_sub(1),
        modifiers,
    })
}

fn parse_cb(cb: u8) -> Option<(MouseEventKind, KeyModifiers)> {
    let button_number = (cb & 0b0000_0011) | ((cb & 0b1100_0000) >> 4);
    let dragging = cb & 0b0010_0000 == 0b0010_0000;
    let kind = match (button_number, dragging) {
        (0, false) => MouseEventKind::Down(MouseButton::Left),
        (1, false) => MouseEventKind::Down(MouseButton::Middle),
        (2, false) => MouseEventKind::Down(MouseButton::Right),
        (0, true) => MouseEventKind::Drag(MouseButton::Left),
        (1, true) => MouseEventKind::Drag(MouseButton::Middle),
        (2, true) => MouseEventKind::Drag(MouseButton::Right),
        (3, false) => MouseEventKind::Up(MouseButton::Left),
        (3, true) | (4, true) | (5, true) => MouseEventKind::Moved,
        (4, false) => MouseEventKind::ScrollUp,
        (5, false) => MouseEventKind::ScrollDown,
        (6, false) => MouseEventKind::ScrollLeft,
        (7, false) => MouseEventKind::ScrollRight,
        _ => return None,
    };
    let mut modifiers = KeyModifiers::NONE;
    if cb & 0b0000_0100 != 0 {
        modifiers |= KeyModifiers::SHIFT;
    }
    if cb & 0b0000_1000 != 0 {
        modifiers |= KeyModifiers::ALT;
    }
    if cb & 0b0001_0000 != 0 {
        modifiers |= KeyModifiers::CONTROL;
    }
    Some((kind, modifiers))
}
