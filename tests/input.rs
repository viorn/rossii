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
