//! Unit tests for the streaming transcript state machine (port of
//! `chat-stream.ts` and its `acp-stream-test.ts` / grouping tests).

use rossii::acp::block_mode::BlockMode;
use rossii::acp::blocks::WorkingChild;
use rossii::acp::chat_context::{answer_label, format_cost};
use rossii::acp::transcript::{Entry, Transcript, has_visible_answer_text};
use rossii::util::format_elapsed;
use serde_json::{Value, json};

fn transcript() -> Transcript {
    Transcript::new(BlockMode::Closed)
}

fn send(t: &mut Transcript, update: Value) {
    t.handle_session_update(&json!({ "update": update }));
}

fn text_chunk(t: &mut Transcript, text: &str, message_id: &str) {
    send(
        t,
        json!({
            "sessionUpdate": "agent_message_chunk",
            "messageId": message_id,
            "content": {"type": "text", "text": text}
        }),
    );
}

fn thought(t: &mut Transcript, text: &str) {
    send(
        t,
        json!({
            "sessionUpdate": "agent_thought_chunk",
            "content": {"type": "text", "text": text}
        }),
    );
}

fn tool_call(t: &mut Transcript, id: &str, title: &str) {
    send(
        t,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": id,
            "title": title,
            "status": "in_progress"
        }),
    );
}

