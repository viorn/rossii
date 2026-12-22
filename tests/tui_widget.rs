//! Ratatui rendering tests for the chat screen (TestBackend).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use rossii::acp::block_mode::BlockMode;
use rossii::tui::app::ChatApp;
use rossii::tui::widget::{MouseOutcome, render_app};
use serde_json::json;

fn render(app: &ChatApp, width: u16, height: u16) -> (Vec<String>, ratatui::layout::Position) {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            render_app(frame, area, app);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let mut lines = Vec::new();
    for y in 0..height {
        let mut line = String::new();
        let mut x = 0;
        while x < width {
            let symbol = buffer[(x, y)].symbol();
            line.push_str(symbol);
            // Wide glyphs occupy the next cell with an empty placeholder.
            let cell_width = unicode_width::UnicodeWidthStr::width(symbol).max(1) as u16;
            x += cell_width;
        }
        lines.push(line.trim_end().to_string());
    }
    let cursor = terminal.backend().cursor_position();
    (lines, cursor)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn type_text(app: &mut ChatApp, text: &str) {
    for ch in text.chars() {
        app.handle_key(key(KeyCode::Char(ch)));
    }
}

fn menu_row<'a>(lines: &'a [String], command: &str) -> &'a str {
    let needle = format!("{command} —");
    lines
        .iter()
        .find(|line| {
            line.trim_start()
                .trim_start_matches('▶')
                .trim_start()
                .starts_with(&needle)
        })
        .unwrap_or_else(|| panic!("{command} entry visible: {lines:?}"))
}

#[test]
fn renders_header_transcript_composer_and_status() {
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("openai", "gpt-5");
    app.set_cwd("/tmp/project");
    app.set_set_label(Some("work"));
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "user_message_chunk",
            "messageId": "u1",
            "content": {"type": "text", "text": "question"}
        }}));
    app.transcript_mut().close_user();
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": "Hello world"}
        }}));
    type_text(&mut app, "draft");

    let (lines, cursor) = render(&app, 80, 10);
    assert!(lines[0].contains("/tmp/project"), "{:?}", lines[0]);
    assert!(!lines[0].contains("rossii chat"), "{:?}", lines[0]);
    assert!(!lines[0].contains("openai/gpt-5"), "no model in the header: {:?}", lines[0]);
    let body = lines.join("\n");
    assert!(body.contains(" ▌ question"), "{body}");
    assert!(body.contains("💬 Answer · 11 chars"), "{body}");
    assert!(body.contains(" Hello world"), "{body}");
    assert!(lines[7].contains("draft"), "composer between the separators: {:?}", lines);
    assert!(lines[9].contains("openai/gpt-5"), "status line: {:?}", lines[9]);
    assert!(lines[9].contains("set: work"));
    assert_eq!(cursor.x, 5, "cursor after the draft");
    assert_eq!(cursor.y, 7);
}

#[test]
fn renders_loader_line_above_the_composer() {
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("openai", "gpt-5");
    app.transcript_mut().set_busy(true);
    app.transcript_mut().set_loader_cancelling();
    let (lines, _) = render(&app, 80, 10);
    assert!(lines.iter().any(|l| l.contains("cancelling…")), "{lines:?}");
    assert!(lines[5].contains("cancelling…"), "{lines:?}");
    assert!(
        lines[5].starts_with(&format!(" {}", app.loader_frame())),
        "loader is indented by one cell like the transcript: {:?}",
        lines[5]
    );
    assert!(lines[9].contains("openai/gpt-5"), "{lines:?}");
}

#[test]
fn renders_completion_menu_with_selection() {
    let mut app = ChatApp::new(BlockMode::Closed);
    type_text(&mut app, "/");
    let (lines, _) = render(&app, 80, 16);
    let config_line = menu_row(&lines, "config");
    assert!(config_line.trim_start().starts_with('▶'), "{config_line:?}");
    let model_line = menu_row(&lines, "model");
    assert!(!model_line.trim_start().starts_with('▶'), "{model_line:?}");

    app.handle_key(key(KeyCode::Down));
    let (lines, _) = render(&app, 80, 16);
    let config_line = menu_row(&lines, "config");
    let settings_line = menu_row(&lines, "settings");
    let model_line = menu_row(&lines, "model");
    assert!(!config_line.trim_start().starts_with('▶'), "{config_line:?}");
    assert!(settings_line.trim_start().starts_with('▶'), "{settings_line:?}");
    assert!(!model_line.trim_start().starts_with('▶'), "{model_line:?}");
}

#[test]
fn multiline_composer_cursor_lands_on_the_right_line() {
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    type_text(&mut app, "first");
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
    type_text(&mut app, "sec");
    let (lines, cursor) = render(&app, 40, 10);
    assert!(lines[6].contains("first"), "{lines:?}");
    assert!(lines[7].contains("sec"), "{lines:?}");
    assert_eq!(cursor.x, 3);
    assert_eq!(cursor.y, 7);
    assert!(lines[9].contains("p/m"), "{lines:?}");
}

