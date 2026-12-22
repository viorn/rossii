//! Width-aware plain-text rendering of transcript entries and blocks (port of
//! the layout rules of the pi-tui components). The ratatui layer styles these
//! lines; tests pin the layout here.

use chrono::{Local, TimeZone};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::acp::blocks::{
    ThoughtBlock, ToolCallBlock, ToolsGroup, WorkingChild, WorkingGroup, PREFIX_WIDTH,
};
use crate::acp::transcript::{ClickTarget, Entry, Transcript};
use crate::acp::turn_separator::TurnSeparator;
use crate::tui::markdown::{self, MdSpan, MdTheme};

const DETAIL_INDENT: usize = 2;
const DETAIL_MAX_COLLAPSED: usize = 2;

/// Visual role of a rendered transcript line (the ratatui layer picks the
/// colours; the text itself carries no escape codes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineKind {
    #[default]
    Plain,
    /// A user question: cyan gutter, bold text.
    User,
    /// The dashed turn separator (dim gray, 256-colour 242).
    TurnRule,
    /// A transcript notice: dim, warnings (`⚠ …`) yellow.
    Notice,
    /// Expanded thought text (light gray, 256-colour 248).
    ThoughtBody,
    /// Expanded tool output (light gray, 256-colour 248).
    ToolBody,
}

/// A rendered transcript line plus the block it toggles when clicked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedLine {
    pub text: String,
    pub target: Option<ClickTarget>,
    pub kind: LineKind,
    /// Display-cell style spans from markdown inline formatting.
    pub spans: Vec<MdSpan>,
    /// Display width of the leading tree connectors (`  ├─ ` / `  │  `).
    /// They are chrome, not body text, so the ratatui layer leaves them
    /// uncoloured on thought/tool body lines.
    pub tree_prefix: usize,
}

fn lines_with_kind(lines: Vec<String>, kind: LineKind) -> Vec<RenderedLine> {
    lines
        .into_iter()
        .map(|text| RenderedLine {
            text,
            target: None,
            kind,
            spans: Vec::new(),
            tree_prefix: 0,
        })
        .collect()
}

fn strip(lines: Vec<RenderedLine>) -> Vec<String> {
    lines.into_iter().map(|line| line.text).collect()
}

// ─── Width helpers ──────────────────────────────────────────────────────────

pub fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Fit `text` into `width` cells, appending `ellipsis` when it had to be cut.
pub fn truncate_to_width(text: &str, width: usize, ellipsis: &str) -> String {
    if width == 0 {
        return String::new();
    }
    if display_width(text) <= width {
        return text.to_string();
    }
    let ellipsis_width = display_width(ellipsis);
    let limit = width.saturating_sub(ellipsis_width);
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + ch_width > limit {
            break;
        }
        out.push(ch);
        used += ch_width;
    }
    out.push_str(ellipsis);
    out
}

fn fit(text: &str, width: usize) -> String {
    truncate_to_width(text, width, "…")
}

fn split_long_word(
    word: &str,
    width: usize,
    lines: &mut Vec<String>,
    current: &mut String,
    current_width: &mut usize,
) {
    let mut buffer = String::new();
    let mut buffer_width = 0;
    for ch in word.chars() {
        let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if buffer_width + ch_width > width && !buffer.is_empty() {
            lines.push(std::mem::take(&mut buffer));
            buffer_width = 0;
        }
        buffer.push(ch);
        buffer_width += ch_width;
    }
    *current = buffer;
    *current_width = buffer_width;
}

/// Word-wrap text to `width` display cells, keeping literal newlines.
pub fn wrap_text(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        if paragraph.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut current_width = 0usize;
        for word in paragraph.split_whitespace() {
            let word_width = display_width(word);
            if current.is_empty() {
                if word_width <= width {
                    current.push_str(word);
                    current_width = word_width;
                } else {
                    split_long_word(word, width, &mut lines, &mut current, &mut current_width);
                }
            } else if current_width + 1 + word_width <= width {
                current.push(' ');
                current.push_str(word);
                current_width += 1 + word_width;
            } else {
                lines.push(std::mem::take(&mut current));
                current_width = 0;
                if word_width <= width {
                    current.push_str(word);
                    current_width = word_width;
                } else {
                    split_long_word(word, width, &mut lines, &mut current, &mut current_width);
                }
            }
        }
        if !current.is_empty() {
            lines.push(current);
        } else if lines.last().map(|line| !line.is_empty()).unwrap_or(true) {
            // A paragraph with only whitespace still occupies a line.
            lines.push(String::new());
        }
    }
    lines
}