fn answer_text(t: &Transcript) -> String {
    t.entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::Answer(answer) => Some(answer.text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("")
}

fn answer_label_of(t: &Transcript) -> Option<String> {
    t.entries().iter().find_map(|entry| match entry {
        Entry::Answer(answer) => Some(answer.label.clone()),
        _ => None,
    })
}

// ─── hasVisibleAnswerText ───────────────────────────────────────────────────

#[test]
fn visible_answer_text_ignores_whitespace_and_zero_width() {
    assert!(!has_visible_answer_text(""));
    assert!(!has_visible_answer_text("\n\n"));
    assert!(!has_visible_answer_text("   \t\r\n"));
    assert!(!has_visible_answer_text("\u{200b}\u{feff}"));
    assert!(has_visible_answer_text("ok"));
    assert!(has_visible_answer_text("\n\nok"));
}

// ─── Streaming answers ──────────────────────────────────────────────────────

#[test]
fn whitespace_only_message_creates_no_answer_block() {
    let mut t = transcript();
    text_chunk(&mut t, "\n\n", "m1");
    t.close_message();
    assert!(t.entries().is_empty(), "no empty answer may be added");
    assert!(t.answer_entry_index().is_none());
}

#[test]
fn whitespace_before_first_visible_chunk_is_buffered() {
    let mut t = transcript();
    text_chunk(&mut t, "\n\n", "m1");
    assert!(t.entries().is_empty());
    text_chunk(&mut t, "Hello", "m1");
    assert_eq!(t.entries().len(), 1);
    assert_eq!(answer_text(&t), "\n\nHello");
    let label = answer_label_of(&t).unwrap();
    assert!(label.contains("7 chars"), "{label}");
    assert!(label.starts_with("💬 Answer"), "{label}");
}

#[test]
fn empty_message_before_tool_call_leaves_no_answer_behind() {
    let mut t = transcript();
    text_chunk(&mut t, "\n\n", "m1");
    tool_call(&mut t, "t1", "shell");
    assert_eq!(t.entries().len(), 1, "only the working node");
    assert!(t.answer_entry_index().is_none(), "the answer was closed empty");
    assert_eq!(t.pending_answer(), "", "nothing left over");
    assert!(matches!(t.entries()[0], Entry::Working(_)));
}

#[test]
fn new_message_id_drops_buffered_whitespace_of_previous_one() {
    let mut t = transcript();
    text_chunk(&mut t, "\n\n", "m1");
    text_chunk(&mut t, "Hi", "m2");
    assert_eq!(t.entries().len(), 1);
    assert_eq!(answer_text(&t), "Hi");
}

#[test]
fn whitespace_between_visible_chunks_stays_in_one_answer() {
    let mut t = transcript();
    text_chunk(&mut t, "Hello", "m1");
    text_chunk(&mut t, "\n\n", "m1");
    text_chunk(&mut t, "world", "m1");
    assert_eq!(t.entries().len(), 1);
    assert_eq!(answer_text(&t), "Hello\n\nworld");
    let label = answer_label_of(&t).unwrap();
    assert!(label.contains("12 chars"), "{label}");
}

#[test]
fn empty_answer_guard_does_not_swallow_real_answer_after_tool_call() {
    let mut t = transcript();
    text_chunk(&mut t, "\n\n", "m1");
    tool_call(&mut t, "t1", "shell");
    text_chunk(&mut t, "\n\nDone.", "m2");
    t.close_message();
    assert_eq!(t.entries().len(), 2, "working node + one answer");
    assert!(t.answer_entry_index().is_none());
    let answer = t
        .entries()
        .iter()
        .find_map(|entry| match entry {
            Entry::Answer(answer) => Some(answer),
            _ => None,
        })
        .unwrap();
    assert_eq!(answer.text, "\n\nDone.");
}

#[test]
fn answer_label_carries_elapsed_time_when_prompt_was_sent() {
    let mut t = transcript();
    t.set_now(1_000);
    t.set_answer_wait_started_at(Some(1_000));
    t.set_now(3_500);
    text_chunk(&mut t, "Hi", "m1");
    let label = answer_label_of(&t).unwrap();
    assert!(label.contains("2 chars"), "{label}");
    assert!(label.contains("2.5s"), "{label}");
}

#[test]
fn answer_label_helper_formats_duration() {
    assert_eq!(answer_label(7, None), "💬 Answer · 7 chars");
    assert_eq!(answer_label(7, Some(2_500)), "💬 Answer · 7 chars · 2.5s");
    assert_eq!(answer_label(1200, Some(0)), "💬 Answer · 1.2k chars · 0ms");
    assert_eq!(format_elapsed(None), "");
    assert_eq!(format_elapsed(Some(500)), "500ms");
    assert_eq!(format_elapsed(Some(45_600)), "46s");
    assert_eq!(format_elapsed(Some(125_000)), "2m 05s");
    assert_eq!(format_elapsed(Some(3_725_000)), "1h 02m");
}

// ─── Tool grouping ──────────────────────────────────────────────────────────

#[test]
fn consecutive_tool_calls_share_one_top_level_group() {
    let mut t = transcript();
    tool_call(&mut t, "t1", "shell");
    tool_call(&mut t, "t2", "shell");
    tool_call(&mut t, "t3", "shell");
    assert_eq!(t.entries().len(), 1, "one working node in the transcript");
    assert_eq!(t.tool_group_count(), 1);
    assert_eq!(t.tool_group(0).child_count(), 3);
    assert_eq!(t.current_tool_group_index(), Some(0));
    assert_eq!(t.tool_block_count(), 3);
}

#[test]
fn tool_call_without_thought_is_still_a_root_level_group() {
    let mut t = transcript();
    tool_call(&mut t, "t1", "shell");
    assert!(matches!(t.entries()[0], Entry::Working(_)));
    assert_eq!(t.work_group_count(), 1);
    assert_eq!(t.tool_group_count(), 1);
    assert_eq!(t.tool_group(0).child_count(), 1);
    let work = t.work_group(0);
    assert_eq!(work.child_count(), 1);
    assert!(matches!(work.entries()[0], WorkingChild::Tools(_)));
}

#[test]
fn new_thought_closes_group_and_next_tool_call_opens_fresh_one() {
    let mut t = transcript();
    thought(&mut t, "thinking");
    tool_call(&mut t, "t1", "shell");
    tool_call(&mut t, "t2", "shell");
    assert_eq!(t.current_tool_group_index(), Some(0));
    assert_eq!(t.tool_group(0).child_count(), 2);

    thought(&mut t, "more thinking");
    assert_eq!(t.current_tool_group_index(), None);
    assert!(t.tool_group(0).is_finished());

    tool_call(&mut t, "t3", "shell");
    assert_eq!(t.tool_group_count(), 2);
    assert_eq!(t.tool_group(1).child_count(), 1);
    assert_eq!(t.entries().len(), 1, "one Working node holds everything");
    assert_eq!(t.work_group_count(), 1);
    assert_eq!(t.work_group(0).child_count(), 4);
}

#[test]
fn visible_answer_closes_group_but_whitespace_does_not() {
    let mut t = transcript();
    tool_call(&mut t, "t1", "shell");
    text_chunk(&mut t, "\n\n", "m1");
    assert_eq!(t.current_tool_group_index(), Some(0), "whitespace keeps it open");

    text_chunk(&mut t, "Done.", "m1");
    assert_eq!(t.current_tool_group_index(), None);
    assert!(t.tool_group(0).is_finished());

    tool_call(&mut t, "t2", "shell");
    assert_eq!(t.tool_group_count(), 2);
}

#[test]
fn user_message_closes_group_and_working_node() {
    let mut t = transcript();
    tool_call(&mut t, "t1", "shell");
    send(
        &mut t,
        json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "u1",
            "content": {"type": "text", "text": "next question"}
        }),
    );
    assert_eq!(t.current_tool_group_index(), None);
    assert!(t.tool_group(0).is_finished());
    assert!(t.current_work_group().is_none());
    assert!(t.work_group(0).is_finished());

    tool_call(&mut t, "t2", "shell");
    assert_eq!(t.tool_group_count(), 2);
    assert_eq!(t.work_group_count(), 2, "next call opens a new Working node");
}