#[test]
fn long_draft_wraps_inside_the_composer_and_moves_the_cursor() {
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    type_text(&mut app, "alpha beta gamma delta");
    let (lines, cursor) = render(&app, 20, 10);
    let composer_row = lines
        .iter()
        .position(|line| line.contains("alpha beta gamma"))
        .unwrap_or_else(|| panic!("first wrapped row visible: {lines:?}"));
    assert_eq!(lines[composer_row].trim_end(), "alpha beta gamma");
    assert_eq!(lines[composer_row + 1].trim_end(), "delta");
    assert!(
        lines[composer_row - 1].chars().all(|ch| ch == '─'),
        "separator above the two-row composer: {:?}",
        lines[composer_row - 1]
    );
    assert!(
        lines[composer_row + 2].chars().all(|ch| ch == '─'),
        "separator below the two-row composer: {:?}",
        lines[composer_row + 2]
    );
    assert_eq!(cursor.x, 5, "cursor at the end of 'delta'");
    assert_eq!(cursor.y as usize, composer_row + 1);
}

#[test]
fn scrolling_shows_earlier_lines() {
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    let text: String = (0..30)
        .map(|i| format!("line-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": text}
        }}));
    let (lines, _) = render(&app, 40, 20);
    let body = lines.join("\n");
    assert!(body.contains("line-29"), "follows the bottom:\n{body}");
    assert!(!body.contains("line-00"), "{body}");

    // PageUp moves a viewport minus the 4-line overlap (15 transcript rows →
    // 11 lines here), so the view shifts from 15..=29 to 4..=18.
    app.handle_key(key(KeyCode::PageUp));
    let (lines, _) = render(&app, 40, 20);
    let body = lines.join("\n");
    assert!(!body.contains("line-29"), "scrolled up:\n{body}");
    assert!(body.contains("line-18"), "oldest visible line after PageUp:\n{body}");
    assert!(!body.contains("line-19"), "one page up hides line-19:\n{body}");
    assert!(!body.contains("line-03"), "did not overshoot the page:\n{body}");
}

#[test]
fn new_content_does_not_drag_a_scrolled_up_view() {
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    let text: String = (0..30)
        .map(|i| format!("line-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": text}
        }}));
    let (lines, _) = render(&app, 40, 20);
    assert!(lines.join("\n").contains("line-29"), "starts at the bottom");

    // Scroll up one page: 15 transcript rows → 11 lines, so 4..=18 is visible.
    app.handle_key(key(KeyCode::PageUp));
    let (before, _) = render(&app, 40, 20);
    let before = before.join("\n");
    assert!(before.contains("line-18"), "{before}");
    assert!(!before.contains("line-19"), "{before}");

    // Stream more lines at the bottom while the user is reading in the middle.
    let more = format!(
        "\n{}",
        (30..40)
            .map(|i| format!("line-{i:02}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": more}
        }}));
    let (after, _) = render(&app, 40, 20);
    let after = after.join("\n");
    assert!(after.contains("line-18"), "view stayed put:\n{after}");
    assert!(!after.contains("line-19"), "view did not shift down:\n{after}");
    assert!(!after.contains("line-39"), "new bottom is off-screen:\n{after}");
}

#[test]
fn streaming_follows_the_bottom_while_at_bottom() {
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    let text: String = (0..30)
        .map(|i| format!("line-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": text}
        }}));
    let (lines, _) = render(&app, 40, 20);
    assert!(lines.join("\n").contains("line-29"));
    let more = format!(
        "\n{}",
        (30..40)
            .map(|i| format!("line-{i:02}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": more}
        }}));
    let (lines, _) = render(&app, 40, 20);
    let body = lines.join("\n");
    assert!(body.contains("line-39"), "still follows the bottom:\n{body}");
    assert!(!body.contains("line-00"), "{body}");
}

#[test]
fn scrolling_back_to_bottom_resumes_following() {
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    let text: String = (0..30)
        .map(|i| format!("line-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": text}
        }}));
    render(&app, 40, 20);
    app.handle_key(key(KeyCode::PageUp));
    let more = format!(
        "\n{}",
        (30..40)
            .map(|i| format!("line-{i:02}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": more}
        }}));
    let (lines, _) = render(&app, 40, 20);
    assert!(!lines.join("\n").contains("line-39"), "scrolled up stays put");

    // PageDown back to the very bottom.
    while app.scroll_from_bottom() > 0 {
        app.handle_key(key(KeyCode::PageDown));
    }
    let (lines, _) = render(&app, 40, 20);
    assert!(lines.join("\n").contains("line-39"), "bottom visible again");

    // Once at the bottom, streaming follows again.
    let more = format!(
        "\n{}",
        (40..50)
            .map(|i| format!("line-{i:02}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": more}
        }}));
    let (lines, _) = render(&app, 40, 20);
    let body = lines.join("\n");
    assert!(body.contains("line-49"), "follow resumed:\n{body}");
    assert!(!body.contains("line-34"), "{body}");
}

#[test]
fn wheel_scrolls_exactly_one_line_per_notch() {
    use crossterm::event::{MouseEvent, MouseEventKind, KeyModifiers as MouseModifiers};
    use ratatui::layout::Rect;
    use rossii::tui::widget::handle_mouse;

    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    let text: String = (0..30)
        .map(|i| format!("line-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": text}
        }}));
    render(&app, 40, 10);
    let area = Rect::new(0, 0, 40, 10);
    let wheel = |kind| MouseEvent {
        kind,
        column: 10,
        row: 3,
        modifiers: MouseModifiers::NONE,
    };

    // The original pi-tui alt-screen scrolls one line per wheel notch (its
    // default `wheelScrollLines` is 1), not a fixed multi-line step.
    assert_eq!(
        handle_mouse(&mut app, area, wheel(MouseEventKind::ScrollUp)),
        MouseOutcome::Handled
    );
    assert_eq!(app.scroll_from_bottom(), 1, "one line per notch up");
    handle_mouse(&mut app, area, wheel(MouseEventKind::ScrollUp));
    assert_eq!(app.scroll_from_bottom(), 2, "a second notch adds one line");
    handle_mouse(&mut app, area, wheel(MouseEventKind::ScrollDown));
    assert_eq!(app.scroll_from_bottom(), 1, "one line per notch down");
}

