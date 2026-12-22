//! Rendering tests for transcript blocks and entries (ports of the width and
//! layout assertions from `acp-thought-test.ts`, `acp-tool-call-block-test.ts`,
//! `acp-tools-group-test.ts`, `acp-working-group-test.ts`,
//! `acp-user-message-test.ts`, `acp-turn-separator-test.ts`).

use rossii::acp::block_mode::BlockMode;
use rossii::acp::blocks::{ThoughtBlock, ToolCallBlock, ToolsGroup, WorkingChild, WorkingGroup};
use rossii::acp::transcript::Transcript;
use rossii::tui::render::{
    display_width, render_thought_block, render_tool_block, render_tools_group,
    render_transcript, render_user_message, render_working_group, truncate_to_width, wrap_text,
};
use serde_json::json;
use unicode_width::UnicodeWidthStr;

fn send(t: &mut Transcript, update: serde_json::Value) {
    t.handle_session_update(&json!({ "update": update }));
}

// ─── Width helpers ──────────────────────────────────────────────────────────

#[test]
fn width_helpers_handle_wide_and_emoji_characters() {
    assert_eq!(display_width("hello"), 5);
    assert_eq!(display_width("💭 ab"), 5, "emoji is 2 cells");
    assert_eq!(truncate_to_width("hello world", 8, "…"), "hello w…");
    assert_eq!(truncate_to_width("short", 8, "…"), "short");
    assert_eq!(truncate_to_width("hello", 0, "…"), "");
    assert_eq!(wrap_text("one two three", 8), vec!["one two", "three"]);
    assert_eq!(wrap_text("first\nsecond", 80), vec!["first", "second"]);
    assert_eq!(wrap_text("supercalifragilistic", 5), vec!["super", "calif", "ragil", "istic"]);
}

// ─── User message ───────────────────────────────────────────────────────────

#[test]
fn user_message_renders_with_gutter_and_wraps() {
    assert_eq!(render_user_message("сделай что-то", 80), vec![" ▌ сделай что-то"]);
    assert!(render_user_message("", 80).is_empty());
    assert_eq!(
        render_user_message("first line\nsecond line", 80),
        vec![" ▌ first line", " ▌ second line"]
    );

    let long = "слово ".repeat(30);
    let lines = render_user_message(long.trim(), 30);
    assert!(lines.len() > 1, "the text wrapped");
    for line in &lines {
        assert!(line.starts_with(" ▌ "), "gutter on: {line:?}");
        assert!(UnicodeWidthStr::width(line.as_str()) <= 30, "{line:?}");
    }
}

#[test]
fn user_message_fits_even_very_narrow_viewports() {
    let message = "длинный-вопрос ".repeat(10);
    for width in [1usize, 2, 3, 4, 5, 10, 20, 40, 80] {
        for line in render_user_message(&message, width) {
            assert!(
                UnicodeWidthStr::width(line.as_str()) <= width,
                "width {width}: {line:?}"
            );
        }
    }
}

// ─── Thought block ──────────────────────────────────────────────────────────

#[test]
fn streaming_thought_shows_bar_and_reasoning() {
    let mut block = ThoughtBlock::new(BlockMode::Live);
    block.append("first **thought**");
    let lines = render_thought_block(&block, 80, 1);
    assert!(lines.len() > 1, "expanded block takes more than the bar line");
    assert!(lines[0].contains("Thinking…"));
    assert!(lines[0].contains("click to collapse"));
    assert!(lines[0].starts_with(" 💭"), "{:?}", lines[0]);
    assert!(lines[1].contains("thought"), "reasoning is rendered live");
    assert!(lines[1].starts_with(" first"), "body shares the indent: {:?}", lines[1]);
}

#[test]
fn finished_thought_collapses_to_one_bar_and_expands_on_demand() {
    let mut block = ThoughtBlock::new(BlockMode::Live);
    block.append("some reasoning text");
    block.set_finished();
    let lines = render_thought_block(&block, 80, 1);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("Thought"));
    assert!(lines[0].contains("click to expand"));

    block.toggle();
    let lines = render_thought_block(&block, 80, 1);
    assert!(lines.len() > 1);
    assert!(lines[0].contains("click to collapse"));
    assert!(lines[1].contains("some reasoning text"));
}