#[test]
fn close_tool_group_is_idempotent() {
    let mut t = transcript();
    tool_call(&mut t, "t1", "shell");
    t.close_tool_group();
    assert!(t.tool_group(0).is_finished());
    assert_eq!(t.current_tool_group_index(), None);
    t.close_tool_group();
    assert!(t.tool_group(0).is_finished());
}

#[test]
fn tool_call_update_merges_status_title_and_payload() {
    let mut t = transcript();
    tool_call(&mut t, "t1", "shell · ls");
    // Partial update without status/title keeps what is stored.
    send(
        &mut t,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t1",
            "_meta": {"toolNotification": {"type": "live_output", "params": {"chunks": [{"output": "live"}]}}}
        }),
    );
    assert_eq!(t.tool_block(0).status(), "in_progress");
    assert_eq!(t.tool_block(0).title(), "shell · ls");
    assert_eq!(t.tool_block(0).text(), "live");

    send(
        &mut t,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t1",
            "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": "full output"}}]
        }),
    );
    assert_eq!(t.tool_block(0).status(), "completed");
    assert_eq!(t.tool_block(0).text(), "full output");
    assert!(t.tool_block(0).is_finished());
}

#[test]
fn tool_call_detail_comes_from_raw_input() {
    let mut t = transcript();
    send(
        &mut t,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t1",
            "title": "shell · ls …",
            "status": "pending",
            "rawInput": {"command": "ls -la"}
        }),
    );
    assert_eq!(t.tool_block(0).detail_text().as_deref(), Some("ls -la"));
    assert_eq!(t.tool_block(0).tool_name(), "shell");
}

// ─── `/tool`, `/think`, `/work` ─────────────────────────────────────────────

#[test]
fn tool_expand_reveals_group_before_opening_leaf() {
    let mut t = transcript();
    tool_call(&mut t, "t1", "shell");
    assert!(!t.tool_group(0).is_expanded(), "closed mode starts folded");
    t.toggle_all_tools(&["expand"]);
    assert!(t.work_group(0).is_expanded(), "the Working ancestor opens too");
    assert!(t.tool_group(0).is_expanded(), "hidden leaf's group opens");
    assert!(t.tool_block(0).is_expanded());
}

#[test]
fn tool_collapse_does_not_have_to_open_the_group() {
    let mut t = transcript();
    tool_call(&mut t, "t1", "shell");
    t.tool_group_mut(0).set_expanded(true);
    t.tool_block_mut(0).set_expanded(true);
    t.toggle_all_tools(&["collapse"]);
    assert!(!t.tool_block(0).is_expanded());
    assert!(t.tool_group(0).is_expanded(), "already open stays open");
}