#[test]
fn shift_wheel_scrolls_faster() {
    use crossterm::event::{MouseEvent, MouseEventKind};
    use ratatui::layout::Rect;
    use rossii::tui::widget::{MouseOutcome, handle_mouse};

    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    let text: String = (0..30)
        .map(|i| format!("line-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": text}
        }}));
    render(&app, 40, 10);
    let area = Rect::new(0, 0, 40, 10);
    let wheel = |kind, modifiers| MouseEvent {
        kind,
        column: 10,
        row: 3,
        modifiers,
    };

    assert_eq!(
        handle_mouse(
            &mut app,
            area,
            wheel(MouseEventKind::ScrollUp, KeyModifiers::SHIFT)
        ),
        MouseOutcome::Handled
    );
    assert_eq!(app.scroll_from_bottom(), 3, "Shift+wheel defaults to ×3");
    handle_mouse(
        &mut app,
        area,
        wheel(MouseEventKind::ScrollDown, KeyModifiers::SHIFT),
    );
    assert_eq!(app.scroll_from_bottom(), 0);

    app.set_scroll_wheel_lines(2);
    app.set_scroll_shift_multiplier(5);
    handle_mouse(
        &mut app,
        area,
        wheel(MouseEventKind::ScrollUp, KeyModifiers::SHIFT),
    );
    assert_eq!(app.scroll_from_bottom(), 10, "×5 of a 2-line wheel step");
    handle_mouse(
        &mut app,
        area,
        wheel(MouseEventKind::ScrollDown, KeyModifiers::SHIFT),
    );
    assert_eq!(app.scroll_from_bottom(), 0);

    // Shift alone decides the multiplier; plain wheel keeps its step.
    handle_mouse(
        &mut app,
        area,
        wheel(MouseEventKind::ScrollUp, KeyModifiers::NONE),
    );
    assert_eq!(app.scroll_from_bottom(), 2);
}

#[test]
fn renders_permission_prompt_above_the_composer() {
    use rossii::acp::handlers::{PermissionOption, PermissionPrompt};
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    app.set_permission_prompt(Some(PermissionPrompt {
        title: "Run ls".into(),
        selected: 0,
        options: vec![
            PermissionOption {
                option_id: "allow".into(),
                name: "Allow".into(),
                description: Some("Run once".into()),
            },
            PermissionOption {
                option_id: "deny".into(),
                name: "Deny".into(),
                description: None,
            },
        ],
    }));
    let (lines, _) = render(&app, 80, 12);
    let body = lines.join("\n");
    assert!(body.contains("⚡ Run ls"), "{body}");
    let title_row = lines.iter().position(|line| line.contains("⚡ Run ls")).unwrap();
    assert!(
        lines[title_row - 1].chars().all(|ch| ch == '─') && lines[title_row - 1].chars().count() == 80,
        "rule above the permission overlay: {:?}",
        lines
    );
    let allow_line = lines.iter().find(|line| line.contains("Allow")).unwrap();
    assert!(allow_line.trim_start().starts_with('▶'), "{allow_line:?}");
    assert!(allow_line.contains("Run once"));
    let deny_line = lines.iter().find(|line| line.contains("Deny")).unwrap();
    assert!(!deny_line.trim_start().starts_with('▶'), "{deny_line:?}");
    assert!(lines[11].contains("p/m"), "{lines:?}");
    assert!(lines[10].chars().all(|ch| ch == '─'), "separator row 10: {lines:?}");
    assert!(lines[9].trim().is_empty(), "composer row 9: {lines:?}");
}

#[test]
fn renders_choice_menu_overlay_with_filter() {
    use rossii::tui::app::{ChoiceItem, ChoiceMenu};
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("openai", "gpt-5");
    let items: Vec<ChoiceItem> = (0..12)
        .map(|index| ChoiceItem {
            value: format!("model-{index}"),
            label: format!("Model {index}"),
            description: if index == 0 { Some("current".into()) } else { None },
        })
        .collect();
    app.set_choice_menu(Some(ChoiceMenu::new("Select Model", items)));
    let (lines, _) = render(&app, 80, 20);
    assert!(lines.iter().any(|line| line.contains("⚙ Select Model")), "{lines:?}");
    let title_row = lines
        .iter()
        .position(|line| line.contains("⚙ Select Model"))
        .unwrap();
    assert!(
        lines[title_row - 1].chars().all(|ch| ch == '─') && lines[title_row - 1].chars().count() == 80,
        "rule above the choice overlay: {:?}",
        lines
    );
    assert!(lines.iter().any(|line| line.trim() == "Search: type to filter"), "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("▶ Model 0 — current")), "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("Model 9")), "{lines:?}");
    assert!(!lines.iter().any(|line| line.contains("Model 10")), "window shows 10 rows: {lines:?}");
    assert!(
        lines.iter().any(|line| line.contains("(1/12)")),
        "scroll position shows the hidden entries: {lines:?}"
    );

    type_text(&mut app, "model-11");
    let (lines, _) = render(&app, 80, 20);
    assert!(lines.iter().any(|line| line.contains("Search: model-11▏")), "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("▶ Model 11")), "{lines:?}");
    assert!(!lines.iter().any(|line| line.contains("Model 0 ")), "{lines:?}");
}