fn one_line(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

fn sanitize_detail(detail: &str) -> String {
    detail
        .split('\n')
        .map(one_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn clip_prefix(raw: &str, prefix_width: usize) -> String {
    if prefix_width == 0 {
        return String::new();
    }
    if prefix_width >= PREFIX_WIDTH {
        return raw.to_string();
    }
    truncate_to_width(raw, prefix_width, "")
}

fn shift_spans(spans: Vec<MdSpan>, offset: usize, clip: Option<usize>) -> Vec<MdSpan> {
    spans
        .into_iter()
        .filter_map(|span| {
            let start = span.start + offset;
            let mut end = span.end + offset;
            if let Some(limit) = clip {
                if start >= limit {
                    return None;
                }
                end = end.min(limit);
            }
            Some(MdSpan {
                start,
                end,
                style: span.style,
            })
        })
        .collect()
}

/// Render markdown into transcript lines prefixed with `prefix` (the prefix
/// shifts display-cell spans; it is not part of the markdown text).
fn markdown_lines(
    text: &str,
    width: usize,
    theme: MdTheme,
    kind: LineKind,
    target: Option<ClickTarget>,
    prefix: &str,
) -> Vec<RenderedLine> {
    let offset = display_width(prefix);
    markdown::render(text, width, theme)
        .into_iter()
        .map(|line| RenderedLine {
            text: format!("{prefix}{}", line.text),
            target,
            kind,
            spans: shift_spans(line.spans, offset, None),
            tree_prefix: 0,
        })
        .collect()
}

/// Attach the tree connector to every line of an already-rendered child.
fn push_tree_child(
    out: &mut Vec<RenderedLine>,
    child_lines: Vec<RenderedLine>,
    is_last: bool,
    prefix_width: usize,
    child_width: usize,
) {
    let first = if is_last { "  └─ " } else { "  ├─ " };
    let continuation = if is_last { "     " } else { "  │  " };
    for (index, line) in child_lines.into_iter().enumerate() {
        let prefix = clip_prefix(if index == 0 { first } else { continuation }, prefix_width);
        let truncated = display_width(&line.text) > child_width;
        let fitted = if truncated {
            truncate_to_width(&line.text, child_width, "…")
        } else {
            line.text
        };
        let prefix_width_actual = display_width(&prefix);
        let clip = if truncated { Some(child_width) } else { None };
        out.push(RenderedLine {
            text: format!("{prefix}{fitted}"),
            target: line.target,
            kind: line.kind,
            spans: shift_spans(line.spans, prefix_width_actual, clip),
            tree_prefix: prefix_width_actual + line.tree_prefix,
        });
    }
}

// ─── Blocks ─────────────────────────────────────────────────────────────────

fn render_thought_block_lines(
    block: &ThoughtBlock,
    width: usize,
    indent: usize,
    target: Option<ClickTarget>,
) -> Vec<RenderedLine> {
    let margin = if width > indent {
        " ".repeat(indent)
    } else {
        String::new()
    };
    let inner = (width.saturating_sub(margin.len())).max(1);
    let mut lines = vec![RenderedLine {
        text: format!("{margin}{}", fit(&block.bar_label(), inner)),
        target,
        kind: LineKind::Plain,
        spans: Vec::new(),
        tree_prefix: 0,
    }];
    if block.is_expanded() && !block.text().is_empty() {
        lines.extend(markdown_lines(
            block.text(),
            inner,
            MdTheme::Tinted,
            LineKind::ThoughtBody,
            target,
            &margin,
        ));
    }
    lines
}

pub fn render_thought_block(block: &ThoughtBlock, width: usize, indent: usize) -> Vec<String> {
    strip(render_thought_block_lines(block, width, indent, None))
}

fn render_tool_block_lines(
    block: &ToolCallBlock,
    width: usize,
    indent: usize,
    target: Option<ClickTarget>,
) -> Vec<RenderedLine> {
    let margin = " ".repeat(indent);
    let inner = (width.saturating_sub(indent)).max(1);
    let body_width = (inner.saturating_sub(DETAIL_INDENT)).max(1);

    let mut lines = vec![RenderedLine {
        text: format!("{margin}{}", fit(&block.bar_label(), inner)),
        target,
        kind: LineKind::Plain,
        spans: Vec::new(),
        tree_prefix: 0,
    }];

    if let Some(detail) = block.detail_text() {
        let sanitized = sanitize_detail(&detail);
        if !sanitized.trim().is_empty() {
            let mut wrapped: Vec<String> = sanitized
                .split('\n')
                .flat_map(|line| {
                    if line.is_empty() {
                        vec![String::new()]
                    } else {
                        wrap_text(line, body_width)
                    }
                })
                .collect();
            if !block.is_expanded() && wrapped.len() > DETAIL_MAX_COLLAPSED {
                wrapped.truncate(DETAIL_MAX_COLLAPSED);
                if let Some(last) = wrapped.last_mut() {
                    let cut = truncate_to_width(last, body_width.saturating_sub(1).max(1), "");
                    *last = format!("{cut}…");
                }
            }
            for line in wrapped {
                lines.push(RenderedLine {
                    text: format!("{margin}{}{line}", " ".repeat(DETAIL_INDENT)),
                    target,
                    kind: LineKind::Plain,
                    spans: Vec::new(),
                    tree_prefix: 0,
                });
            }
        }
    }

    if block.is_expanded() && !block.text().is_empty() {
        let prefix = format!("{margin}{}", " ".repeat(DETAIL_INDENT));
        lines.extend(markdown_lines(
            block.text(),
            body_width,
            MdTheme::Tinted,
            LineKind::ToolBody,
            target,
            &prefix,
        ));
    }
    lines
}

pub fn render_tool_block(block: &ToolCallBlock, width: usize, indent: usize) -> Vec<String> {
    strip(render_tool_block_lines(block, width, indent, None))
}

fn render_tools_group_lines(
    group: &ToolsGroup,
    width: usize,
    indent: usize,
    entry: Option<(usize, usize)>,
) -> Vec<RenderedLine> {
    let margin = if width > indent {
        " ".repeat(indent)
    } else {
        String::new()
    };
    let inner = (width.saturating_sub(margin.len())).max(1);
    let bar_target = entry.map(|(entry, child)| ClickTarget::Tools { entry, child });
    let mut lines = vec![RenderedLine {
        text: format!("{margin}{}", fit(&group.bar_label(), inner)),
        target: bar_target,
        kind: LineKind::Plain,
        spans: Vec::new(),
        tree_prefix: 0,
    }];
    if !group.is_expanded() {
        return lines;
    }

    let prefix_width = PREFIX_WIDTH.min(width.saturating_sub(1));
    let child_width = width.saturating_sub(prefix_width).max(1);
    let tools = group.tools();
    for (index, child) in tools.iter().enumerate() {
        let target = entry.map(|(entry, group_child)| ClickTarget::Tool {
            entry,
            child: group_child,
            tool: index,
        });
        let child_lines = render_tool_block_lines(child, child_width, 0, target);
        push_tree_child(
            &mut lines,
            child_lines,
            index == tools.len() - 1,
            prefix_width,
            child_width,
        );
    }
    lines
}

pub fn render_tools_group(group: &ToolsGroup, width: usize, indent: usize) -> Vec<String> {
    strip(render_tools_group_lines(group, width, indent, None))
}

fn render_working_group_lines(
    group: &WorkingGroup,
    width: usize,
    indent: usize,
    entry_index: Option<usize>,
) -> Vec<RenderedLine> {
    let margin = if width > indent {
        " ".repeat(indent)
    } else {
        String::new()
    };
    let inner = (width.saturating_sub(margin.len())).max(1);
    let bar_target = entry_index.map(|entry| ClickTarget::Working { entry });
    let mut lines = vec![RenderedLine {
        text: format!("{margin}{}", fit(&group.bar_label(), inner)),
        target: bar_target,
        kind: LineKind::Plain,
        spans: Vec::new(),
        tree_prefix: 0,
    }];
    if !group.is_expanded() {
        return lines;
    }

    let prefix_width = PREFIX_WIDTH.min(width.saturating_sub(1));
    let child_width = width.saturating_sub(prefix_width).max(1);
    let entries = group.entries();
    for (index, child) in entries.iter().enumerate() {
        let child_lines = match child {
            WorkingChild::Thought(thought) => {
                let target =
                    entry_index.map(|entry| ClickTarget::Thought { entry, child: index });
                render_thought_block_lines(thought, child_width, 0, target)
            }
            WorkingChild::Tools(tools) => {
                let entry = entry_index.map(|entry| (entry, index));
                render_tools_group_lines(tools, child_width, 0, entry)
            }
        };
        push_tree_child(
            &mut lines,
            child_lines,
            index == entries.len() - 1,
            prefix_width,
            child_width,
        );
    }
    lines
}

pub fn render_working_group(group: &WorkingGroup, width: usize, indent: usize) -> Vec<String> {
    strip(render_working_group_lines(group, width, indent, None))
}

// ─── Entries ────────────────────────────────────────────────────────────────

pub fn render_user_message(text: &str, width: usize) -> Vec<String> {
    if width == 0 || text.is_empty() {
        return Vec::new();
    }
    const PREFIX: &str = " ▌ ";
    let prefix_width = PREFIX_WIDTH_USER.min(width.saturating_sub(1));
    let inner = (width.saturating_sub(prefix_width)).max(1);
    let prefix = if prefix_width == 0 {
        String::new()
    } else if prefix_width < PREFIX_WIDTH_USER {
        truncate_to_width(PREFIX, prefix_width, "")
    } else {
        PREFIX.to_string()
    };
    let mut out = Vec::new();
    for line in wrap_text(text, inner) {
        let fitted = fit(&line, inner);
        let rendered = format!("{prefix}{fitted}");
        out.push(if display_width(&rendered) > width {
            truncate_to_width(&rendered, width, "…")
        } else {
            rendered
        });
    }
    out
}

const PREFIX_WIDTH_USER: usize = 3;

fn render_answer(label: &str, text: &str, width: usize) -> Vec<RenderedLine> {
    let margin = if width > 1 { " " } else { "" };
    let inner = (width.saturating_sub(margin.len())).max(1);
    let mut lines = vec![RenderedLine {
        text: format!("{margin}{}", fit(label, inner)),
        target: None,
        kind: LineKind::Plain,
        spans: Vec::new(),
        tree_prefix: 0,
    }];
    if !text.is_empty() {
        lines.extend(markdown_lines(
            text,
            inner,
            MdTheme::Answer,
            LineKind::Plain,
            None,
            margin,
        ));
    }
    lines
}

fn render_notice(text: &str, width: usize) -> Vec<String> {
    let margin = if width > 1 { " " } else { "" };
    let inner = (width.saturating_sub(margin.len())).max(1);
    let mut lines = Vec::new();
    for line in wrap_text(text, inner) {
        lines.push(format!("{margin}{}", fit(&line, inner)));
    }
    lines
}

fn local_turn_parts(time_ms: i64) -> (String, String) {
    match Local.timestamp_millis_opt(time_ms).single() {
        Some(moment) => (
            moment.format("%Y-%m-%d %H:%M:%S").to_string(),
            moment.format("%H:%M:%S").to_string(),
        ),
        None => ("1970-01-01 00:00:00".to_string(), "00:00:00".to_string()),
    }
}

/// Render the whole transcript with per-line click targets.
pub fn render_transcript_lines(transcript: &Transcript, width: usize) -> Vec<RenderedLine> {
    let mut out = Vec::new();
    for (entry_index, entry) in transcript.entries().iter().enumerate() {
        match entry {
            Entry::TurnSeparator { time_ms } => {
                let (timestamp, time) = local_turn_parts(*time_ms);
                out.extend(lines_with_kind(
                    TurnSeparator::new(timestamp, time).render(width),
                    LineKind::TurnRule,
                ));
            }
            Entry::UserLine { text } => {
                out.extend(lines_with_kind(render_user_message(text, width), LineKind::User));
            }
            Entry::Answer(answer) => {
                out.extend(render_answer(&answer.label, &answer.text, width));
            }
            Entry::Working(work) => {
                out.extend(render_working_group_lines(work, width, 1, Some(entry_index)));
            }
            Entry::Notice(text) => {
                out.extend(lines_with_kind(render_notice(text, width), LineKind::Notice));
            }
            Entry::Steer { text, acked, .. } => {
                let label = if *acked {
                    format!("⤴ steer queued: {text}")
                } else {
                    format!("⤴ steering: {text}")
                };
                out.extend(lines_with_kind(render_notice(&label, width), LineKind::Notice));
            }
        }
    }
    out
}

/// Render the whole transcript for a viewport of `width` columns.
pub fn render_transcript(transcript: &Transcript, width: usize) -> Vec<String> {
    strip(render_transcript_lines(transcript, width))
}