#[test]
fn tool_group_command_addresses_group_nodes() {
    let mut t = transcript();
    thought(&mut t, "a");
    tool_call(&mut t, "t1", "shell");
    thought(&mut t, "b");
    tool_call(&mut t, "t2", "shell");
    assert_eq!(t.tool_group_count(), 2);

    t.toggle_all_tools(&["group", "expand", "all"]);
    assert!(t.tool_group(0).is_expanded());
    assert!(t.tool_group(1).is_expanded());

    t.toggle_all_tools(&["group", "collapse", "all"]);
    assert!(!t.tool_group(0).is_expanded());
    assert!(!t.tool_group(1).is_expanded());

    t.toggle_all_tools(&["group"]);
    assert!(!t.tool_group(0).is_expanded());
    assert!(t.tool_group(1).is_expanded(), "most recent only");
}

#[test]
fn think_command_toggles_expands_collapses_and_reveals() {
    let mut t = transcript();
    thought(&mut t, "a");
    t.close_thought();
    thought(&mut t, "b");
    assert_eq!(t.thought_count(), 2);
    assert!(!t.work_group(0).is_expanded(), "closed working node");

    t.toggle_all_thoughts(&["expand", "all"]);
    assert!(t.work_group(0).is_expanded(), "hidden working node opens");
    assert!(t.thought(0).is_expanded());
    assert!(t.thought(1).is_expanded());

    t.toggle_all_thoughts(&["collapse", "all"]);
    assert!(!t.thought(0).is_expanded());
    assert!(!t.thought(1).is_expanded());

    t.toggle_all_thoughts(&[]);
    assert!(!t.thought(0).is_expanded());
    assert!(t.thought(1).is_expanded(), "most recent only");
}

#[test]
fn work_command_toggles_working_nodes() {
    let mut t = transcript();
    tool_call(&mut t, "t1", "shell");
    t.toggle_all_work(&["expand"]);
    assert!(t.work_group(0).is_expanded());
    t.toggle_all_work(&["collapse"]);
    assert!(!t.work_group(0).is_expanded());
    t.toggle_all_work(&[]);
    assert!(t.work_group(0).is_expanded());
}

#[test]
fn toggle_commands_add_notices_on_errors_and_empty_transcript() {
    let mut t = transcript();
    t.toggle_all_thoughts(&["foo"]);
    t.toggle_all_tools(&["foo"]);
    t.toggle_all_tools(&["group", "foo"]);
    t.toggle_all_work(&["foo"]);
    t.toggle_all_thoughts(&[]);
    t.toggle_all_tools(&[]);
    t.toggle_all_tools(&["group"]);
    t.toggle_all_work(&[]);
    let notices: Vec<&str> = t
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::Notice(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(notices.len(), 8);
    assert!(notices[0].contains("⚠ Usage: /think"));
    assert!(notices[1].contains("⚠ Usage: /tool ["));
    assert!(notices[2].contains("⚠ Usage: /tool group"));
    assert!(notices[3].contains("⚠ Usage: /work"));
    assert_eq!(notices[4], "No thoughts in this conversation yet.");
    assert_eq!(notices[5], "No tool calls in this conversation yet.");
    assert_eq!(notices[6], "No tool groups in this conversation yet.");
    assert_eq!(notices[7], "No working segments in this conversation yet.");
}

// ─── Closing and resetting ──────────────────────────────────────────────────

#[test]
fn close_thought_finishes_block_and_clears_current() {
    let mut t = transcript();
    thought(&mut t, "reasoning");
    assert!(t.current_thought().is_some());
    t.close_thought();
    assert!(t.current_thought().is_none());
    assert!(t.thought(0).is_finished());
    t.close_thought(); // idempotent
    assert!(t.thought(0).is_finished());
}

#[test]
fn close_tool_blocks_finishes_every_live_block() {
    let mut t = transcript();
    tool_call(&mut t, "t1", "shell");
    tool_call(&mut t, "t2", "read");
    t.close_tool_blocks();
    assert!(t.tool_block(0).is_finished());
    assert!(t.tool_block(1).is_finished());
}

#[test]
fn reset_clears_transcript_and_streaming_but_keeps_session_info() {
    let mut t = transcript();
    t.handle_session_update(&json!({
        "update": {
            "sessionUpdate": "available_commands_update",
            "availableCommands": [{"name": "compact", "description": "Compact"}]
        }
    }));
    send(
        &mut t,
        json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "u1",
            "content": {"type": "text", "text": "one"}
        }),
    );
    t.set_now(100);
    thought(&mut t, "reasoning");
    tool_call(&mut t, "t1", "shell");
    text_chunk(&mut t, "answer", "m1");
    t.set_now(2000);
    text_chunk(&mut t, " more", "m1");
    assert!(t.tokens_per_sec().is_some());

    t.reset();
    assert!(t.entries().is_empty());
    assert_eq!(t.work_group_count(), 0);
    assert_eq!(t.tool_group_count(), 0);
    assert_eq!(t.tool_block_count(), 0);
    assert_eq!(t.turns_started(), 0);
    assert!(t.tokens_per_sec().is_none());
    assert_eq!(t.usage_part(), "");
    assert!(t.current_thought().is_none());
    assert!(t.current_work_group().is_none());
    assert!(t.answer_entry_index().is_none());
    assert_eq!(t.pending_answer(), "");
    assert_eq!(t.goose_commands().len(), 1, "session info survives the clear");
}

