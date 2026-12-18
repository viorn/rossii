//! Unit tests for the loader phase line and the turn separator
//! (ports of `acp-loader-phase-test.ts` and `acp-turn-separator-test.ts`).

use rossii::acp::block_mode::BlockMode;
use rossii::acp::loader::{CANCELLING, loader_message, turn_hint};
use rossii::acp::transcript::Transcript;
use rossii::acp::turn_separator::{
    TurnSeparator, format_turn_time, format_turn_timestamp,
};
use serde_json::json;

// ─── loader message ─────────────────────────────────────────────────────────

#[test]
fn loader_message_is_the_phase_only_and_hints_belong_to_the_composer() {
    assert_eq!(loader_message("thinking…"), "thinking…");
    assert_eq!(loader_message(CANCELLING), "cancelling…");
    assert_eq!(turn_hint(true, true), "Enter — add to this turn · Esc — cancel");
    assert_eq!(turn_hint(true, false), "Esc — cancel");
    assert_eq!(turn_hint(false, true), "");
}

#[test]
fn transcript_loader_message_follows_steering_flags() {
    let mut t = Transcript::new(BlockMode::Closed);
    t.set_busy(true);
    t.set_now(0);
    t.handle_session_update(&json!({
        "update": {
            "sessionUpdate": "agent_thought_chunk",
            "content": {"type": "text", "text": "hmm"}
        }
    }));
    assert_eq!(t.loader_message(), "thinking…");
    assert_eq!(t.composer_hint(), "Enter — add to this turn · Esc — cancel");
    t.set_steer_supported(false);
    assert_eq!(t.loader_message(), "thinking…");
    assert_eq!(t.composer_hint(), "Esc — cancel");
    t.set_steering_enabled(false);
    assert_eq!(t.composer_hint(), "");

    t.set_steering_enabled(true);
    t.set_loader_cancelling();
    assert_eq!(t.loader_message(), "cancelling…");
    assert_eq!(t.composer_hint(), "", "hint hides while cancelling");

    t.set_busy(false);
    assert_eq!(t.composer_hint(), "", "no hint when idle");
}

#[test]
fn whitespace_only_answer_chunk_keeps_thinking_phase() {
    let mut t = Transcript::new(BlockMode::Closed);
    t.set_busy(true);
    t.set_loader_phase("thinking…");
    t.handle_session_update(&json!({
        "update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": "\n\n"}
        }
    }));
    assert_eq!(t.loader_phase(), "thinking…");
}

// ─── turn separator formatting ──────────────────────────────────────────────

#[test]
fn turn_time_and_timestamp_are_zero_padded() {
    assert_eq!(format_turn_time(0, 43, 7), "00:43:07");
    assert_eq!(format_turn_time(9, 5, 3), "09:05:03");
    assert_eq!(
        format_turn_timestamp(2026, 12, 18, 0, 43, 7),
        "2026-12-18 00:43:07"
    );
    assert_eq!(
        format_turn_timestamp(2026, 1, 2, 9, 5, 3),
        "2026-01-02 09:05:03"
    );
}

#[test]
fn turn_separator_fills_the_viewport_width() {
    let sep = TurnSeparator::new("2026-12-18 00:43:07", "00:43:07");
    for width in [2usize, 12, 40, 80, 200] {
        let lines = sep.render(width);
        assert_eq!(lines.len(), 1, "{width}: exactly one line");
        assert_eq!(lines[0].chars().count(), width, "{width}: fills the width");
    }
    let lines = sep.render(1);
    assert_eq!(lines, vec![String::new()], "narrower than indent → empty line");
}

#[test]
fn turn_separator_centres_the_label_between_dashes() {
    let sep = TurnSeparator::new("2026-12-18 00:43:07", "00:43:07");
    let line = sep.render(40).remove(0);
    assert!(line.starts_with(' '), "transcript indent");
    let body = line.trim();
    assert!(body.contains(" 2026-12-18 00:43:07 "), "{body}");
    let (left, right) = body.split_once(" 2026-12-18 00:43:07 ").unwrap();
    assert_eq!(left, "┈".repeat(left.chars().count()), "dashes on the left");
    assert_eq!(right, "┈".repeat(right.chars().count()), "dashes on the right");
    assert!(left.chars().count() >= 1 && right.chars().count() >= 1);
    assert!(
        left.chars().count().abs_diff(right.chars().count()) <= 1,
        "the label is centred"
    );
}

#[test]
fn narrow_separator_drops_date_then_time_then_label() {
    let sep = TurnSeparator::new("2026-12-18 00:43:07", "00:43:07");
    assert_eq!(sep.render(22)[0].trim(), "┈┈┈┈┈ 00:43:07 ┈┈┈┈┈┈");
    assert_eq!(sep.render(5)[0].trim(), "┈┈┈┈");

    let sep = TurnSeparator::from_local_parts(2026, 12, 18, 0, 43, 7);
    assert_eq!(sep.timestamp(), "2026-12-18 00:43:07");
    assert_eq!(sep.time(), "00:43:07");
    assert_eq!(sep.render(40)[0].trim().contains(" 2026-12-18 00:43:07 "), true);
}