#[test]
fn thought_bars_and_bodies_fit_the_viewport() {
    for width in [12usize, 30, 80] {
        let mut block = ThoughtBlock::new(BlockMode::Live);
        block.append(&format!("some long reasoning sentence {}", "word ".repeat(30)));
        for line in render_thought_block(&block, width, 1) {
            assert!(UnicodeWidthStr::width(line.as_str()) <= width, "{width}: {line:?}");
        }
    }

    let mut block = ThoughtBlock::new(BlockMode::Closed);
    block.append("x");
    assert_eq!(render_thought_block(&block, 80, 0)[0].chars().next(), Some('💭'));
    let empty = ThoughtBlock::new(BlockMode::Closed);
    assert!(render_thought_block(&empty, 80, 1)[0].starts_with(" 💭"));
}

// ─── Tool call block ────────────────────────────────────────────────────────

#[test]
fn tool_block_shows_bar_detail_and_output() {
    let mut block = ToolCallBlock::new(BlockMode::Live);
    block.set_title("shell · ls …");
    block.set_status("in_progress");
    block.set_detail(Some("ls -la"));
    block.append_content("first **result**");
    let lines = render_tool_block(&block, 80, 1);
    assert!(lines.len() > 1);
    assert!(lines[0].contains("🔄"), "{:?}", lines[0]);
    assert!(lines[0].contains("shell"));
    assert!(lines[0].contains("click to collapse"));
    assert_eq!(lines[1], "   ls -la", "detail indented two extra columns");
    assert!(lines.iter().any(|line| line.contains("result")));

    block.set_status("completed");
    block.set_finished();
    let lines = render_tool_block(&block, 80, 1);
    assert!(lines[0].contains("✅"));
    assert!(lines[0].contains("click to expand"));
    assert!(lines.iter().any(|line| line.contains("ls -la")), "detail stays visible when collapsed");
    assert!(!lines.iter().any(|line| line.contains("result")), "output hidden when collapsed");
}

#[test]
fn collapsed_tool_detail_is_capped_at_two_lines() {
    let mut block = ToolCallBlock::new(BlockMode::Closed);
    block.set_title("shell");
    block.set_status("pending");
    block.set_detail(Some(&"command-part ".repeat(30)));
    let lines = render_tool_block(&block, 40, 1);
    // Bar + at most two detail lines.
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[2].trim_end().ends_with('…'), "{:?}", lines[2]);
    block.set_expanded(true);
    let lines = render_tool_block(&block, 40, 1);
    assert!(lines.len() > 3, "expanded shows the whole command");
}

#[test]
fn tool_blocks_fit_the_viewport_when_narrow() {
    let mut block = ToolCallBlock::new(BlockMode::Live);
    block.set_title("shell · a-very-long-command");
    block.set_status("completed");
    block.set_detail(Some("a-very-long-command ".repeat(5).trim()));
    block.set_content("some long output ".repeat(10).trim());
    for width in [12usize, 30, 80] {
        for line in render_tool_block(&block, width, 1) {
            assert!(UnicodeWidthStr::width(line.as_str()) <= width, "{width}: {line:?}");
        }
    }
}

// ─── ToolsGroup ─────────────────────────────────────────────────────────────

fn tool(title: &str, status: &str) -> ToolCallBlock {
    let mut block = ToolCallBlock::new(BlockMode::Closed);
    block.set_title(title);
    block.set_status(status);
    block
}

#[test]
fn expanded_tools_group_uses_tree_prefixes() {
    let mut group = ToolsGroup::new(BlockMode::Open);
    group.add_child(tool("shell", "completed"));
    group.add_child(tool("read", "in_progress"));
    let lines = render_tools_group(&group, 80, 1);
    assert_eq!(lines.len(), 3, "bar + one line per collapsed leaf");
    assert!(lines[0].contains("▾"), "{:?}", lines[0]);
    assert!(lines[1].starts_with("  ├─ "), "first branch: {:?}", lines[1]);
    assert!(lines[2].starts_with("  └─ "), "last branch: {:?}", lines[2]);
    assert!(lines[1].contains("shell"));
    assert!(lines[2].contains("read"));
}

#[test]
fn tools_group_continuations_use_pipe_and_blank() {
    let mut group = ToolsGroup::new(BlockMode::Open);
    let mut first = tool("shell", "completed");
    first.set_content("output");
    first.set_expanded(true);
    let mut last = tool("read", "completed");
    last.set_content("more");
    last.set_expanded(true);
    group.add_child(first);
    group.add_child(last);
    let lines = render_tools_group(&group, 80, 1);
    let first_cont = lines.iter().find(|l| l.contains("output")).unwrap();
    let last_cont = lines.iter().find(|l| l.contains("more")).unwrap();
    assert!(first_cont.starts_with("  │  "), "{first_cont:?}");
    assert!(last_cont.starts_with("     "), "{last_cont:?}");
}

