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

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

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
