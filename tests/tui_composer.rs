//! Unit tests for the composer (draft buffer, cursor, `/` completion).

use rossii::acp::command_complete::{AutocompleteItem, CHAT_COMMANDS, build_command_items};
use rossii::tui::composer::Composer;

fn items() -> Vec<AutocompleteItem> {
    build_command_items(&[])
}

#[test]
fn typing_inserts_at_cursor_and_moves_it() {
    let mut c = Composer::new();
    assert_eq!(c.text(), "");
    assert_eq!(c.cursor(), (0, 0));
    c.insert_str("hello");
    assert_eq!(c.text(), "hello");
    assert_eq!(c.cursor(), (0, 5));
    c.move_left();
    c.move_left();
    c.insert_str("X");
    assert_eq!(c.text(), "helXlo");
    assert_eq!(c.cursor(), (0, 4));
    c.move_end();
    c.insert_char('!');
    assert_eq!(c.text(), "helXlo!");
}

#[test]
fn emoji_cursor_counts_characters_not_bytes() {
    let mut c = Composer::new();
    c.insert_str("💭ab");
    assert_eq!(c.cursor(), (0, 3));
    c.move_left();
    c.move_left();
    c.insert_char('x');
    assert_eq!(c.text(), "💭xab");
}

#[test]
fn newlines_split_lines_and_backspace_merges_them() {
    let mut c = Composer::new();
    c.insert_str("first");
    c.insert_newline();
    assert_eq!(c.lines(), vec!["first", ""]);
    assert_eq!(c.cursor(), (1, 0));
    c.insert_str("second");
    assert_eq!(c.text(), "first\nsecond");

    c.move_home();
    c.backspace();
    assert_eq!(c.lines(), vec!["firstsecond"]);
    assert_eq!(c.cursor(), (0, 5));

    // Backspace at the very start is a no-op.
    c.move_home();
    c.backspace();
    assert_eq!(c.text(), "firstsecond");

    // Backspace mid-line removes the character before the cursor.
    c.move_end();
    c.backspace();
    assert_eq!(c.text(), "firstsecon");
}

#[test]
fn delete_forward_removes_at_cursor_and_joins_lines() {
    let mut c = Composer::new();
    c.insert_str("abc");
    c.move_home();
    c.delete_forward();
    assert_eq!(c.text(), "bc");
    c.move_end();
    c.insert_newline();
    c.insert_str("next");
    c.move_up();
    c.move_end();
    c.delete_forward();
    assert_eq!(c.lines(), vec!["bcnext"], "delete at line end joins the next line");
    assert_eq!(c.cursor(), (0, 2));
}

#[test]
fn arrow_keys_cross_lines_and_clamp_columns() {
    let mut c = Composer::new();
    c.insert_str("long line");
    c.insert_newline();
    c.insert_str("x");
    assert_eq!(c.cursor(), (1, 1));
    c.move_up();
    // Column is kept where possible (1), then moving down clamps to the short line.
    assert_eq!(c.cursor(), (0, 1));
    c.move_end();
    c.move_down();
    assert_eq!(c.cursor(), (1, 1), "clamped to the shorter line");
    c.move_left();
    assert_eq!(c.cursor(), (1, 0));
    c.move_left();
    assert_eq!(c.cursor(), (0, 9), "wraps to the end of the previous line");
    c.move_right();
    assert_eq!(c.cursor(), (1, 0), "wraps to the start of the next line");
}

#[test]
fn set_text_places_cursor_at_the_end() {
    let mut c = Composer::new();
    c.set_text("a\nbc");
    assert_eq!(c.lines(), vec!["a", "bc"]);
    assert_eq!(c.cursor(), (1, 2));
    c.set_text("");
    assert_eq!(c.lines(), vec![""]);
    assert_eq!(c.cursor(), (0, 0));
}