// ─── Session updates ────────────────────────────────────────────────────────

#[test]
fn user_replay_opens_turn_separator_from_second_turn() {
    let mut t = transcript();
    send(
        &mut t,
        json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "u1",
            "content": {"type": "text", "text": "first question"}
        }),
    );
    assert_eq!(t.turns_started(), 1);
    assert_eq!(t.entries().len(), 2, "separator before the first turn too");
    assert!(
        matches!(&t.entries()[0], Entry::TurnSeparator { .. }),
        "first entry is the turn separator: {:?}",
        t.entries()
    );
    assert!(matches!(&t.entries()[1], Entry::UserLine { text } if text == "first question"));

    // Chunks of the same user message merge into one line.
    send(
        &mut t,
        json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "u1",
            "content": {"type": "text", "text": " continued"}
        }),
    );
    assert_eq!(t.entries().len(), 2);
    assert!(
        matches!(&t.entries()[1], Entry::UserLine { text } if text == "first question continued")
    );
    t.close_user();

    send(
        &mut t,
        json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "u2",
            "content": {"type": "text", "text": "second question"}
        }),
    );
    assert_eq!(t.turns_started(), 2);
    assert_eq!(t.entries().len(), 4, "sep + first + sep + second");
    assert!(matches!(t.entries()[2], Entry::TurnSeparator { .. }));
}

#[test]
fn user_message_is_ignored_while_busy_unless_it_is_a_steer() {
    let mut t = transcript();
    t.set_busy(true);
    send(
        &mut t,
        json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "u1",
            "content": {"type": "text", "text": "echo"}
        }),
    );
    assert!(t.entries().is_empty());

    send(
        &mut t,
        json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "s1",
            "_meta": {"goose": {"steer": true, "messageId": "s1"}},
            "content": {"type": "text", "text": "steered"}
        }),
    );
    assert_eq!(t.entries().len(), 1);
    assert!(matches!(&t.entries()[0], Entry::UserLine { text } if text == "steered"));
    assert_eq!(t.turns_started(), 0, "a steer is part of the running turn");
}

#[test]
fn available_commands_update_is_stored() {
    let mut t = transcript();
    send(
        &mut t,
        json!({
            "sessionUpdate": "available_commands_update",
            "availableCommands": [
                {"name": "compact", "description": "Compact the conversation"},
                {"name": "/status"}
            ]
        }),
    );
    let names: Vec<&str> = t.goose_commands().iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["compact", "status"]);
}

#[test]
fn config_option_update_replaces_options() {
    let mut t = transcript();
    assert!(t.config_options().is_none());
    send(
        &mut t,
        json!({
            "sessionUpdate": "config_option_update",
            "configOptions": [{"id": "model", "options": []}]
        }),
    );
    assert_eq!(t.config_options().unwrap().len(), 1);
    send(
        &mut t,
        json!({"sessionUpdate": "config_option_update", "configOptions": "bogus"}),
    );
    assert_eq!(t.config_options().unwrap().len(), 1, "non-array ignored");
}

