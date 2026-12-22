//! Unit tests for the TUI application state (key handling, completion menu,
//! local slash commands, scrolling, header/status lines).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rossii::acp::block_mode::BlockMode;
use rossii::rossii_config::ScrollPage;
use rossii::tui::app::{AppAction, ChatApp};
use serde_json::json;

fn app() -> ChatApp {
    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("openai", "gpt-5");
    app.set_cwd("/tmp/project");
    app
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn type_text(app: &mut ChatApp, text: &str) {
    for ch in text.chars() {
        app.handle_key(key(KeyCode::Char(ch)));
    }
}

fn send(app: &mut ChatApp, update: serde_json::Value) {
    app.transcript_mut()
        .handle_session_update(&json!({ "update": update }));
}

#[test]
fn typing_edits_the_composer() {
    let mut app = app();
    type_text(&mut app, "hello");
    assert_eq!(app.composer().text(), "hello");
    app.handle_key(key(KeyCode::Backspace));
    assert_eq!(app.composer().text(), "hell");
    app.handle_key(key(KeyCode::Left));
    app.handle_key(key(KeyCode::Char('X')));
    assert_eq!(app.composer().text(), "helXl");
}

#[test]
fn slash_opens_menu_and_arrows_move_selection() {
    let mut app = app();
    type_text(&mut app, "/");
    let menu = app.menu().expect("menu open");
    assert_eq!(menu.selected, 0);
    let count = menu.items.len();
    assert!(count > 5);
    assert_eq!(menu.prefix, "/");

    app.handle_key(key(KeyCode::Down));
    assert_eq!(app.menu().unwrap().selected, 1);
    app.handle_key(key(KeyCode::Up));
    assert_eq!(app.menu().unwrap().selected, 0);
    // Wrap around to the last entry and back.
    app.handle_key(key(KeyCode::Up));
    assert_eq!(app.menu().unwrap().selected, count - 1);
    app.handle_key(key(KeyCode::Down));
    assert_eq!(app.menu().unwrap().selected, 0);
}

#[test]
fn enter_on_open_menu_applies_and_submits_the_command() {
    let mut app = app();
    type_text(&mut app, "/co");
    let menu = app.menu().unwrap();
    assert_eq!(menu.items[0].value, "config");
    let action = app.handle_key(key(KeyCode::Enter));
    assert_eq!(action, AppAction::Submit("/config".into()));
    assert_eq!(app.composer().text(), "");
    assert!(app.menu().is_none());
}

#[test]
fn tab_applies_completion_without_submitting() {
    let mut app = app();
    type_text(&mut app, "/co");
    let action = app.handle_key(key(KeyCode::Tab));
    assert_eq!(action, AppAction::None);
    assert_eq!(app.composer().text(), "/config ");
    assert!(app.menu().is_none());
}

#[test]
fn esc_closes_the_menu_and_keeps_the_draft() {
    let mut app = app();
    type_text(&mut app, "/co");
    assert!(app.menu().is_some());
    let action = app.handle_key(key(KeyCode::Esc));
    assert_eq!(action, AppAction::None);
    assert!(app.menu().is_none());
    assert_eq!(app.composer().text(), "/co");
}

#[test]
fn enter_without_menu_submits_and_clears_draft() {
    let mut app = app();
    type_text(&mut app, "  hello  ");
    let action = app.handle_key(key(KeyCode::Enter));
    assert_eq!(action, AppAction::Submit("hello".into()));
    assert_eq!(app.composer().text(), "");
}

#[test]
fn shift_enter_inserts_a_newline() {
    let mut app = app();
    type_text(&mut app, "first");
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
    type_text(&mut app, "second");
    assert_eq!(app.composer().text(), "first\nsecond");
}

#[test]
fn local_think_tool_work_commands_update_the_transcript() {
    let mut app = app();
    send(
        &mut app,
        json!({
            "sessionUpdate": "agent_thought_chunk",
            "content": {"type": "text", "text": "hmm"}
        }),
    );
    app.transcript_mut().close_thought();
    send(
        &mut app,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t1",
            "title": "shell",
            "status": "in_progress"
        }),
    );
    app.transcript_mut().close_tool_group();

    type_text(&mut app, "/think expand all");
    assert_eq!(app.handle_key(key(KeyCode::Enter)), AppAction::None);
    assert!(app.transcript().thought(0).is_expanded());
    assert!(app.transcript().work_group(0).is_expanded());

    type_text(&mut app, "/tool expand");
    assert_eq!(app.handle_key(key(KeyCode::Enter)), AppAction::None);
    assert!(app.transcript().tool_block(0).is_expanded());

    type_text(&mut app, "/work collapse");
    assert_eq!(app.handle_key(key(KeyCode::Enter)), AppAction::None);
    assert!(!app.transcript().work_group(0).is_expanded());
    assert_eq!(app.composer().text(), "");
}

