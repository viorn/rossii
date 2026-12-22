use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use rossii::tui::input::{coalesce_burst, key_event_text};

fn char_ev(ch: char) -> Event {
    Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE))
}

fn enter_ev() -> Event {
    Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
}

fn ctrl_j() -> Event {
    Event::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL))
}

fn tab_ev() -> Event {
    Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE))
}

/// Feed `events` as a single burst (the reader sees all of them at once).
fn burst(events: Vec<Event>) -> Vec<Event> {
    let mut iter = events.into_iter();
    let first = iter.next().expect("non-empty");
    coalesce_burst(first, || iter.next())
}

#[test]
fn single_key_press_is_passed_through_untouched() {
    // One Enter is a submit, not a paste.
    assert_eq!(burst(vec![enter_ev()]), vec![enter_ev()]);
    assert_eq!(burst(vec![char_ev('a')]), vec![char_ev('a')]);
}

#[test]
fn unbracketed_paste_folds_into_one_paste_event() {
    // "/model list\r\nsecond line\r\nthird" as the terminal sends it
    // without bracketed-paste markers: \r→Enter, \n→Ctrl+J.
    let mut events = vec![];
    for ch in "/model list".chars() {
        events.push(char_ev(ch));
    }
    events.push(enter_ev()); // \r
    events.push(ctrl_j()); // \n
    for ch in "second line".chars() {
        events.push(char_ev(ch));
    }
    events.push(enter_ev());
    events.push(ctrl_j());
    for ch in "third".chars() {
        events.push(char_ev(ch));
    }

    let out = burst(events);
    assert_eq!(out.len(), 1, "one paste event: {out:?}");
    assert_eq!(
        out[0],
        Event::Paste("/model list\nsecond line\nthird".to_string())
    );
}

#[test]
fn paste_preserves_tabs() {
    let out = burst(vec![char_ev('a'), tab_ev(), char_ev('b')]);
    assert_eq!(out, vec![Event::Paste("a\tb".to_string())]);
}

#[test]
fn non_text_key_flushes_the_burst_and_is_kept() {
    // text burst, then an arrow key: the text becomes a Paste and the arrow
    // event is forwarded right after it.
    let arrow = Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    let out = burst(vec![char_ev('a'), char_ev('b'), arrow.clone()]);
    assert_eq!(
        out,
        vec![Event::Paste("ab".to_string()), arrow.clone()],
        "text collected before the non-text key is not dropped"
    );

    // A non-text key first: everything passes through key by key.
    let out = burst(vec![arrow.clone(), char_ev('a'), char_ev('b')]);
    assert_eq!(out[0], arrow);
}

#[test]
fn bracketed_paste_event_is_left_alone() {
    // A bracketed paste is forwarded as-is and left to the next read
    // (the following key stays queued in the reader).
    let paste = Event::Paste("x\ny".to_string());
    let out = burst(vec![paste.clone(), char_ev('a')]);
    assert_eq!(out, vec![paste]);
}

#[test]
fn key_event_text_maps_raw_bytes() {
    assert_eq!(key_event_text(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)), Some('\r'));
    assert_eq!(
        key_event_text(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL)),
        Some('\n')
    );
    assert_eq!(key_event_text(&KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)), Some('\t'));
    assert_eq!(
        key_event_text(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL)),
        None,
        "other Ctrl+letter is a shortcut, not paste text"
    );
    assert_eq!(
        key_event_text(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
        None
    );
}

// ─── Raw input buffering (split escape sequences, README-style) ─────────────

use std::time::{Duration, Instant};
use crossterm::event::{MouseButton, MouseEventKind};
use rossii::tui::input::InputBuffer;

fn raw_buffer() -> InputBuffer {
    InputBuffer::new(Duration::from_millis(100), Duration::from_millis(200))
}

fn mouse_of(event: &Event) -> &crossterm::event::MouseEvent {
    match event {
        Event::Mouse(mouse) => mouse,
        other => panic!("expected mouse, got {other:?}"),
    }
}

#[test]
fn split_sgr_mouse_sequence_is_reassembled_instead_of_typed() {
    let mut input = raw_buffer();
    let t = Instant::now();
    assert_eq!(input.feed(b"\x1b", t), vec![], "wait for the rest of ESC[");

    let events = input.feed(b"[<64;20;5M", t + Duration::from_millis(40));
    assert_eq!(events.len(), 1, "{events:?}");
    let mouse = mouse_of(&events[0]);
    assert_eq!(mouse.kind, MouseEventKind::ScrollUp);
    assert_eq!(mouse.column, 19);
    assert_eq!(mouse.row, 4);

    // Three-way split mid-CSI: no key events leak at any point.
    assert_eq!(input.feed(b"\x1b[<", t), vec![]);
    assert_eq!(input.feed(b"65;10", t + Duration::from_millis(20)), vec![]);
    let events = input.feed(b";7M", t + Duration::from_millis(40));
    assert_eq!(events.len(), 1, "{events:?}");
    let mouse = mouse_of(&events[0]);
    assert_eq!(mouse.kind, MouseEventKind::ScrollDown);
    assert_eq!(mouse.column, 9);
    assert_eq!(mouse.row, 6);
}