#[test]
fn collapsed_tools_group_hides_children_and_fits_narrow() {
    let mut group = ToolsGroup::new(BlockMode::Closed);
    group.add_child(tool("shell", "completed"));
    assert_eq!(render_tools_group(&group, 80, 1).len(), 1);

    let mut open = ToolsGroup::new(BlockMode::Open);
    let mut leaf = tool("shell", "completed");
    leaf.set_detail(Some("a-very-long-command ".repeat(5).trim()));
    leaf.set_content("some long output ".repeat(10).trim());
    leaf.set_expanded(true);
    open.add_child(leaf);
    for width in [1usize, 2, 5, 6, 12, 40, 80] {
        for line in render_tools_group(&open, width, 1) {
            assert!(
                UnicodeWidthStr::width(line.as_str()) <= width,
                "width {width}: {line:?}"
            );
        }
    }
}

#[test]
fn open_without_tools_keeps_tool_bodies_collapsed() {
    let mut work = WorkingGroup::new(BlockMode::OpenWithoutTools);
    let mut thought = ThoughtBlock::new(BlockMode::OpenWithoutTools);
    thought.append("visible thought");
    work.add_child(WorkingChild::Thought(thought));

    let mut group = ToolsGroup::new(BlockMode::OpenWithoutTools);
    let mut leaf = ToolCallBlock::new(BlockMode::OpenWithoutTools);
    leaf.set_title("shell · ls");
    leaf.set_status("completed");
    leaf.set_content("tool output");
    leaf.set_finished();
    group.add_child(leaf);
    group.set_finished();
    work.add_child(WorkingChild::Tools(group));
    work.set_finished();

    let lines = render_working_group(&work, 100, 1);
    let body = lines.join("\n");
    assert!(lines[0].contains("▾ Working"), "{body}");
    assert!(body.contains("visible thought"), "thought expanded: {body}");
    assert!(body.contains("Tools · 1"), "tools group visible: {body}");
    assert!(body.contains("shell"), "tool bar visible: {body}");
    assert!(body.contains("click to expand"), "tool leaf collapsed: {body}");
    assert!(!body.contains("tool output"), "tool body hidden: {body}");
}

// ─── WorkingGroup ───────────────────────────────────────────────────────────

#[test]
fn working_group_renders_tree_of_thoughts_and_tool_groups() {
    let mut work = WorkingGroup::new(BlockMode::Open);
    let mut one = ThoughtBlock::new(BlockMode::Closed);
    one.append("one");
    work.add_child(WorkingChild::Thought(one));
    let mut group = ToolsGroup::new(BlockMode::Closed);
    group.add_child(tool("shell", "completed"));
    work.add_child(WorkingChild::Tools(group));
    let mut two = ThoughtBlock::new(BlockMode::Closed);
    two.append("two");
    work.add_child(WorkingChild::Thought(two));

    let lines = render_working_group(&work, 100, 1);
    assert!(lines[0].contains("▾ Working"));
    assert!(lines[1].starts_with("  ├─ "), "{:?}", lines[1]);
    assert!(lines[1].contains("💭"), "{:?}", lines[1]);
    assert!(lines[2].starts_with("  ├─ "), "{:?}", lines[2]);
    assert!(lines[2].contains("Tools · 1"), "{:?}", lines[2]);
    assert!(lines[3].starts_with("  └─ "), "{:?}", lines[3]);
    assert!(lines[3].contains("💭"), "{:?}", lines[3]);
}

#[test]
fn working_group_nested_tools_continuation_and_narrow_fit() {
    let mut work = WorkingGroup::new(BlockMode::Open);
    let mut group = ToolsGroup::new(BlockMode::Open);
    group.add_child(tool("shell", "completed"));
    work.add_child(WorkingChild::Tools(group));
    let lines = render_working_group(&work, 100, 1);
    assert_eq!(lines.len(), 3, "bar + Tools bar + leaf");
    assert!(lines[1].starts_with("  └─ "), "{:?}", lines[1]);
    assert!(lines[2].starts_with("     "), "{:?}", lines[2]);
    assert!(lines[2].contains("shell"));

    let mut work = WorkingGroup::new(BlockMode::Open);
    let mut thought = ThoughtBlock::new(BlockMode::Open);
    thought.append(&"some reasoning ".repeat(8));
    work.add_child(WorkingChild::Thought(thought));
    let mut group = ToolsGroup::new(BlockMode::Open);
    let mut leaf = tool("shell", "completed");
    leaf.set_content(&"output ".repeat(10));
    leaf.set_expanded(true);
    group.add_child(leaf);
    work.add_child(WorkingChild::Tools(group));
    for width in [1usize, 2, 5, 6, 12, 40, 80] {
        for line in render_working_group(&work, width, 1) {
            assert!(
                UnicodeWidthStr::width(line.as_str()) <= width,
                "width {width}: {line:?}"
            );
        }
    }
}