#[test]
fn ctrl_t_collapses_and_expands_all_blocks() {
    let mut app = app();
    // First working segment: a thought and a tool call.
    send(
        &mut app,
        json!({
            "sessionUpdate": "agent_thought_chunk",
            "content": {"type": "text", "text": "hmm"}
        }),
    );
    app.transcript_mut().close_thought();
    send(
        &mut app,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t1",
            "title": "shell",
            "status": "in_progress"
        }),
    );
    app.transcript_mut().close_tool_group();
    app.transcript_mut().close_work_group();
    // Second working segment with its own thought.
    send(
        &mut app,
        json!({
            "sessionUpdate": "agent_thought_chunk",
            "content": {"type": "text", "text": "more"}
        }),
    );
    app.transcript_mut().close_thought();

    // BlockMode::Closed: every collapsible layer starts collapsed.
    assert!(!app.transcript().work_group(0).is_expanded());
    assert!(!app.transcript().work_group(1).is_expanded());
    assert!(!app.transcript().thought(0).is_expanded());
    assert!(!app.transcript().thought(1).is_expanded());
    assert!(!app.transcript().tool_group(0).is_expanded());
    assert!(!app.transcript().tool_block(0).is_expanded());

    type_text(&mut app, "draft");
    assert_eq!(app.handle_key(ctrl('t')), AppAction::None);
    assert_eq!(app.composer().text(), "draft", "Ctrl+T does not type a 't'");
    assert!(app.transcript().work_group(0).is_expanded());
    assert!(app.transcript().work_group(1).is_expanded());
    assert!(app.transcript().thought(0).is_expanded());
    assert!(app.transcript().thought(1).is_expanded());
    assert!(app.transcript().tool_group(0).is_expanded());
    assert!(app.transcript().tool_block(0).is_expanded());

    // Second press collapses every layer back.
    assert_eq!(app.handle_key(ctrl('t')), AppAction::None);
    assert!(!app.transcript().work_group(0).is_expanded());
    assert!(!app.transcript().work_group(1).is_expanded());
    assert!(!app.transcript().thought(0).is_expanded());
    assert!(!app.transcript().thought(1).is_expanded());
    assert!(!app.transcript().tool_group(0).is_expanded());
    assert!(!app.transcript().tool_block(0).is_expanded());

    // Manually collapsing the visible Working bars hides the children; since
    // nothing is visibly expanded, Ctrl+T expands everything again.
    app.handle_key(ctrl('t'));
    app.transcript_mut().work_group_mut(0).set_expanded(false);
    app.transcript_mut().work_group_mut(1).set_expanded(false);
    assert_eq!(app.handle_key(ctrl('t')), AppAction::None);
    assert!(app.transcript().work_group(0).is_expanded());
    assert!(app.transcript().work_group(1).is_expanded());
    assert!(app.transcript().thought(0).is_expanded());
    assert!(app.transcript().thought(1).is_expanded());
    assert!(app.transcript().tool_group(0).is_expanded());
    assert!(app.transcript().tool_block(0).is_expanded());

    // One expanded segment still counts as "something is open": collapse all.
    app.transcript_mut().work_group_mut(0).set_expanded(false);
    assert_eq!(app.handle_key(ctrl('t')), AppAction::None);
    assert!(!app.transcript().work_group(0).is_expanded());
    assert!(!app.transcript().work_group(1).is_expanded());
    assert!(!app.transcript().thought(0).is_expanded());
    assert!(!app.transcript().tool_group(0).is_expanded());
    assert!(!app.transcript().tool_block(0).is_expanded());
}