#[test]
fn session_info_update_title_and_active_run_id() {
    let mut t = transcript();
    send(
        &mut t,
        json!({
            "sessionUpdate": "session_info_update",
            "title": "My session",
            "_meta": {"goose": {"activeRunId": "run-1"}}
        }),
    );
    assert_eq!(t.session_title(), Some("My session"));
    assert_eq!(t.active_run_id(), Some("run-1"));

    send(
        &mut t,
        json!({
            "sessionUpdate": "session_info_update",
            "title": "",
            "_meta": {"goose": {"activeRunId": null}}
        }),
    );
    assert_eq!(t.session_title(), Some("My session"), "empty title ignored");
    assert_eq!(t.active_run_id(), None);
}

#[test]
fn usage_update_formats_tokens_and_cost() {
    let mut t = transcript();
    send(
        &mut t,
        json!({
            "sessionUpdate": "usage_update",
            "used": 1200,
            "size": 200000,
            "cost": {"amount": 0.0123, "currency": "USD"}
        }),
    );
    assert_eq!(t.usage_part(), "tokens 1200/200000 · $0.0123");
    send(
        &mut t,
        json!({
            "sessionUpdate": "usage_update",
            "used": 5,
            "size": 10,
            "cost": {"amount": 0.5, "currency": "EUR"}
        }),
    );
    assert_eq!(t.usage_part(), "tokens 5/10 · 0.5000 EUR");
    send(
        &mut t,
        json!({"sessionUpdate": "usage_update", "used": 1, "size": 2}),
    );
    assert_eq!(t.usage_part(), "tokens 1/2");
    assert_eq!(format_cost(None), "");
    assert_eq!(format_cost(Some(&json!({"amount": "x"}))), "");
    assert_eq!(
        format_cost(Some(&json!({"amount": 1.5}))),
        " · 1.5000"
    );
}

#[test]
fn usage_size_can_be_replaced_without_losing_used_and_cost() {
    let mut t = transcript();
    send(
        &mut t,
        json!({
            "sessionUpdate": "usage_update",
            "used": 1200,
            "size": 65536,
            "cost": {"amount": 0.0123, "currency": "USD"}
        }),
    );
    t.set_usage_size(262144);
    assert_eq!(t.usage_part(), "tokens 1200/262144 · $0.0123");
}

#[test]
fn usage_size_without_prior_usage_shows_zero_used() {
    let mut t = transcript();
    t.set_usage_size(200000);
    assert_eq!(t.usage_part(), "tokens 0/200000");
}

#[test]
fn clear_usage_removes_usage_part() {
    let mut t = transcript();
    send(
        &mut t,
        json!({"sessionUpdate": "usage_update", "used": 5, "size": 10}),
    );
    t.clear_usage();
    assert_eq!(t.usage_part(), "");
}

#[test]
fn loader_phase_follows_turn_progress_and_cancelling_wins() {
    let mut t = transcript();
    // Not busy: phase updates are ignored.
    thought(&mut t, "x");
    assert_eq!(t.loader_phase(), "");

    let mut t = transcript();
    t.set_busy(true);
    thought(&mut t, "x");
    assert_eq!(t.loader_phase(), "thinking…");

    text_chunk(&mut t, "answer", "m1");
    assert_eq!(t.loader_phase(), "answering…");

    tool_call(&mut t, "t1", "shell");
    assert_eq!(t.loader_phase(), "running shell…");

    send(
        &mut t,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t1",
            "status": "completed"
        }),
    );
    assert_eq!(t.loader_phase(), "thinking…");

    t.set_loader_cancelling();
    assert_eq!(t.loader_phase(), "cancelling…");
    thought(&mut t, "more");
    assert_eq!(t.loader_phase(), "cancelling…", "cancel owns the line");
}