#[test]
fn collapsed_working_group_hides_children() {
    let mut work = WorkingGroup::new(BlockMode::Open);
    let mut thought = ThoughtBlock::new(BlockMode::Open);
    thought.append("one");
    work.add_child(WorkingChild::Thought(thought));
    assert!(render_working_group(&work, 80, 1).len() > 1);
    work.set_expanded(false);
    let lines = render_working_group(&work, 80, 1);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("▸"));
}

// ─── Transcript rendering ───────────────────────────────────────────────────

#[test]
fn transcript_renders_user_answer_thought_and_tool_flow() {
    let mut t = Transcript::new(BlockMode::Closed);
    send(
        &mut t,
        json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "u",
            "content": {"type": "text", "text": "question"}
        }),
    );
    t.close_user();
    send(
        &mut t,
        json!({
            "sessionUpdate": "agent_thought_chunk",
            "content": {"type": "text", "text": "hmm"}
        }),
    );
    t.close_thought();
    send(
        &mut t,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "t1",
            "title": "shell · ls",
            "status": "completed",
            "rawInput": {"command": "ls"},
            "content": [{"type": "content", "content": {"type": "text", "text": "file.txt"}}]
        }),
    );
    send(
        &mut t,
        json!({
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": "Hello world"}
        }),
    );

    let lines = render_transcript(&t, 80);
    let text = lines.join("\n");
    assert!(text.contains(" ▌ question"), "{text}");
    assert!(text.contains("Working"), "{text}");
    assert!(text.contains("💬 Answer · 11 chars"), "{text}");
    assert!(text.contains(" Hello world"), "{text}");
    // Turn separator + 1 user line + 1 collapsed Working bar + answer label + answer body.
    assert_eq!(lines.len(), 5, "{lines:?}");
    assert!(lines[0].contains('┈'), "separator before the first turn: {lines:?}");
    for line in &lines {
        assert!(
            UnicodeWidthStr::width(line.as_str()) <= 80,
            "line too wide: {line:?}"
        );
    }
}

#[test]
fn transcript_renders_turn_separator_and_notices() {
    let mut t = Transcript::new(BlockMode::Closed);
    t.set_now(0);
    send(
        &mut t,
        json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "u1",
            "content": {"type": "text", "text": "one"}
        }),
    );
    t.close_user();
    send(
        &mut t,
        json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "u2",
            "content": {"type": "text", "text": "two"}
        }),
    );
    t.toggle_all_thoughts(&[]); // adds a notice

    let lines = render_transcript(&t, 40);
    let separator = lines
        .iter()
        .find(|line| line.contains('┈'))
        .expect("turn separator rendered");
    assert!(separator.starts_with(' '));
    assert_eq!(UnicodeWidthStr::width(separator.as_str()), 40, "{separator:?}");
    assert!(lines.iter().any(|line| line.contains("No thoughts")), "{lines:?}");
}

#[test]
fn transcript_answer_wraps_and_fits_narrow() {
    let mut t = Transcript::new(BlockMode::Closed);
    send(
        &mut t,
        json!({
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": "word ".repeat(40).trim()}
        }),
    );
    for width in [10usize, 20, 40, 80] {
        for line in render_transcript(&t, width) {
            assert!(
                UnicodeWidthStr::width(line.as_str()) <= width,
                "width {width}: {line:?}"
            );
        }
    }
}

#[test]
fn transcript_renders_provisional_and_queued_steer_lines() {
    use rossii::acp::block_mode::BlockMode;
    use rossii::acp::transcript::Transcript;

    let mut transcript = Transcript::new(BlockMode::Closed);
    let id = transcript.add_steer_line("more context");
    let body = render_transcript(&transcript, 40).join("\n");
    assert!(body.contains("⤴ steering: more context"), "{body}");

    assert!(transcript.mark_steer_acked(id));
    let body = render_transcript(&transcript, 40).join("\n");
    assert!(body.contains("⤴ steer queued: more context"), "{body}");
    assert!(!body.contains("⤴ steering:"), "{body}");

    assert!(transcript.remove_steer_line(id));
    assert!(render_transcript(&transcript, 40).is_empty());
    assert!(!transcript.remove_steer_line(id));
}