#[test]
fn unknown_slash_command_is_sent_as_a_prompt() {
    let mut app = app();
    type_text(&mut app, "/nope arg");
    assert_eq!(
        app.handle_key(key(KeyCode::Enter)),
        AppAction::Submit("/nope arg".into())
    );
}

#[test]
fn esc_cancels_a_running_turn_and_clears_idle_draft() {
    let mut app = app();
    app.transcript_mut().set_busy(true);
    assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::CancelTurn);
    app.transcript_mut().set_busy(false);

    type_text(&mut app, "draft");
    assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::None);
    assert_eq!(app.composer().text(), "");
}

#[test]
fn esc_arms_then_exits_when_idle_and_empty() {
    let mut app = app();
    assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::None);
    assert!(app.exit_armed());
    assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::Exit);
}

#[test]
fn ctrl_c_exits_anytime() {
    let mut app = app();
    type_text(&mut app, "abc");
    assert_eq!(app.handle_key(ctrl('c')), AppAction::Exit);
}

#[test]
fn page_up_and_page_down_scroll_the_view() {
    let mut app = app();
    assert_eq!(app.scroll_from_bottom(), 0);
    app.handle_key(key(KeyCode::PageUp));
    assert_eq!(app.scroll_from_bottom(), 10);
    app.handle_key(key(KeyCode::PageDown));
    assert_eq!(app.scroll_from_bottom(), 0);
    app.handle_key(key(KeyCode::PageDown));
    assert_eq!(app.scroll_from_bottom(), 0, "does not go below bottom");
}

#[test]
fn scroll_settings_control_wheel_and_page_steps() {
    let mut app = app();
    assert_eq!(app.scroll_wheel_lines(), 1);
    assert_eq!(app.scroll_page(), ScrollPage::Page);

    // A full page is the viewport minus the 4-line overlap, like the original.
    app.set_transcript_geometry(100, 30);
    app.handle_key(key(KeyCode::PageUp));
    assert_eq!(app.scroll_from_bottom(), 26);
    app.handle_key(key(KeyCode::PageDown));
    assert_eq!(app.scroll_from_bottom(), 0);

    // A fixed line count wins over the viewport.
    app.set_scroll_page(ScrollPage::Lines(10));
    app.handle_key(key(KeyCode::PageUp));
    assert_eq!(app.scroll_from_bottom(), 10);
    app.handle_key(key(KeyCode::PageDown));
    assert_eq!(app.scroll_from_bottom(), 0);

    // Wheel step is configurable too.
    app.set_scroll_wheel_lines(3);
    app.scroll_by_wheel(true);
    assert_eq!(app.scroll_from_bottom(), 3);
    app.scroll_by_wheel(false);
    assert_eq!(app.scroll_from_bottom(), 0);
}