#[test]
fn tokens_per_second_counts_answers_and_thoughts_until_burst_ends() {
    let mut t = transcript();
    t.set_busy(true);
    t.set_now(0);
    // 360 chars = 100 tokens; first chunk only starts the window.
    text_chunk(&mut t, &"a".repeat(360), "m1");
    assert!(t.tokens_per_sec().is_none());
    t.set_now(1_000);
    text_chunk(&mut t, &"b".repeat(360), "m1");
    let tps = t.tokens_per_sec().unwrap();
    assert!((tps - 200.0).abs() < 0.01, "tps = {tps}");

    // A tool call ends the burst; the last figure stays on screen.
    tool_call(&mut t, "t1", "shell");
    assert!((t.tokens_per_sec().unwrap() - 200.0).abs() < 0.01);

    // Next burst is timed from its own first chunk.
    t.set_now(10_000);
    thought(&mut t, &"c".repeat(360));
    assert!((t.tokens_per_sec().unwrap() - 200.0).abs() < 0.01);
    t.set_now(10_500);
    thought(&mut t, &"d".repeat(180));
    // 540 chars = 150 tokens over 0.5s = 300 tok/s.
    let tps = t.tokens_per_sec().unwrap();
    assert!((tps - 300.0).abs() < 0.01, "tps = {tps}");
}

#[test]
fn last_agent_activity_is_refreshed_by_every_update() {
    let mut t = transcript();
    t.set_now(1234);
    send(&mut t, json!({"sessionUpdate": "something_unknown"}));
    assert_eq!(t.last_agent_activity(), 1234);
    t.set_now(5678);
    send(&mut t, json!({"sessionUpdate": "available_commands_update", "availableCommands": []}));
    assert_eq!(t.last_agent_activity(), 5678);
}

#[test]
fn thought_and_text_chunks_without_text_content_are_ignored() {
    let mut t = transcript();
    send(
        &mut t,
        json!({
            "sessionUpdate": "agent_message_chunk",
            "content": {"type": "image"}
        }),
    );
    send(
        &mut t,
        json!({
            "sessionUpdate": "agent_thought_chunk",
            "content": {"type": "image"}
        }),
    );
    assert!(t.entries().is_empty());
    assert_eq!(t.thought_count(), 0);
}

#[test]
fn removing_a_steer_line_keeps_the_answer_index_in_sync() {
    let mut t = Transcript::new(BlockMode::Closed);
    t.handle_session_update(&json!({"update": {
        "sessionUpdate": "agent_message_chunk",
        "messageId": "m1",
        "content": {"type": "text", "text": "first"}
    }}));
    let steer_id = t.add_steer_line("ctx");
    assert!(t.remove_steer_line(steer_id));
    t.handle_session_update(&json!({"update": {
        "sessionUpdate": "agent_message_chunk",
        "messageId": "m1",
        "content": {"type": "text", "text": " second"}
    }}));
    let answer = t
        .entries()
        .iter()
        .find_map(|entry| match entry {
            Entry::Answer(answer) => Some(answer.text.as_str()),
            _ => None,
        })
        .unwrap();
    assert_eq!(answer, "first second");
}