#[test]
fn renders_separators_around_the_composer() {
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    type_text(&mut app, "draft");
    let (lines, cursor) = render(&app, 40, 10);
    let composer_row = lines
        .iter()
        .position(|line| line.contains("draft"))
        .expect("composer visible");
    assert!(
        lines[composer_row - 1].chars().all(|ch| ch == '─') && lines[composer_row - 1].chars().count() == 40,
        "separator above composer: {:?}",
        lines
    );
    assert!(
        lines[composer_row + 1].chars().all(|ch| ch == '─') && lines[composer_row + 1].chars().count() == 40,
        "separator below composer: {:?}",
        lines
    );
    assert!(lines[composer_row + 2].contains("p/m"), "status below separator: {:?}", lines);
    assert_eq!(cursor.y as usize, composer_row);
}

#[test]
fn clicking_a_block_bar_toggles_it_and_wheel_scrolls() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind, KeyModifiers as MouseModifiers};
    use ratatui::layout::Rect;
    use rossii::tui::widget::handle_mouse;

    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    for update in [
        json!({"sessionUpdate": "user_message_chunk", "messageId": "u1", "content": {"type": "text", "text": "question"}}),
        json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "hmm"}}),
        json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "shell · ls", "status": "completed", "rawInput": {"command": "ls"}}),
        json!({"sessionUpdate": "agent_message_chunk", "messageId": "m1", "content": {"type": "text", "text": "answer"}}),
    ] {
        app.transcript_mut()
            .handle_session_update(&json!({"update": update}));
    }
    let (lines, _) = render(&app, 80, 14);
    let work_row = lines
        .iter()
        .position(|line| line.contains("▸ Working"))
        .expect("collapsed Working bar visible") as u16;
    let area = Rect::new(0, 0, 80, 14);
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 3,
        row: work_row,
        modifiers: MouseModifiers::NONE,
    };
    let release = MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: 3,
        row: work_row,
        modifiers: MouseModifiers::NONE,
    };
    assert_eq!(handle_mouse(&mut app, area, click), MouseOutcome::Handled);
    assert_eq!(
        handle_mouse(&mut app, area, release),
        MouseOutcome::Handled,
        "a click without drag toggles on release"
    );
    let (lines, _) = render(&app, 80, 14);
    let body = lines.join("\n");
    assert!(body.contains("▾ Working"), "{body}");
    assert!(body.contains("Tools · 1"), "{body}");

    // A click on an empty transcript row does nothing and is not swallowed.
    let empty_click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 3,
        row: 1,
        modifiers: MouseModifiers::NONE,
    };
    let empty_release = MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: 3,
        row: 1,
        modifiers: MouseModifiers::NONE,
    };
    // The press only starts a (never-completed) selection; the release is the
    // one that finds nothing to toggle and is not swallowed.
    assert_eq!(handle_mouse(&mut app, area, empty_click), MouseOutcome::Handled);
    assert_eq!(handle_mouse(&mut app, area, empty_release), MouseOutcome::Ignored);

    // Wheel scrolls the transcript.
    let wheel = MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 10,
        row: 3,
        modifiers: MouseModifiers::NONE,
    };
    assert_eq!(handle_mouse(&mut app, area, wheel), MouseOutcome::Handled);
    assert!(app.scroll_from_bottom() > 0);
}

#[test]
fn dragging_the_mouse_selects_text_and_copies_it_on_release() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind, KeyModifiers as MouseModifiers};
    use ratatui::layout::Rect;
    use rossii::tui::widget::{MouseOutcome, handle_mouse};

    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    app.transcript_mut().handle_session_update(&json!({
        "update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": "Hello world"}
        }
    }));
    let (lines, _) = render(&app, 80, 10);
    let row = lines
        .iter()
        .position(|line| line.contains("Hello world"))
        .expect("answer visible") as u16;
    let area = Rect::new(0, 0, 80, 10);
    // " Hello world": col 2 is 'e', col 6 is the space before "world".
    let down = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 2,
        row,
        modifiers: MouseModifiers::NONE,
    };
    let drag = MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: 6,
        row,
        modifiers: MouseModifiers::NONE,
    };
    let up = MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: 6,
        row,
        modifiers: MouseModifiers::NONE,
    };
    assert_eq!(handle_mouse(&mut app, area, down), MouseOutcome::Handled);
    assert_eq!(handle_mouse(&mut app, area, drag), MouseOutcome::Handled);
    assert_eq!(
        handle_mouse(&mut app, area, up),
        MouseOutcome::Copy("ello".to_string())
    );

    assert_eq!(app.flash_message(), Some("Copied!"));

    // The selected cells are highlighted while the selection is alive.
    let backend = TestBackend::new(80, 10);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            render_app(frame, area, &app);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let reversed = |x: u16| {
        buffer[(x, row)]
            .style()
            .add_modifier
            .contains(ratatui::style::Modifier::REVERSED)
    };
    assert!(!reversed(1), "cell before the selection is plain");
    assert!(reversed(2), "first selected cell is highlighted");
    assert!(reversed(5), "last selected cell is highlighted");
    assert!(!reversed(6), "cell after the selection is plain");

    // A " Copied! " flash sits at the top-right corner, reverse video.
    let top = (0..80).map(|x| buffer[(x, 0)].symbol().to_string()).collect::<String>();
    assert!(top.ends_with(" Copied! "), "flash at the top right: {top:?}");
    assert!(buffer[(72, 0)].style().add_modifier.contains(ratatui::style::Modifier::REVERSED));
    assert!(!buffer[(0, 0)].style().add_modifier.contains(ratatui::style::Modifier::REVERSED));
    for _ in 0..40 {
        if app.tick_flash() == false {
            break;
        }
    }
    let (lines, _) = render(&app, 80, 10);
    assert!(!lines[0].contains("Copied!"), "flash expires: {:?}", lines[0]);
}