#[test]
fn shift_wheel_multiplies_the_scroll_step() {
    let mut app = app();
    assert_eq!(app.scroll_shift_multiplier(), 3);

    app.set_scroll_wheel_lines(1);
    app.scroll_by_wheel_with_shift(true, true);
    assert_eq!(app.scroll_from_bottom(), 3, "default ×3");
    app.scroll_by_wheel_with_shift(false, true);
    assert_eq!(app.scroll_from_bottom(), 0);

    app.set_scroll_shift_multiplier(5);
    app.set_scroll_wheel_lines(2);
    app.scroll_by_wheel_with_shift(true, true);
    assert_eq!(app.scroll_from_bottom(), 10, "×5 of a 2-line wheel step");
    app.scroll_by_wheel_with_shift(false, true);
    assert_eq!(app.scroll_from_bottom(), 0);

    // Without the modifier the plain wheel step is unchanged.
    app.scroll_by_wheel(true);
    assert_eq!(app.scroll_from_bottom(), 2);
    app.scroll_by_wheel_with_shift(true, false);
    assert_eq!(app.scroll_from_bottom(), 4);

    app.set_scroll_shift_multiplier(0);
    assert_eq!(app.scroll_shift_multiplier(), 1, "clamped low");
    app.set_scroll_shift_multiplier(50);
    assert_eq!(app.scroll_shift_multiplier(), 10, "clamped high");
}

#[test]
fn header_and_status_lines_carry_session_context() {
    let mut app = app();
    app.set_set_label(Some("work"));
    app.transcript_mut().handle_session_update(&json!({
        "update": {
            "sessionUpdate": "session_info_update",
            "title": "My session"
        }
    }));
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
    send(
        &mut app,
        json!({
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": &"a".repeat(360)}
        }),
    );
    app.transcript_mut().set_now(1_000);
    send(
        &mut app,
        json!({
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": &"b".repeat(360)}
        }),
    );

    let header = app.header_text();
    assert!(header.contains("/tmp/project"));
    assert!(!header.contains("rossii chat"));
    assert!(!header.contains("openai/gpt-5"));
    assert!(header.contains("My session"));
    assert!(
        !header.contains("set: work"),
        "set lives in the bottom status bar only: {header}"
    );

    let status = app.status_text();
    assert!(status.contains("openai/gpt-5"));
    assert!(status.contains("set: work"));
    assert!(status.contains("tokens 1200/200000 · $0.0123"));
    assert!(status.contains("⚡ ~200 tok/s"), "{status}");

    assert_eq!(app.loader_text().as_deref(), Some("answering…"));
    assert_eq!(app.composer_hint(), "Enter — add to this turn · Esc — cancel");
}

#[test]
fn goose_commands_extend_slash_menu() {
    let mut app = app();
    app.set_goose_commands(&[rossii::acp::slash_commands::GooseCommand {
        name: "compact".into(),
        description: Some("Compact history".into()),
    }]);
    type_text(&mut app, "/com");
    let menu = app.menu().unwrap();
    let values: Vec<&str> = menu.items.iter().map(|i| i.value.as_str()).collect();
    assert_eq!(values, vec!["compact"]);
}

#[test]
fn permission_prompt_navigates_and_answers() {
    use rossii::acp::handlers::{PermissionOption, PermissionPrompt};
    let mut app = app();
    app.set_permission_prompt(Some(PermissionPrompt {
        title: "Run ls".into(),
        selected: 0,
        options: vec![
            PermissionOption {
                option_id: "allow".into(),
                name: "Allow".into(),
                description: None,
            },
            PermissionOption {
                option_id: "deny".into(),
                name: "Deny".into(),
                description: None,
            },
        ],
    }));
    assert!(app.permission_prompt().is_some());
    type_text(&mut app, "x");
    assert_eq!(app.composer().text(), "", "typing is ignored while a permission is open");

    assert_eq!(app.handle_key(key(KeyCode::Down)), AppAction::None);
    assert_eq!(app.permission_prompt().unwrap().selected, 1);
    assert_eq!(app.handle_key(key(KeyCode::Up)), AppAction::None);
    assert_eq!(app.permission_prompt().unwrap().selected, 0);
    assert_eq!(
        app.handle_key(key(KeyCode::Enter)),
        AppAction::Permission(Some("allow".into()))
    );
}