#[test]
fn toggle_at_toggles_working_children() {
    use rossii::acp::transcript::ClickTarget;
    use rossii::tui::render::render_transcript_lines;

    let mut t = Transcript::new(BlockMode::Open);
    t.set_now(0);
    t.handle_session_update(&json!({"update": {
        "sessionUpdate": "agent_thought_chunk",
        "content": {"type": "text", "text": "hmm"}
    }}));
    t.close_thought();
    t.handle_session_update(&json!({"update": {
        "sessionUpdate": "tool_call",
        "toolCallId": "t1",
        "title": "shell · ls",
        "status": "completed",
        "rawInput": {"command": "ls"},
        "content": [{"type": "content", "content": {"type": "text", "text": "file.txt"}}]
    }}));

    let lines = render_transcript_lines(&t, 80);
    let target_for = |needle: &str| -> ClickTarget {
        lines
            .iter()
            .find(|line| line.text.contains(needle))
            .and_then(|line| line.target)
            .unwrap_or_else(|| panic!("no click target on line with {needle:?}: {lines:?}"))
    };
    let work_target = target_for("▾ Working");
    let thought_target = target_for("💭 Thought");
    let tools_target = target_for("▾ Tools");
    let tool_target = target_for("· shell");
    assert_ne!(thought_target, tools_target);
    assert!(matches!(work_target, ClickTarget::Working { .. }));
    assert!(matches!(thought_target, ClickTarget::Thought { .. }));
    assert!(matches!(tools_target, ClickTarget::Tools { .. }));
    assert!(matches!(tool_target, ClickTarget::Tool { .. }));
    // Body lines belong to the block they are part of.
    assert_eq!(target_for("hmm"), thought_target);

    assert!(t.toggle_at(thought_target));
    match &t.entries()[0] {
        Entry::Working(work) => assert!(!work.entries()[0].as_thought().unwrap().is_expanded()),
        other => panic!("expected working entry, got {other:?}"),
    }
    assert!(t.toggle_at(tools_target));
    match &t.entries()[0] {
        Entry::Working(work) => assert!(!work.entries()[1].as_tools().unwrap().is_expanded()),
        other => panic!("expected working entry, got {other:?}"),
    }
    assert!(t.toggle_at(tool_target));
    match &t.entries()[0] {
        Entry::Working(work) => {
            assert!(!work.entries()[1].as_tools().unwrap().tools()[0].is_expanded())
        }
        other => panic!("expected working entry, got {other:?}"),
    }
    assert!(t.toggle_at(work_target));
    match &t.entries()[0] {
        Entry::Working(work) => assert!(!work.is_expanded()),
        other => panic!("expected working entry, got {other:?}"),
    }
    assert!(!t.toggle_at(ClickTarget::Working { entry: 99 }));
}

// ─── Goose label enrichment (`spawn_tool_title_enrichment`) ─────────────────

#[test]
fn enrichment_title_update_replaces_default_title_and_keeps_command_and_output() {
    let mut t = transcript();
    send(
        &mut t,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t1",
            "title": "shell · ls -la",
            "status": "in_progress",
            "rawInput": {"command": "ls -la"}
        }),
    );
    // goose's spawn_tool_title_enrichment: title-only update, no status/content.
    send(
        &mut t,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t1",
            "title": "List the project files"
        }),
    );
    let block = t.tool_block(0);
    assert_eq!(block.title(), "List the project files");
    assert_eq!(block.detail_text().as_deref(), Some("ls -la"));
    assert_eq!(
        block.status(),
        "in_progress",
        "status is kept from the previous update"
    );

    send(
        &mut t,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t1",
            "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": "Cargo.toml"}}]
        }),
    );
    let block = t.tool_block(0);
    assert_eq!(
        block.title(),
        "List the project files",
        "completion must not drop the LLM title"
    );
    assert!(block.text().contains("Cargo.toml"));
    let bar = block.bar_label();
    assert!(bar.contains("List the project files"), "{bar}");
    assert!(!bar.contains("shell"), "{bar}");
}

#[test]
fn enrichment_title_update_does_not_split_a_streaming_answer() {
    let mut t = transcript();
    tool_call(&mut t, "t1", "shell");
    text_chunk(&mut t, "Hello ", "m2");
    // The enriched title is generated asynchronously and can land while the
    // next model message is still streaming.
    send(
        &mut t,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t1",
            "title": "Run ls"
        }),
    );
    text_chunk(&mut t, "world", "m2");

    let answers = t
        .entries()
        .iter()
        .filter(|entry| matches!(entry, Entry::Answer(_)))
        .count();
    assert_eq!(answers, 1, "title enrichment must not close the answer: {:?}", t.entries());
    assert_eq!(answer_text(&t), "Hello world");
    assert_eq!(t.tool_block(0).title(), "Run ls");
}

#[test]
fn enrichment_title_update_does_not_finish_an_open_thought() {
    let mut t = transcript();
    tool_call(&mut t, "t1", "shell");
    thought(&mut t, "thinking");
    send(
        &mut t,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "t1",
            "title": "Run ls"
        }),
    );
    thought(&mut t, " more");

    assert_eq!(t.thought_count(), 1, "title enrichment must not split the thought");
    assert_eq!(t.thought(0).text(), "thinking more");
    assert!(!t.thought(0).is_finished(), "an open thought stays open");
    assert_eq!(t.tool_block(0).title(), "Run ls");
}