#[test]
fn a_click_without_drag_clears_the_selection_and_still_toggles() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind, KeyModifiers as MouseModifiers};
    use ratatui::layout::Rect;
    use rossii::tui::widget::{MouseOutcome, handle_mouse};

    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    app.transcript_mut().handle_session_update(&json!({
        "update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": "Hello world"}
        }
    }));
    let (lines, _) = render(&app, 80, 10);
    let row = lines
        .iter()
        .position(|line| line.contains("Hello world"))
        .expect("answer visible") as u16;
    let area = Rect::new(0, 0, 80, 10);
    let mouse = |kind| MouseEvent {
        kind,
        column: 2,
        row,
        modifiers: MouseModifiers::NONE,
    };
    let _ = handle_mouse(&mut app, area, mouse(MouseEventKind::Down(MouseButton::Left)));
    let _ = handle_mouse(
        &mut app,
        area,
        MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: 6,
            row,
            modifiers: MouseModifiers::NONE,
        },
    );
    assert!(app.selection().has_range());
    let _ = handle_mouse(
        &mut app,
        area,
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: 6,
            row,
            modifiers: MouseModifiers::NONE,
        },
    );

    // A fresh press/release without dragging drops the old selection.
    assert_eq!(
        handle_mouse(
            &mut app,
            area,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 2,
                row,
                modifiers: MouseModifiers::NONE,
            }
        ),
        MouseOutcome::Handled
    );
    let _ = handle_mouse(
        &mut app,
        area,
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: 2,
            row,
            modifiers: MouseModifiers::NONE,
        },
    );
    assert!(!app.selection().has_range(), "plain click clears the selection");
}

#[test]
fn overscrolling_clamps_to_the_top_instead_of_blank() {
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    for i in 0..30 {
        app.transcript_mut()
            .handle_session_update(&json!({"update": {
                "sessionUpdate": "user_message_chunk",
                "messageId": format!("u{i}"),
                "content": {"type": "text", "text": format!("question {i}")}
            }}));
        app.transcript_mut().close_user();
    }
    for _ in 0..100 {
        app.handle_key(key(KeyCode::PageUp));
    }
    let (lines, _) = render(&app, 80, 14);
    let body = lines.join("\n");
    assert!(
        body.contains("question 0"),
        "scrolling past the top must clamp and show the earliest lines: {lines:?}"
    );
    assert!(
        lines[1].trim_start().starts_with('▌') || lines[2].contains("question 0"),
        "transcript is not blank: {lines:?}"
    );
}

#[test]
fn modal_overlay_does_not_shift_history_and_clears_on_esc() {
    use rossii::tui::app::{ChoiceItem, ChoiceMenu};

    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    for i in 0..20 {
        app.transcript_mut()
            .handle_session_update(&json!({"update": {
                "sessionUpdate": "user_message_chunk",
                "messageId": format!("u{i}"),
                "content": {"type": "text", "text": format!("question {i}")}
            }}));
        app.transcript_mut().close_user();
    }

    let mut terminal = Terminal::new(TestBackend::new(60, 16)).unwrap();
    let snapshot = |terminal: &Terminal<TestBackend>| -> Vec<String> {
        let buffer = terminal.backend().buffer();
        (0..16u16)
            .map(|y| {
                let mut line = String::new();
                for x in 0..60u16 {
                    line.push_str(buffer[(x, y)].symbol());
                }
                line.trim_end().to_string()
            })
            .collect()
    };

    terminal
        .draw(|frame| {
            let area = frame.area();
            render_app(frame, area, &app);
        })
        .unwrap();
    let before = snapshot(&terminal);
    let top_line = before[1].clone();
    assert!(top_line.contains("question"), "transcript on screen: {before:?}");

    let items: Vec<ChoiceItem> = (0..4)
        .map(|index| ChoiceItem {
            value: format!("m{index}"),
            label: format!("Model {index}"),
            description: None,
        })
        .collect();
    app.set_choice_menu(Some(ChoiceMenu::new("Select Model", items)));
    terminal
        .draw(|frame| {
            let area = frame.area();
            render_app(frame, area, &app);
        })
        .unwrap();
    let with_modal = snapshot(&terminal);
    assert!(
        with_modal.iter().any(|line| line.contains("Select Model")),
        "modal rendered: {with_modal:?}"
    );
    assert_eq!(
        with_modal[1], top_line,
        "opening a modal must not shift the transcript: {with_modal:?}"
    );

    assert_eq!(app.handle_key(key(KeyCode::Esc)), rossii::tui::app::AppAction::Choice(None));
    assert!(app.choice_menu().is_none());
    terminal
        .draw(|frame| {
            let area = frame.area();
            render_app(frame, area, &app);
        })
        .unwrap();
    let after = snapshot(&terminal);
    assert!(
        !after
            .iter()
            .any(|line| line.contains("Select Model") || line.contains("Search:")),
        "Esc clears the modal from the screen: {after:?}"
    );
    assert_eq!(after[1], top_line, "history stays in place after Esc: {after:?}");
}