#[test]
fn shift_wheel_mouse_sequence_keeps_modifier() {
    let mut input = raw_buffer();
    let events = input.feed(b"\x1b[<68;20;5M", Instant::now());
    assert_eq!(events.len(), 1, "{events:?}");
    let mouse = mouse_of(&events[0]);
    assert_eq!(mouse.kind, MouseEventKind::ScrollUp);
    assert!(
        mouse.modifiers.contains(KeyModifiers::SHIFT),
        "Shift bit is preserved: {mouse:?}"
    );
}

#[test]
fn lone_escape_flushes_after_the_escape_timeout() {
    let mut input = raw_buffer();
    let t = Instant::now();
    assert_eq!(input.feed(b"\x1b", t), vec![]);
    assert_eq!(input.tick(t + Duration::from_millis(50)), vec![]);
    assert_eq!(
        input.tick(t + Duration::from_millis(101)),
        vec![Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))]
    );
    // Dogpile on timeout: a truncated CSI never turns into literal text.
    assert_eq!(input.feed(b"\x1b[<64", t), vec![]);
    let flushed = input.tick(t + Duration::from_millis(300));
    assert!(
        flushed.iter().all(|event| matches!(
            event,
            Event::Key(KeyEvent { code: KeyCode::Esc, .. })
        )),
        "no garbage chars after timeout: {flushed:?}"
    );
}

#[test]
fn csi_keys_mice_and_meta_keeps_map_like_crossterm() {
    let t = Instant::now();
    let one = |seq: &[u8]| {
        let mut input = raw_buffer();
        let events = input.feed(seq, t);
        assert_eq!(events.len(), 1, "seq {seq:?} -> {events:?}");
        events.into_iter().next().unwrap()
    };

    assert_eq!(
        one(b"\x1b[A"),
        Event::Key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE))
    );
    assert_eq!(
        one(b"\x1bOA"),
        Event::Key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE))
    );
    assert_eq!(
        one(b"\x1b[5~"),
        Event::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE))
    );
    assert_eq!(
        one(b"\x1b[6~"),
        Event::Key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE))
    );
    assert_eq!(
        one(b"\x1b[1;5A"),
        Event::Key(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL))
    );
    assert_eq!(
        one(b"\x1b[13;2u"),
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT))
    );
    assert_eq!(
        one(b"\x1b[Z"),
        Event::Key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT))
    );
    assert_eq!(
        one(b"\x1ba"),
        Event::Key(KeyEvent::new(
            KeyCode::Char('a'),
            KeyModifiers::ALT
        ))
    );
    assert_eq!(
        one(b"\r"),
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
    );
    assert_eq!(
        one(b"\n"),
        Event::Key(KeyEvent::new(
            KeyCode::Char('j'),
            KeyModifiers::CONTROL
        ))
    );
    assert_eq!(
        one(b"\x7f"),
        Event::Key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE))
    );

    let down = one(b"\x1b[<0;10;5M");
    let mouse = mouse_of(&down);
    assert_eq!(mouse.kind, MouseEventKind::Down(MouseButton::Left));
    assert_eq!((mouse.column, mouse.row), (9, 4));

    let up = one(b"\x1b[<0;10;5m");
    assert_eq!(mouse_of(&up).kind, MouseEventKind::Up(MouseButton::Left));

    let drag = one(b"\x1b[<32;12;6M");
    assert_eq!(mouse_of(&drag).kind, MouseEventKind::Drag(MouseButton::Left));

    let wheel_down = one(b"\x1b[<65;10;5M");
    assert_eq!(mouse_of(&wheel_down).kind, MouseEventKind::ScrollDown);
}

#[test]
fn bracketed_paste_split_across_chunks_is_one_paste_event() {
    let mut input = raw_buffer();
    let t = Instant::now();
    assert_eq!(input.feed(b"\x1b[200~hello", t), vec![]);
    assert_eq!(input.feed(b"\x1b[20", t + Duration::from_millis(30)), vec![]);
    let events = input.feed(b"1~world", t + Duration::from_millis(60));
    assert_eq!(events.first(), Some(&Event::Paste("hello".to_string())));
    let rest: Vec<char> = events[1..]
        .iter()
        .map(|event| match event {
            Event::Key(key) => match &key.code {
                KeyCode::Char(ch) => *ch,
                other => panic!("unexpected key {other:?}"),
            },
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(rest.iter().collect::<String>(), "world");
}

#[test]
fn utf8_chars_split_across_reads_are_not_typed_as_garbage() {
    let mut input = raw_buffer();
    let t = Instant::now();
    let bytes = "да".as_bytes();
    assert_eq!(input.feed(&bytes[..1], t), vec![]);
    let events = input.feed(&bytes[1..], t + Duration::from_millis(20));
    assert_eq!(
        events,
        vec![
            Event::Key(KeyEvent::new(KeyCode::Char('д'), KeyModifiers::NONE)),
            Event::Key(KeyEvent::new(KeyCode::Char('а'), KeyModifiers::NONE)),
        ]
    );
}