#[test]
fn permission_prompt_enter_without_options_and_esc_cancel() {
    use rossii::acp::handlers::{PermissionOption, PermissionPrompt};
    let mut app = app();
    app.set_permission_prompt(Some(PermissionPrompt {
        title: "Run ls".into(),
        selected: 0,
        options: vec![],
    }));
    assert_eq!(
        app.handle_key(key(KeyCode::Enter)),
        AppAction::Permission(None)
    );

    app.set_permission_prompt(Some(PermissionPrompt {
        title: "Run ls".into(),
        selected: 0,
        options: vec![PermissionOption {
            option_id: "allow".into(),
            name: "Allow".into(),
            description: None,
        }],
    }));
    assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::Permission(None));
    assert!(
        app.permission_prompt().is_none(),
        "Esc must dismiss the permission overlay immediately"
    );
}

#[test]
fn choice_menu_filters_items_and_returns_selection() {
    use rossii::tui::app::{ChoiceItem, ChoiceMenu};
    let mut app = app();
    app.set_choice_menu(Some(ChoiceMenu::new(
        "Select Model",
        vec![
            ChoiceItem { value: "gpt-5".into(), label: "GPT-5".into(), description: None },
            ChoiceItem { value: "deepseek-v4-flash".into(), label: "DeepSeek Flash".into(), description: None },
            ChoiceItem { value: "cancel".into(), label: "Cancel".into(), description: None },
        ],
    )));
    assert!(app.choice_menu().is_some());
    type_text(&mut app, "fla");
    assert_eq!(app.choice_menu().unwrap().filter(), "fla");
    let matching: Vec<&str> = app
        .choice_menu()
        .unwrap()
        .matching()
        .iter()
        .map(|item| item.value.as_str())
        .collect();
    assert_eq!(matching, vec!["deepseek-v4-flash"]);
    assert_eq!(app.composer().text(), "", "typing filters the menu, not the composer");

    assert_eq!(
        app.handle_key(key(KeyCode::Enter)),
        AppAction::Choice(Some("deepseek-v4-flash".into()))
    );
    assert!(app.choice_menu().is_none());
}

#[test]
fn multi_choice_menu_toggles_with_space_and_confirms_checked() {
    use rossii::tui::app::{ChoiceItem, ChoiceMenu};
    let mut app = app();
    app.set_choice_menu(Some(ChoiceMenu::multi(
        "Select sessions to delete",
        vec![
            ChoiceItem { value: "s1".into(), label: "One".into(), description: None },
            ChoiceItem { value: "s2".into(), label: "Two".into(), description: None },
            ChoiceItem { value: "s3".into(), label: "Three".into(), description: None },
        ],
    )));
    assert_eq!(app.handle_key(key(KeyCode::Char(' '))), AppAction::None);
    assert!(app.choice_menu().unwrap().is_checked("s1"));
    assert_eq!(app.handle_key(key(KeyCode::Down)), AppAction::None);
    assert_eq!(app.handle_key(key(KeyCode::Char(' '))), AppAction::None);
    assert!(app.choice_menu().unwrap().is_checked("s2"));
    assert_eq!(app.handle_key(key(KeyCode::Char(' '))), AppAction::None);
    assert!(!app.choice_menu().unwrap().is_checked("s2"), "Space toggles off");
    assert_eq!(app.handle_key(key(KeyCode::Down)), AppAction::None);
    assert_eq!(app.handle_key(key(KeyCode::Char(' '))), AppAction::None);
    assert_eq!(
        app.handle_key(key(KeyCode::Enter)),
        AppAction::Choice(Some("s1\ns3".into())),
        "checked values in list order, joined by newline"
    );
    assert!(app.choice_menu().is_none());
    assert_eq!(app.composer().text(), "", "Space never leaks into the composer");
}