#[test]
fn transcript_selection_highlight_does_not_bleed_onto_a_modal() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind, KeyModifiers as MouseModifiers};
    use ratatui::layout::Rect;
    use rossii::tui::app::{ChoiceItem, ChoiceMenu};
    use rossii::tui::widget::handle_mouse;

    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    for i in 0..20 {
        app.transcript_mut()
            .handle_session_update(&json!({"update": {
                "sessionUpdate": "user_message_chunk",
                "messageId": format!("u{i}"),
                "content": {"type": "text", "text": format!("question {i}")}
            }}));
        app.transcript_mut().close_user();
    }
    // Coloured markdown at the bottom of the transcript: its fg colours and
    // modifiers must not survive on the modal rows painted over it.
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": "# Heading\n\n- **bold** item\n\n[link](https://example.com)\n\nplain"}
        }}));

    let area = Rect::new(0, 0, 60, 16);
    // Select from a row near the top of the transcript down to its bottom row,
    // i.e. across the rows the modal will later overlay.
    let mouse = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: MouseModifiers::NONE,
    };
    handle_mouse(&mut app, area, mouse(MouseEventKind::Down(MouseButton::Left), 2, 2));
    handle_mouse(&mut app, area, mouse(MouseEventKind::Drag(MouseButton::Left), 20, 11));
    handle_mouse(&mut app, area, mouse(MouseEventKind::Up(MouseButton::Left), 20, 11));
    assert!(app.selection().has_range(), "selection is active");

    let draw = |app: &ChatApp| {
        let backend = TestBackend::new(60, 16);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_app(frame, area, app);
            })
            .unwrap();
        terminal.backend().buffer().clone()
    };

    // Transcript bottom is rows 1..=11; the 7-row modal covers 5..=11.
    let modal_top = 5u16;
    let modal_rows = 7u16;
    let before = draw(&app);
    let colored_under_modal_before = (modal_top..modal_top + modal_rows).any(|y| {
        (0..60u16).any(|x| {
            before[(x, y)].style().fg != Some(ratatui::style::Color::Reset)
        })
    });
    assert!(
        colored_under_modal_before,
        "markdown colours are present under the future modal"
    );

    let items: Vec<ChoiceItem> = (0..4)
        .map(|index| ChoiceItem {
            value: format!("m{index}"),
            label: format!("Model {index}"),
            description: None,
        })
        .collect();
    app.set_choice_menu(Some(ChoiceMenu::new("Select Model", items)));

    let buffer = draw(&app);
    let row_text = |y: u16| {
        (0..60)
            .map(|x| buffer[(x, y)].symbol().to_string())
            .collect::<String>()
    };
    let title_row = (0..16)
        .find(|&y| row_text(y).contains("Select Model"))
        .expect("modal rendered");
    assert_eq!(title_row, modal_top + 1, "rule above the modal title");
    assert!(
        row_text(modal_top).starts_with('─'),
        "the overlay rule sits on top of the modal"
    );
    for y in modal_top..modal_top + modal_rows {
        for x in 0..60 {
            let style = buffer[(x, y)].style();
            assert_eq!(
                style.fg,
                Some(ratatui::style::Color::Reset),
                "modal cell ({x}, {y}) keeps the transcript fg colour"
            );
            assert!(
                style.add_modifier.is_empty(),
                "modal cell ({x}, {y}) keeps transcript modifiers: {:?}",
                style.add_modifier
            );
        }
    }
    let transcript_above = (0..modal_top)
        .any(|y| (0..60).any(|x| !buffer[(x, y as u16)].style().add_modifier.is_empty()));
    assert!(transcript_above, "the selection is still highlighted on history above the modal");
}

#[test]
fn empty_composer_shows_the_turn_hint_as_placeholder() {
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    app.transcript_mut().set_busy(true);
    app.transcript_mut().set_loader_phase("thinking…");
    let (lines, cursor) = render(&app, 80, 10);
    let loader = lines.iter().find(|line| line.contains("thinking…")).unwrap();
    assert!(
        !loader.contains("Enter — add"),
        "hints moved out of the spinner: {loader:?}"
    );
    let composer = lines
        .iter()
        .find(|line| line.contains("Enter — add to this turn · Esc — cancel"))
        .unwrap_or_else(|| panic!("composer placeholder missing: {lines:?}"));
    assert_eq!(composer.trim(), "Enter — add to this turn · Esc — cancel");
    assert_eq!(cursor.y as usize, lines.iter().position(|l| l.contains("Enter — add")).unwrap());

    // Typing replaces the placeholder.
    type_text(&mut app, "draft");
    let (lines, _) = render(&app, 80, 10);
    assert!(lines.iter().any(|l| l.contains("draft")), "{lines:?}");
    assert!(
        !lines.iter().any(|l| l.contains("Enter — add to this turn")),
        "placeholder must vanish once there is text: {lines:?}"
    );

    // Cancelling hides the hint too.
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    app.transcript_mut().set_busy(true);
    app.transcript_mut().set_loader_cancelling();
    let (lines, _) = render(&app, 80, 10);
    assert!(lines.iter().any(|l| l.contains("cancelling…")), "{lines:?}");
    assert!(
        !lines.iter().any(|l| l.contains("Esc — cancel")),
        "no hint while cancelling: {lines:?}"
    );
}

