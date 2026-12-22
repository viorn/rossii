//! Unit tests for drag-selection of transcript text and OSC 52 clipboard copy.

use rossii::tui::render::RenderedLine;
use rossii::tui::selection::{
    SelectionPoint, TextSelection, osc52_copy_sequence, selection_line_with_spans,
};

fn line(text: &str) -> RenderedLine {
    RenderedLine {
        text: text.to_string(),
        target: None,
        kind: rossii::tui::render::LineKind::Plain,
        spans: Vec::new(),
        tree_prefix: 0,
    }
}

#[test]
fn a_fresh_selection_has_no_range() {
    let selection = TextSelection::default();
    assert!(!selection.has_range());
    assert_eq!(selection.bounds(), None);
    assert_eq!(selection.extract(&[line("hello")]), "");
}

#[test]
fn dragging_forward_selects_the_cells_between_anchor_and_focus() {
    let mut selection = TextSelection::default();
    selection.begin(SelectionPoint::new(0, 2));
    assert!(!selection.has_range(), "press alone is not a selection");
    selection.drag_to(SelectionPoint::new(0, 6));
    assert!(selection.has_range());
    assert_eq!(
        selection.bounds(),
        Some((SelectionPoint::new(0, 2), SelectionPoint::new(0, 6)))
    );
    assert_eq!(selection.extract(&[line("hello world")]), "llo ");
}

#[test]
fn dragging_backwards_selects_the_same_range() {
    let mut selection = TextSelection::default();
    selection.begin(SelectionPoint::new(0, 6));
    selection.drag_to(SelectionPoint::new(0, 2));
    assert_eq!(
        selection.bounds(),
        Some((SelectionPoint::new(0, 2), SelectionPoint::new(0, 6)))
    );
    assert_eq!(selection.extract(&[line("hello world")]), "llo ");
}

#[test]
fn selection_across_lines_joins_them_with_newlines() {
    let lines = [line("first line"), line("second line"), line("third line")];
    let mut selection = TextSelection::default();
    selection.begin(SelectionPoint::new(0, 6));
    selection.drag_to(SelectionPoint::new(2, 5));
    assert_eq!(
        selection.extract(&lines),
        "line\nsecond line\nthird"
    );
    assert_eq!(selection.line_span(0, 10), Some((6, 10)));
    assert_eq!(selection.line_span(1, 11), Some((0, 11)));
    assert_eq!(selection.line_span(2, 10), Some((0, 5)));
}

#[test]
fn line_span_clamps_to_the_line_width_and_ignores_other_lines() {
    let mut selection = TextSelection::default();
    selection.begin(SelectionPoint::new(1, 2));
    selection.drag_to(SelectionPoint::new(1, 50));
    assert_eq!(selection.line_span(1, 5), Some((2, 5)));
    assert_eq!(selection.line_span(0, 5), None);
    assert_eq!(selection.line_span(2, 5), None);
}

#[test]
fn selection_slices_wide_glyphs_by_display_cells() {
    let mut selection = TextSelection::default();
    selection.begin(SelectionPoint::new(0, 0));
    selection.drag_to(SelectionPoint::new(0, 4));
    let lines = [line("あいうえお")];
    assert_eq!(selection.extract(&lines), "あい");
}

#[test]
fn selection_line_with_spans_marks_only_the_selected_cells() {
    let (before, selected, after) =
        selection_line_with_spans("hello world", Some((2, 6))).expect("spans");
    assert_eq!(before, "he");
    assert_eq!(selected, "llo ");
    assert_eq!(after, "world");
    assert!(selection_line_with_spans("hello", None).is_none());
    // Span past the end of the text highlights only what is there.
    let (before, selected, after) =
        selection_line_with_spans("hi", Some((1, 10))).expect("spans");
    assert_eq!(before, "h");
    assert_eq!(selected, "i");
    assert_eq!(after, "");
}

#[test]
fn osc52_sequence_wraps_base64_in_the_clipboard_escape() {
    assert_eq!(osc52_copy_sequence("hi"), "\x1b]52;c;aGk=\x07");
    assert_eq!(osc52_copy_sequence(""), "\x1b]52;c;\x07");
    // "привет" in UTF-8 bytes.
    assert_eq!(
        osc52_copy_sequence("привет"),
        "\x1b]52;c;0L/RgNC40LLQtdGC\x07"
    );
    assert_eq!(
        osc52_copy_sequence("Hello, world!"),
        "\x1b]52;c;SGVsbG8sIHdvcmxkIQ==\x07"
    );
}

#[test]
fn clearing_drops_the_range() {
    let mut selection = TextSelection::default();
    selection.begin(SelectionPoint::new(0, 0));
    selection.drag_to(SelectionPoint::new(0, 3));
    assert!(selection.has_range());
    selection.clear();
    assert!(!selection.has_range());
    assert_eq!(selection.extract(&[line("abc")]), "");
}