#[test]
fn choice_menu_esc_cancels_and_arrows_navigate() {
    use rossii::tui::app::{ChoiceItem, ChoiceMenu};
    let mut app = app();
    type_text(&mut app, "draft");
    app.set_choice_menu(Some(ChoiceMenu::new(
        "Select Provider",
        vec![
            ChoiceItem { value: "a".into(), label: "Alpha".into(), description: None },
            ChoiceItem { value: "b".into(), label: "Beta".into(), description: None },
            ChoiceItem { value: "c".into(), label: "Gamma".into(), description: None },
        ],
    )));
    assert_eq!(app.handle_key(key(KeyCode::Down)), AppAction::None);
    assert_eq!(app.choice_menu().unwrap().selected(), 1);
    assert_eq!(app.handle_key(key(KeyCode::Up)), AppAction::None);
    assert_eq!(app.handle_key(key(KeyCode::Up)), AppAction::None);
    assert_eq!(app.choice_menu().unwrap().selected(), 2, "wraps to the last item");
    assert_eq!(app.composer().text(), "draft", "the draft survives the menu");

    assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::Choice(None));
    assert!(app.choice_menu().is_none());
}

#[test]
fn choice_menu_filter_resets_selection_and_backspace_restores() {
    use rossii::tui::app::{ChoiceItem, ChoiceMenu};
    let mut app = app();
    app.set_choice_menu(Some(ChoiceMenu::new(
        "Select Model",
        vec![
            ChoiceItem { value: "alpha".into(), label: "Alpha".into(), description: None },
            ChoiceItem { value: "beta".into(), label: "Beta".into(), description: None },
            ChoiceItem { value: "alphabet".into(), label: "Alphabet".into(), description: None },
        ],
    )));
    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Down));
    assert_eq!(app.choice_menu().unwrap().selected(), 2);
    type_text(&mut app, "al");
    assert_eq!(app.choice_menu().unwrap().selected(), 0, "filter change resets the cursor");
    assert_eq!(app.choice_menu().unwrap().matching().len(), 2);
    app.handle_key(key(KeyCode::Backspace));
    assert_eq!(app.choice_menu().unwrap().filter(), "a");
    assert_eq!(app.choice_menu().unwrap().matching().len(), 3);

    // Enter with no match does nothing.
    type_text(&mut app, "zzz");
    assert_eq!(app.handle_key(key(KeyCode::Enter)), AppAction::None);
    assert!(app.choice_menu().is_some());
}

#[test]
fn ctrl_e_opens_external_editor_with_the_draft() {
    let mut app = app();
    type_text(&mut app, "draft text");
    assert_eq!(app.handle_key(ctrl('e')), AppAction::Edit("draft text".into()));
}

#[test]
fn slash_edit_command_opens_external_editor() {
    let mut app = app();
    type_text(&mut app, "/edit");
    let action = app.handle_key(key(KeyCode::Enter));
    assert_eq!(action, AppAction::Edit(String::new()));
    assert_eq!(app.composer().text(), "");
}

#[test]
fn dead_agent_exits_on_esc() {
    let mut app = app();
    app.set_agent_dead(true);
    assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::Exit);
}

#[test]
fn ctrl_p_and_ctrl_o_request_config_and_model_menus() {
    let mut app = app();
    assert_eq!(app.handle_key(ctrl('p')), AppAction::Submit("/config".into()));
    assert_eq!(app.handle_key(ctrl('o')), AppAction::Submit("/model".into()));
}

#[test]
fn loader_frame_animates_only_while_busy() {
    let mut app = app();
    let idle = app.loader_frame();
    app.tick_spinner();
    assert_eq!(app.loader_frame(), idle, "idle screen does not animate");
    app.transcript_mut().set_busy(true);
    app.tick_spinner();
    assert_ne!(app.loader_frame(), idle);
}