#[test]
fn dragging_past_the_transcript_edge_autoscrolls_and_extends_the_selection() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind, KeyModifiers as MouseModifiers};
    use ratatui::layout::Rect;
    use rossii::tui::widget::{MouseOutcome, handle_mouse};

    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    for i in 0..30 {
        app.transcript_mut().handle_session_update(&json!({
            "update": {
                "sessionUpdate": "user_message_chunk",
                "messageId": format!("u{i}"),
                "content": {"type": "text", "text": format!("question {i:02}")}
            }
        }));
        app.transcript_mut().close_user();
    }
    let (lines, _) = render(&app, 60, 12);
    assert!(lines[1].contains("question 26"), "bottom of history first: {:?}", lines);
    let area = Rect::new(0, 0, 60, 12);
    let mouse = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: MouseModifiers::NONE,
    };

    // Press in the middle, then drag onto the top row of the transcript.
    assert_eq!(
        handle_mouse(&mut app, area, mouse(MouseEventKind::Down(MouseButton::Left), 3, 4)),
        MouseOutcome::Handled
    );
    assert_eq!(
        handle_mouse(&mut app, area, mouse(MouseEventKind::Drag(MouseButton::Left), 3, 1)),
        MouseOutcome::Handled
    );
    assert_eq!(app.scroll_from_bottom(), 0, "scroll starts only on the timer tick");
    assert!(app.tick_selection_autoscroll(), "tick scrolls toward the pointer");
    assert!(app.scroll_from_bottom() > 0, "scrolled while dragging at the top");

    // A few more ticks scroll further up and extend the focus with it.
    let scrolled = app.scroll_from_bottom();
    assert!(app.tick_selection_autoscroll());
    assert!(app.scroll_from_bottom() > scrolled);

    // Release copies the off-screen lines too, then stops the auto-scroll.
    let outcome = handle_mouse(&mut app, area, mouse(MouseEventKind::Up(MouseButton::Left), 3, 1));
    let MouseOutcome::Copy(text) = outcome else {
        panic!("drag release copies: {outcome:?}");
    };
    assert!(
        text.lines().any(|line| line.contains("question 24")),
        "selection reached lines scrolled in from above: {text:?}"
    );
    assert!(
        text.lines().count() >= 6,
        "selection covers several lines: {text:?}"
    );
    let stopped_at = app.scroll_from_bottom();
    assert!(!app.tick_selection_autoscroll(), "auto-scroll stops on release");
    assert_eq!(app.scroll_from_bottom(), stopped_at);
}

#[test]
fn dragging_past_the_bottom_edge_autoscrolls_back_down() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind, KeyModifiers as MouseModifiers};
    use ratatui::layout::Rect;
    use rossii::tui::widget::{MouseOutcome, handle_mouse};

    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("p", "m");
    for i in 0..30 {
        app.transcript_mut().handle_session_update(&json!({
            "update": {
                "sessionUpdate": "user_message_chunk",
                "messageId": format!("u{i}"),
                "content": {"type": "text", "text": format!("question {i:02}")}
            }
        }));
        app.transcript_mut().close_user();
    }
    for _ in 0..12 {
        app.handle_key(key(KeyCode::PageUp));
    }
    let _ = render(&app, 60, 12);
    assert!(app.scroll_from_bottom() > 0, "scrolled up before the drag");
    let area = Rect::new(0, 0, 60, 12);
    let mouse = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: MouseModifiers::NONE,
    };
    assert_eq!(
        handle_mouse(&mut app, area, mouse(MouseEventKind::Down(MouseButton::Left), 3, 4)),
        MouseOutcome::Handled
    );
    // 12 rows total: header 0, transcript 1..=7, separator 8, composer 9.
    assert_eq!(
        handle_mouse(&mut app, area, mouse(MouseEventKind::Drag(MouseButton::Left), 3, 7)),
        MouseOutcome::Handled
    );
    let before = app.scroll_from_bottom();
    assert!(app.tick_selection_autoscroll());
    assert!(app.scroll_from_bottom() < before, "scrolled back down");
    let outcome = handle_mouse(&mut app, area, mouse(MouseEventKind::Up(MouseButton::Left), 3, 7));
    let MouseOutcome::Copy(text) = outcome else {
        panic!("drag release copies: {outcome:?}");
    };
    assert!(
        text.lines().any(|line| line.contains("question 03")),
        "selection reached lines scrolled in from below: {text:?}"
    );
    assert!(!app.tick_selection_autoscroll());
}

fn buffer_of(app: &ChatApp, width: u16, height: u16) -> ratatui::buffer::Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            render_app(frame, area, app);
        })
        .unwrap();
    terminal.backend().buffer().clone()
}

fn find_cell(buf: &ratatui::buffer::Buffer, needle: &str) -> (u16, u16) {
    let area = buf.area;
    for y in area.top()..area.bottom() {
        let mut line = String::new();
        let mut positions = Vec::new();
        for x in area.left()..area.right() {
            let symbol = buf[(x, y)].symbol();
            if symbol.is_empty() {
                continue;
            }
            positions.push((line.len(), x));
            line.push_str(symbol);
        }
        if let Some(byte_index) = line.find(needle) {
            let x = positions
                .iter()
                .rev()
                .find(|(start, _)| *start <= byte_index)
                .map(|(_, x)| *x)
                .unwrap();
            return (x, y);
        }
    }
    panic!("{needle:?} not found in buffer");
}