#[test]
fn submit_trims_clears_and_records_history() {
    let mut c = Composer::new();
    assert_eq!(c.submit(), None, "empty submission ignored");
    c.insert_str("  hello world  ");
    assert_eq!(c.submit().as_deref(), Some("hello world"));
    assert_eq!(c.text(), "");
    assert_eq!(c.history(), vec!["hello world"]);
    c.insert_str("   ");
    assert_eq!(c.submit(), None);
    assert_eq!(c.history().len(), 1, "blank draft is not recorded");
}

#[test]
fn history_navigation_replaces_draft() {
    let mut c = Composer::new();
    for text in ["first", "second"] {
        c.insert_str(text);
        c.submit();
    }
    c.history_prev();
    assert_eq!(c.text(), "second");
    c.history_prev();
    assert_eq!(c.text(), "first");
    c.history_prev();
    assert_eq!(c.text(), "first", "oldest entry stays");
    c.history_next();
    assert_eq!(c.text(), "second");
    c.history_next();
    assert_eq!(c.text(), "");
}

#[test]
fn slash_suggestions_only_on_the_first_line() {
    let all = items();
    let mut c = Composer::new();
    c.insert_str("/co");
    let suggestions = c.suggestions(&all).expect("menu open");
    assert_eq!(suggestions.prefix, "/co");
    let values: Vec<&str> = suggestions.items.iter().map(|i| i.value.as_str()).collect();
    assert_eq!(values, vec!["config"]);

    // Arguments close the menu; prose never opens it.
    c.insert_char(' ');
    assert!(c.suggestions(&all).is_none());
    c.set_text("hello /co");
    assert!(c.suggestions(&all).is_none());

    // Second line is not a command.
    c.set_text("/co\nsecond");
    assert!(c.suggestions(&all).is_none());
    c.set_text("/co");
    c.insert_newline();
    c.insert_str("/he");
    assert!(c.suggestions(&all).is_none());
}

#[test]
fn applying_a_completion_replaces_the_token_and_places_the_cursor() {
    let all = items();
    let mut c = Composer::new();
    c.insert_str("  /mo");
    let suggestions = c.suggestions(&all).unwrap();
    let item = suggestions
        .items
        .iter()
        .find(|i| i.value == "model")
        .unwrap()
        .clone();
    assert!(c.apply_completion(&item, &suggestions.prefix));
    assert_eq!(c.text(), "  /model ");
    assert_eq!(c.cursor(), (0, 9));
    assert_eq!(CHAT_COMMANDS[0].value, "config");
}

#[test]
fn long_composer_lines_wrap_at_word_boundaries() {
    use rossii::tui::composer::{visual_cursor, wrap_composer_lines};

    let rows = wrap_composer_lines(&["alpha beta gamma delta".to_string()], 20);
    let texts: Vec<&str> = rows.iter().map(|row| row.text.as_str()).collect();
    assert_eq!(texts, vec!["alpha beta gamma ", "delta"]);
    assert_eq!(rows[0].line, 0);
    assert_eq!(rows[0].start, 0);
    assert_eq!(rows[1].line, 0);
    assert_eq!(rows[1].start, 17);
    assert_eq!(visual_cursor(&rows, 0, 22), (1, 5), "end of the draft");
    assert_eq!(visual_cursor(&rows, 0, 17), (1, 0), "wrap boundary");
    assert_eq!(visual_cursor(&rows, 0, 3), (0, 3));
}

#[test]
fn long_words_break_by_character() {
    use rossii::tui::composer::wrap_composer_lines;

    let rows = wrap_composer_lines(&["abcdefghijklmnopqrstuvwxyz".to_string()], 10);
    let texts: Vec<&str> = rows.iter().map(|row| row.text.as_str()).collect();
    assert_eq!(texts, vec!["abcdefghij", "klmnopqrst", "uvwxyz"]);
}

#[test]
fn short_and_multiline_lines_keep_their_own_rows() {
    use rossii::tui::composer::{visual_cursor, wrap_composer_lines};

    let rows = wrap_composer_lines(
        &["short".to_string(), String::new(), "second".to_string()],
        20,
    );
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1].text, "");
    assert_eq!(visual_cursor(&rows, 2, 3), (2, 3));
    assert_eq!(visual_cursor(&rows, 1, 0), (1, 0));
}