#[test]
fn esc_cancels_a_pending_rename_prompt() {
    let mut app = app();
    app.set_awaiting_rename(true);
    assert!(app.awaiting_rename());
    assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::CancelRename);
    assert!(!app.awaiting_rename());
}

#[test]
fn esc_cancels_a_pending_text_prompt() {
    let mut app = app();
    app.set_text_prompt_active(true);
    assert!(app.text_prompt_active());
    assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::CancelPrompt);
    assert!(!app.text_prompt_active());
    assert!(app.composer().is_empty());
}

#[test]
fn opening_a_choice_menu_clears_the_completion_menu_and_esc_closes_everything() {
    use rossii::tui::app::{ChoiceItem, ChoiceMenu};
    let mut app = app();
    type_text(&mut app, "/mo");
    assert!(app.menu().is_some(), "completion menu open");
    assert_eq!(app.handle_key(ctrl('o')), AppAction::Submit("/model".into()));
    assert!(app.menu().is_none(), "Ctrl+O/P must close the completion menu");

    app.composer_mut().set_text("");
    type_text(&mut app, "/mo");
    assert!(app.menu().is_some());
    app.set_choice_menu(Some(ChoiceMenu::new(
        "Select Model",
        vec![ChoiceItem {
            value: "cancel".into(),
            label: "Cancel".into(),
            description: None,
        }],
    )));
    assert!(app.menu().is_none(), "a choice modal replaces the completion menu");
    assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::Choice(None));
    assert!(app.choice_menu().is_none());
    assert!(app.menu().is_none());
}

#[test]
fn pasted_text_lands_in_the_composer_in_one_go() {
    let mut chat = app();
    chat.handle_paste("hello world");
    assert_eq!(chat.composer().text(), "hello world");

    // A multi-line paste keeps its line breaks and never submits on its own.
    chat.handle_paste("\nsecond\nthird\r\nfourth");
    assert_eq!(
        chat.composer().text(),
        "hello world\nsecond\nthird\nfourth"
    );
    assert_eq!(chat.composer().lines().len(), 4);

    // The completion menu refreshes for a pasted slash command.
    let mut chat = app();
    chat.handle_paste("/co");
    assert!(chat.menu().is_some());

    // A modal owns the keyboard: paste is ignored.
    use rossii::tui::app::{ChoiceItem, ChoiceMenu};
    let mut chat = app();
    chat.set_choice_menu(Some(ChoiceMenu::new(
        "Pick",
        vec![ChoiceItem {
            value: "cancel".into(),
            label: "Cancel".into(),
            description: None,
        }],
    )));
    chat.handle_paste("abc");
    assert_eq!(chat.composer().text(), "");
}

#[test]
fn copy_flash_shows_briefly_and_expires() {
    let mut app = app();
    assert_eq!(app.flash_message(), None);
    app.flash("Copied!");
    assert_eq!(app.flash_message(), Some("Copied!"));
    let mut ticks = 0;
    while app.flash_message().is_some() {
        assert!(app.tick_flash(), "flash keeps requesting redraws while visible");
        ticks += 1;
        assert!(ticks <= 40, "flash must expire");
    }
    assert!(ticks >= 4, "flash stays up for about a second ({ticks} ticks)");
    assert!(!app.tick_flash(), "an expired flash is idle");
    assert_eq!(app.flash_message(), None);
}

#[test]
fn ctrl_j_adds_a_newline_without_submitting() {
    let mut app = app();
    type_text(&mut app, "first");
    assert_eq!(
        app.handle_key(ctrl('j')),
        AppAction::None,
        "Ctrl+J is the portable newline key"
    );
    type_text(&mut app, "second");
    assert_eq!(app.composer().text(), "first\nsecond");
    assert_eq!(app.composer().lines().len(), 2);
}