#[test]
fn placeholder_is_muted_and_hints_are_cyan() {
    use ratatui::style::{Color, Modifier};

    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("openai", "gpt-5");
    app.transcript_mut().set_busy(true);
    app.transcript_mut().set_loader_phase("thinking…");
    let buf = buffer_of(&app, 80, 10);
    let (x, y) = find_cell(&buf, "Enter — add to this turn");
    assert_eq!(buf[(x, y)].fg, Color::DarkGray, "placeholder is muted");

    // Collapsed working bar: the expand hint is the cyan accent.
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("openai", "gpt-5");
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "user_message_chunk",
            "messageId": "u1",
            "content": {"type": "text", "text": "question"}
        }}));
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_thought_chunk",
            "content": {"type": "text", "text": "hmm"}
        }}));
    let buf = buffer_of(&app, 80, 12);
    let (x, y) = find_cell(&buf, "click to expand");
    assert_eq!(buf[(x, y)].fg, Color::Cyan, "expand hint is cyan");

    // The user message gutter is cyan and its text bold.
    let (gx, gy) = find_cell(&buf, "▌");
    assert_eq!(buf[(gx, gy)].fg, Color::Cyan, "gutter is cyan");
    let (tx, ty) = find_cell(&buf, "question");
    assert!(buf[(tx, ty)].modifier.contains(Modifier::BOLD), "user text is bold");

    // Composer borders are cyan.
    let area = buf.area;
    let border_row = (area.top()..area.bottom())
        .find(|&row| {
            (area.left()..area.right()).all(|x| buf[(x, row)].symbol() == "─")
        })
        .expect("composer border row");
    assert_eq!(buf[(area.left(), border_row)].fg, Color::Cyan);
}

#[test]
fn narrow_status_bar_wraps_all_parts_instead_of_cutting_them() {
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("openrouter", "qwen/qwen3.6-flash");
    app.set_set_label(Some("work"));
    app.transcript_mut().handle_session_update(&json!({
        "update": {
            "sessionUpdate": "usage_update",
            "used": 1200,
            "size": 200000,
            "cost": {"amount": 0.0123, "currency": "USD"}
        }
    }));
    app.transcript_mut().set_now(0);
    app.transcript_mut().set_busy(true);
    app.transcript_mut().handle_session_update(&json!({"update": {
        "sessionUpdate": "agent_message_chunk",
        "messageId": "m1",
        "content": {"type": "text", "text": &"a".repeat(360)}
    }}));
    app.transcript_mut().set_now(1_000);
    app.transcript_mut().handle_session_update(&json!({"update": {
        "sessionUpdate": "agent_message_chunk",
        "messageId": "m1",
        "content": {"type": "text", "text": &"b".repeat(360)}
    }}));

    let (lines, _) = render(&app, 48, 12);
    assert!(
        lines.iter().all(|line| {
            unicode_width::UnicodeWidthStr::width(line.as_str()) <= 48
        }),
        "no line may overflow the terminal: {lines:?}"
    );
    let status_rows = &lines[lines.len() - 2..];
    assert_eq!(
        status_rows[0],
        "openrouter/qwen/qwen3.6-flash  set: work",
        "{status_rows:?}"
    );
    assert_eq!(
        status_rows[1],
        "tokens 1200/200000 · $0.0123  ⚡ ~200 tok/s",
        "{status_rows:?}"
    );
}

#[test]
fn very_narrow_status_bar_ellipsizes_an_oversized_part() {
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("custom_kodikrouter", "deepseek/deepseek-v4.1-flash-1017");

    let (lines, _) = render(&app, 20, 10);
    assert!(
        lines.iter().all(|line| {
            unicode_width::UnicodeWidthStr::width(line.as_str()) <= 20
        }),
        "no line may overflow: {lines:?}"
    );
    let status = lines.last().unwrap();
    assert!(status.starts_with("custom_kodikrouter"), "{status:?}");
    assert!(status.ends_with('…'), "oversized part must be elided: {status:?}");
}

#[test]
fn tree_connectors_keep_the_default_colour_not_the_body_colour() {
    use ratatui::style::Color;

    let mut app = ChatApp::new(BlockMode::Open);
    app.set_provider_model("openai", "gpt-5");
    for update in [
        json!({"sessionUpdate": "user_message_chunk", "messageId": "u1", "content": {"type": "text", "text": "question"}}),
        json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "reasoning body"}}),
        json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "shell · ls", "status": "completed", "rawInput": {"command": "ls"}}),
    ] {
        app.transcript_mut()
            .handle_session_update(&json!({"update": update}));
    }
    let buf = buffer_of(&app, 80, 12);
    let (bx, by) = find_cell(&buf, "reasoning body");
    assert_eq!(buf[(bx, by)].fg, Color::Indexed(248), "thought text keeps its body colour");
    let (px, py) = find_cell(&buf, "│");
    assert_eq!(
        buf[(px, py)].fg,
        Color::Reset,
        "tree pipe on the body line stays uncoloured instead of wearing the body colour"
    );
    assert_eq!(py, by, "the pipe is on the same continuation line as the body");
}