#[test]
fn a_trailing_backslash_then_enter_adds_a_newline_instead_of_submitting() {
    let mut app = app();
    type_text(&mut app, "first\\");
    assert_eq!(app.handle_key(key(KeyCode::Enter)), AppAction::None);
    type_text(&mut app, "second");
    assert_eq!(app.composer().text(), "first\nsecond");
    assert_eq!(
        app.handle_key(key(KeyCode::Enter)),
        AppAction::Submit("first\nsecond".into()),
        "Enter without a trailing backslash still sends"
    );
}

#[test]
fn pasting_into_a_choice_menu_filters_it_like_typed_text() {
    use rossii::tui::app::{ChoiceItem, ChoiceMenu};
    let mut chat = app();
    chat.set_choice_menu(Some(ChoiceMenu::new(
        "Models from provider",
        vec![
            ChoiceItem { value: "ornith-1.5-35b".into(), label: "ornith-1.5-35b".into(), description: None },
            ChoiceItem { value: "qwen4-35b-a3b-iq2s".into(), label: "qwen4-35b-a3b-iq2s".into(), description: None },
            ChoiceItem { value: "deepseek-v4-flash".into(), label: "deepseek-v4-flash".into(), description: None },
        ],
    )));
    // A pasted printable run narrows the list (bun SearchableList does the same).
    chat.handle_paste("qwen4-35b-a3b-iq2s");
    assert_eq!(chat.choice_menu().unwrap().filter(), "qwen4-35b-a3b-iq2s");
    assert_eq!(chat.choice_menu().unwrap().matching().len(), 1);
    assert_eq!(chat.composer().text(), "", "paste never leaks into the composer");

    // Backspace edits the filter as if it had been typed.
    chat.handle_key(key(KeyCode::Backspace));
    assert_eq!(chat.choice_menu().unwrap().filter(), "qwen4-35b-a3b-iq2");

    // A multi-line paste contains control characters: ignored, filter stays.
    chat.handle_paste("line1\nline2");
    assert_eq!(chat.choice_menu().unwrap().filter(), "qwen4-35b-a3b-iq2");
    assert_eq!(chat.composer().text(), "");
}

#[test]
fn choice_menu_page_keys_move_by_a_page_and_clamp() {
    use rossii::tui::app::{ChoiceItem, ChoiceMenu};
    let mut chat = app();
    let items: Vec<ChoiceItem> = (0..25)
        .map(|index| ChoiceItem {
            value: format!("m{index}"),
            label: format!("model {index}"),
            description: None,
        })
        .collect();
    chat.set_choice_menu(Some(ChoiceMenu::new("Select Model", items)));
    assert_eq!(chat.choice_menu().unwrap().selected(), 0);
    chat.handle_key(key(KeyCode::PageDown));
    assert_eq!(chat.choice_menu().unwrap().selected(), 10);
    chat.handle_key(key(KeyCode::PageDown));
    assert_eq!(chat.choice_menu().unwrap().selected(), 20);
    chat.handle_key(key(KeyCode::PageDown));
    assert_eq!(chat.choice_menu().unwrap().selected(), 24, "clamped to the last item");
    chat.handle_key(key(KeyCode::PageUp));
    assert_eq!(chat.choice_menu().unwrap().selected(), 14);
    chat.handle_key(key(KeyCode::PageUp));
    assert_eq!(chat.choice_menu().unwrap().selected(), 4);
    chat.handle_key(key(KeyCode::PageUp));
    assert_eq!(chat.choice_menu().unwrap().selected(), 0, "clamped to the first item");
}

#[test]
fn ctrl_x_cancels_an_open_choice_menu() {
    use rossii::tui::app::{ChoiceItem, ChoiceMenu};
    let mut chat = app();
    chat.set_choice_menu(Some(ChoiceMenu::new(
        "Select Model",
        vec![ChoiceItem { value: "a".into(), label: "A".into(), description: None }],
    )));
    assert_eq!(chat.handle_key(ctrl('x')), AppAction::Choice(None));
    assert!(chat.choice_menu().is_none());
}
