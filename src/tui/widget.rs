//! Ratatui layer: paints `ChatApp` state onto a terminal frame using the
//! width-aware plain-text renderer from `tui::render`.

use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};
use unicode_width::UnicodeWidthChar;

use crate::tui::app::ChatApp;
use crate::tui::composer::{visual_cursor, wrap_composer_lines};
use crate::tui::markdown::{MdColor, MdStyle};
use crate::tui::render::{
    LineKind, RenderedLine, display_width, render_transcript_lines, truncate_to_width,
};
use crate::tui::selection::SelectionPoint;

const MENU_MAX_ROWS: usize = 6;
const CHOICE_MAX_ROWS: usize = 10;

/// Accent of the expand/collapse hint on collapsible blocks and of the
/// composer border (port of `hintAccent` / `editorTheme.borderColor`).
const HINT_ACCENT: Color = Color::Cyan;
/// Muted text: header context, status line, notices, placeholder.
const MUTED: Color = Color::DarkGray;
/// Turn rule (256-colour 242 from the original `RULE_COLOR`).
const RULE_COLOR: Color = Color::Indexed(242);
/// Thought/tool body text (256-colour 248 from the original `THOUGHT_COLOR`).
const BLOCK_BODY_COLOR: Color = Color::Indexed(248);

/// Expand/collapse hints the original colours with the shared cyan accent.
const COLLAPSE_HINTS: &[&str] = &[
    "click to expand",
    "click to collapse",
    "/think expand",
    "/think collapse",
    "/tool expand",
    "/tool collapse",
    "/tool group expand",
    "/tool group collapse",
    "/work expand",
    "/work collapse",
];

fn draw_lines(frame: &mut Frame, area: Rect, lines: &[String]) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let text: Vec<Line> = lines.iter().map(|line| Line::from(line.as_str())).collect();
    Paragraph::new(text).render(area, frame.buffer_mut());
}

fn line_base_style(line: &RenderedLine) -> Style {
    match line.kind {
        LineKind::Plain => Style::default(),
        LineKind::User => Style::default().add_modifier(Modifier::BOLD),
        LineKind::TurnRule => Style::default().fg(RULE_COLOR),
        LineKind::Notice => {
            if line.text.trim_start().starts_with('⚠') {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default().fg(MUTED)
            }
        }
        LineKind::ThoughtBody | LineKind::ToolBody => Style::default().fg(BLOCK_BODY_COLOR),
    }
}

/// Display-cell ranges whose style overrides the line's base style:
/// expand/collapse hints (cyan), the user gutter (cyan) and the leading tool
/// status icon (green/red/yellow/gray by status).
fn line_overrides(line: &RenderedLine) -> Vec<(usize, usize, Style)> {
    let text = &line.text;
    let hint_style = Style::default().fg(HINT_ACCENT);
    let mut ranges = Vec::new();
    if line.tree_prefix > 0 {
        ranges.push((0, line.tree_prefix, Style::default()));
    }
    for hint in COLLAPSE_HINTS {
        for (index, matched) in text.match_indices(hint) {
            let start = display_width(&text[..index]);
            let end = start + display_width(matched);
            ranges.push((start, end, hint_style));
        }
    }
    if line.kind == LineKind::User {
        if let Some(index) = text.find('▌') {
            let start = display_width(&text[..index]);
            ranges.push((start, start + 1, hint_style));
        }
    }
    if line.kind == LineKind::Plain {
        let trimmed = text.trim_start_matches(' ');
        let leading = text.len() - trimmed.len();
        if let Some(icon) = trimmed.chars().next() {
            let color = match icon {
                '✅' => Some(Color::Green),
                '❌' => Some(Color::Red),
                '🔄' => Some(Color::Yellow),
                '⏳' => Some(MUTED),
                _ => None,
            };
            if let Some(color) = color {
                let icon_len = icon.len_utf8();
                let start = display_width(&text[..leading]);
                let end = start + display_width(&text[leading..leading + icon_len]);
                ranges.push((start, end, Style::default().fg(color)));
            }
        }
    }
    ranges
}

fn add_styled_char(
    spans: &mut Vec<Span<'static>>,
    current: &mut String,
    current_style: &mut Option<Style>,
    style: Style,
    ch: char,
) {
    if *current_style != Some(style) {
        if let Some(previous) = current_style.take() {
            let text = std::mem::take(current);
            spans.push(Span::styled(text, previous));
        }
        *current_style = Some(style);
    }
    current.push(ch);
}

/// Turn a rendered transcript line into styled spans, adding the active text
/// selection (reverse video) on top of the line's own colours.
/// Layer a markdown inline style on top of the line's base colour.
fn apply_md_style(base: Style, md: MdStyle) -> Style {
    let mut style = base;
    if let Some(color) = md.color {
        style = style.fg(match color {
            MdColor::Cyan => Color::Cyan,
            MdColor::Blue => Color::Blue,
            MdColor::Yellow => Color::Yellow,
        });
    }
    if md.dim {
        if md.color.is_none() {
            style = style.fg(MUTED);
        } else {
            style = style.add_modifier(Modifier::DIM);
        }
    }
    if md.bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    if md.italic {
        style = style.add_modifier(Modifier::ITALIC);
    }
    if md.underline {
        style = style.add_modifier(Modifier::UNDERLINED);
    }
    if md.strike {
        style = style.add_modifier(Modifier::CROSSED_OUT);
    }
    style
}

fn styled_transcript_line(
    line: &RenderedLine,
    selection: Option<(usize, usize)>,
) -> Line<'static> {
    let base = line_base_style(line);
    let overrides = line_overrides(line);
    let mut spans = Vec::new();
    let mut current = String::new();
    let mut current_style: Option<Style> = None;
    let mut cell = 0usize;
    let mut previous_style = base;
    for ch in line.text.chars() {
        let width = UnicodeWidthChar::width(ch).unwrap_or(0);
        let mut style = base;
        if let Some(span) = line
            .spans
            .iter()
            .find(|span| cell >= span.start && cell < span.end)
        {
            style = apply_md_style(style, span.style);
        }
        for (start, end, override_style) in &overrides {
            if cell >= *start && cell < *end {
                style = *override_style;
            }
        }
        if let Some((from, to)) = selection {
            if cell >= from && cell < to {
                style = style.add_modifier(Modifier::REVERSED);
            }
        }
        if width == 0 {
            style = previous_style;
        } else {
            previous_style = style;
        }
        add_styled_char(&mut spans, &mut current, &mut current_style, style, ch);
        cell += width;
    }
    if let Some(style) = current_style {
        spans.push(Span::styled(current, style));
    }
    Line::from(spans)
}

/// Draw visible transcript rows, reversing the cells covered by the active
/// text selection.
fn draw_transcript_lines(
    frame: &mut Frame,
    area: Rect,
    visible: &[RenderedLine],
    first_line: usize,
    app: &ChatApp,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let selection = app.selection();
    let text: Vec<Line> = visible
        .iter()
        .enumerate()
        .map(|(offset, rendered)| {
            let document_line = first_line + offset;
            let span = selection.line_span(document_line, display_width(&rendered.text));
            styled_transcript_line(rendered, span)
        })
        .collect();
    Paragraph::new(text).render(area, frame.buffer_mut());
}

/// Draw a single muted line (the composer placeholder).
fn draw_dim_lines(frame: &mut Frame, area: Rect, lines: &[String]) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let dim = Style::default().fg(MUTED);
    let text: Vec<Line> = lines
        .iter()
        .map(|line| Line::from(Span::styled(line.as_str(), dim)))
        .collect();
    Paragraph::new(text).render(area, frame.buffer_mut());
}

fn draw_styled_line(frame: &mut Frame, area: Rect, spans: Vec<Span<'static>>) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    Paragraph::new(Line::from(spans)).render(area, frame.buffer_mut());
}

fn draw_colored_lines(frame: &mut Frame, area: Rect, lines: &[String], color: Color) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let style = Style::default().fg(color);
    let text: Vec<Line> = lines
        .iter()
        .map(|line| Line::from(Span::styled(line.as_str(), style)))
        .collect();
    Paragraph::new(text).render(area, frame.buffer_mut());
}

/// Transient flash at the top-right corner of the screen, reverse video
/// (port of `AltScreenFlashContainer`: `" Copied! "` painted over row 0).
fn draw_flash(frame: &mut Frame, area: Rect, app: &ChatApp) {
    let Some(message) = app.flash_message() else {
        return;
    };
    if area.width == 0 || area.height == 0 {
        return;
    }
    let label = truncate_to_width(&format!(" {message} "), area.width as usize, "");
    let width = display_width(&label) as u16;
    if width == 0 {
        return;
    }
    let x = area.x + area.width.saturating_sub(width);
    let style = Style::default().add_modifier(Modifier::REVERSED);
    frame
        .buffer_mut()
        .set_string(x, area.y, &label, style);
}

fn menu_lines(app: &ChatApp, width: usize) -> Vec<String> {
    let Some(menu) = app.menu() else {
        return Vec::new();
    };
    let height = menu.items.len().min(MENU_MAX_ROWS);
    let start = if menu.selected >= height {
        menu.selected + 1 - height
    } else {
        0
    };
    menu.items
        .iter()
        .skip(start)
        .take(height)
        .enumerate()
        .map(|(offset, item)| {
            let index = start + offset;
            let marker = if index == menu.selected { "▶ " } else { "  " };
            let description = item
                .description
                .as_deref()
                .map(|description| format!(" — {description}"))
                .unwrap_or_default();
            let raw = format!("{marker}{}{}", item.value, description);
            truncate_to_width(&raw, width, "…")
        })
        .collect()
}

fn permission_lines(app: &ChatApp, width: usize) -> Vec<String> {
    let Some(prompt) = app.permission_prompt() else {
        return Vec::new();
    };
    let mut lines = vec![truncate_to_width(
        &format!("⚡ {}", prompt.title),
        width,
        "…",
    )];
    if prompt.options.is_empty() {
        lines.push(truncate_to_width("▶ Cancel", width, "…"));
        return lines;
    }
    for (index, option) in prompt.options.iter().enumerate() {
        let marker = if index == prompt.selected { "▶ " } else { "  " };
        let description = option
            .description
            .as_deref()
            .map(|description| format!(" — {description}"))
            .unwrap_or_default();
        let raw = format!("{marker}{}{description}", option.name);
        lines.push(truncate_to_width(&raw, width, "…"));
    }
    lines
}

fn choice_lines(app: &ChatApp, width: usize) -> Vec<String> {
    let Some(menu) = app.choice_menu() else {
        return Vec::new();
    };
    let mut lines = vec![truncate_to_width(
        &format!("⚙ {}", menu.title()),
        width,
        "…",
    )];
    let label = if menu.filter().is_empty() {
        "type to filter".to_string()
    } else {
        format!("{}▏", menu.filter())
    };
    let search_line = if menu.is_multi() {
        format!("Search: {label} · Space toggle · Enter confirm")
    } else {
        format!("Search: {label}")
    };
    lines.push(truncate_to_width(&search_line, width, "…"));
    let items = menu.matching();
    if items.is_empty() {
        lines.push(truncate_to_width("  No matches", width, "…"));
        return lines;
    }
    let height = items.len().min(CHOICE_MAX_ROWS);
    let selected = menu.selected();
    let start = if selected >= height {
        selected + 1 - height
    } else {
        0
    };
    for (offset, item) in items.iter().skip(start).take(height).enumerate() {
        let index = start + offset;
        let marker = if index == selected { "▶ " } else { "  " };
        let checkbox = if menu.is_multi() {
            if menu.is_checked(&item.value) { "[x] " } else { "[ ] " }
        } else {
            ""
        };
        let description = item
            .description
            .as_deref()
            .map(|description| format!(" — {description}"))
            .unwrap_or_default();
        let raw = format!("{marker}{checkbox}{}{description}", item.label);
        lines.push(truncate_to_width(&raw, width, "…"));
    }
    // Scroll position when the list does not fit (same shape as pi-tui's
    // SelectList, which prints `  (selected/total)` below the window).
    if items.len() > height {
        lines.push(truncate_to_width(
            &format!("  ({}/{})", selected + 1, items.len()),
            width,
            "…",
        ));
    }
    lines
}

struct ScreenAreas {
    header: Rect,
    transcript: Rect,
    loader: Rect,
    sep_above_composer: Rect,
    composer: Rect,
    sep_below_composer: Rect,
    status: Rect,
}

/// Pack the status pieces into as many rows as `width` needs, so narrow
/// terminals wrap instead of cutting the right-hand information off. A piece
/// wider than the whole row is ellipsized rather than hard-clipped.
fn status_lines(app: &ChatApp, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_width = 0usize;
    for part in app.status_parts() {
        let part = truncate_to_width(&part, width, "…");
        let part_width = display_width(&part);
        if current.is_empty() {
            current = part;
            current_width = part_width;
        } else if current_width + 2 + part_width <= width {
            current.push_str("  ");
            current.push_str(&part);
            current_width += 2 + part_width;
        } else {
            lines.push(current);
            current = part;
            current_width = part_width;
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Modals float over the transcript: the chat layout below is unaffected, so
/// opening a menu never shrinks or shifts the visible history.
fn layout_areas(
    area: Rect,
    loader_height: u16,
    composer_height: u16,
    status_height: u16,
) -> ScreenAreas {
    let constraints = vec![
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(loader_height),
        Constraint::Length(1),
        Constraint::Length(composer_height),
        Constraint::Length(1),
        Constraint::Length(status_height),
    ];
    let chunks = Layout::vertical(constraints).split(area);
    ScreenAreas {
        header: chunks[0],
        transcript: chunks[1],
        loader: chunks[2],
        sep_above_composer: chunks[3],
        composer: chunks[4],
        sep_below_composer: chunks[5],
        status: chunks[6],
    }
}

fn compute_layout(area: Rect, app: &ChatApp) -> ScreenAreas {
    layout_areas(
        area,
        app.loader_text().is_some() as u16,
        app.composer().lines().len().max(1) as u16,
        status_lines(app, area.width as usize).len() as u16,
    )
}

/// Lines of all active overlays, top to bottom, with a rule above them so the
/// modal does not blend into the chat history underneath.
fn overlay_lines(app: &ChatApp, width: usize) -> Vec<String> {
    let mut lines = permission_lines(app, width);
    lines.extend(choice_lines(app, width));
    lines.extend(menu_lines(app, width));
    if !lines.is_empty() {
        lines.insert(0, "─".repeat(width));
    }
    lines
}

/// Bottom-aligned overlay rectangle over the transcript (clipped to it).
fn overlay_rect(transcript: Rect, line_count: usize) -> Option<Rect> {
    if line_count == 0 || transcript.width == 0 || transcript.height == 0 {
        return None;
    }
    let height = (line_count as u16).min(transcript.height);
    if height == 0 {
        return None;
    }
    Some(Rect::new(
        transcript.x,
        transcript.y + transcript.height - height,
        transcript.width,
        height,
    ))
}

/// Blank out a rectangle before painting an overlay so text underneath cannot
/// bleed through on the right or on unused rows.
fn clear_rect(frame: &mut Frame, area: Rect) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let blank = " ".repeat(area.width as usize);
    // `Style::default()` leaves existing cell modifiers/fg untouched (e.g.
    // markdown colours and REVERSED from a transcript selection), so a reset
    // style is required to wipe the cells under the overlay.
    let style = Style::reset();
    for y in area.y..area.y + area.height {
        frame
            .buffer_mut()
            .set_string(area.x, y, &blank, style);
    }
}

fn separator_text(width: u16) -> String {
    "─".repeat(width as usize)
}

/// Visible transcript range `(start, end)` for a viewport of `height` lines.
/// `scroll_from_bottom` is clamped to the top of the transcript so scrolling
/// past the beginning keeps the first lines visible instead of a blank area.
fn transcript_viewport(
    rendered_len: usize,
    height: usize,
    scroll_from_bottom: usize,
) -> (usize, usize) {
    if height == 0 {
        return (0, 0);
    }
    let max_scroll = rendered_len.saturating_sub(height);
    let scroll = scroll_from_bottom.min(max_scroll);
    let end = rendered_len - scroll;
    let start = end.saturating_sub(height);
    (start, end)
}

/// What the caller should do after a mouse event. A released drag returns the
/// selected text so the terminal front end can copy it (OSC 52).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MouseOutcome {
    #[default]
    Ignored,
    Handled,
    Copy(String),
}

/// Map a screen cell to a document caret inside the visible transcript. The
/// row is clamped to the viewport so a drag can run past its edges.
fn selection_point(
    transcript: Rect,
    rendered_len: usize,
    start: usize,
    end: usize,
    column: u16,
    row: u16,
    clamp_row: bool,
) -> Option<SelectionPoint> {
    if rendered_len == 0 || end <= start {
        return None;
    }
    let height = transcript.height;
    let rel_row = if row < transcript.y {
        if !clamp_row {
            return None;
        }
        0
    } else if row >= transcript.y + height {
        if !clamp_row {
            return None;
        }
        height.saturating_sub(1)
    } else {
        row - transcript.y
    };
    let line = (start + rel_row as usize).min(end - 1);
    let col = column.saturating_sub(transcript.x) as usize;
    Some(SelectionPoint::new(line, col))
}

/// Handle a mouse event: a left press starts a text selection, a drag extends
/// it (releasing copies the text), a plain click on a collapsible block's line
/// toggles it, and the wheel scrolls the transcript.
pub fn handle_mouse(app: &mut ChatApp, area: Rect, event: MouseEvent) -> MouseOutcome {
    match event.kind {
        MouseEventKind::ScrollUp => {
            app.scroll_by_wheel_with_shift(
                true,
                event.modifiers.contains(KeyModifiers::SHIFT),
            );
            MouseOutcome::Handled
        }
        MouseEventKind::ScrollDown => {
            app.scroll_by_wheel_with_shift(
                false,
                event.modifiers.contains(KeyModifiers::SHIFT),
            );
            MouseOutcome::Handled
        }
        MouseEventKind::Down(MouseButton::Left) => {
            let layout = compute_layout(area, app);
            let transcript = layout.transcript;
            if transcript.width == 0 || transcript.height == 0 {
                return MouseOutcome::Ignored;
            }
            let inside = event.column >= transcript.x
                && event.column < transcript.x + transcript.width
                && event.row >= transcript.y
                && event.row < transcript.y + transcript.height;
            if !inside {
                app.clear_selection();
                return MouseOutcome::Ignored;
            }
            let overlays = overlay_lines(app, transcript.width as usize);
            if let Some(rect) = overlay_rect(transcript, overlays.len()) {
                if event.row >= rect.y && event.row < rect.y + rect.height {
                    app.clear_selection();
                    return MouseOutcome::Ignored;
                }
            }
            let rendered = render_transcript_lines(app.transcript(), transcript.width as usize);
            let height = transcript.height as usize;
            let (start, end) =
                transcript_viewport(rendered.len(), height, app.scroll_from_bottom());
            let Some(point) = selection_point(
                transcript,
                rendered.len(),
                start,
                end,
                event.column,
                event.row,
                false,
            ) else {
                return MouseOutcome::Ignored;
            };
            app.stop_selection_autoscroll();
            app.selection_mut().begin(point);
            MouseOutcome::Handled
        }
        MouseEventKind::Drag(MouseButton::Left) => {
            if app.selection().anchor().is_none() {
                return MouseOutcome::Ignored;
            }
            let layout = compute_layout(area, app);
            let transcript = layout.transcript;
            if transcript.width == 0 || transcript.height == 0 {
                return MouseOutcome::Ignored;
            }
            let rendered = render_transcript_lines(app.transcript(), transcript.width as usize);
            let height = transcript.height as usize;
            let (start, end) =
                transcript_viewport(rendered.len(), height, app.scroll_from_bottom());
            if end <= start {
                return MouseOutcome::Ignored;
            }
            let col = event.column.saturating_sub(transcript.x) as usize;
            let bottom_row = transcript.y + transcript.height.saturating_sub(1);
            if event.row <= transcript.y {
                // On/above the top row: keep scrolling up and extend the
                // selection into the lines that scroll in.
                app.start_selection_autoscroll(true, col);
                app.selection_mut().drag_to(SelectionPoint::new(start, col));
            } else if event.row >= bottom_row {
                app.start_selection_autoscroll(false, col);
                app.selection_mut().drag_to(SelectionPoint::new(end - 1, col));
            } else {
                app.stop_selection_autoscroll();
                let Some(point) = selection_point(
                    transcript,
                    rendered.len(),
                    start,
                    end,
                    event.column,
                    event.row,
                    false,
                ) else {
                    return MouseOutcome::Ignored;
                };
                app.selection_mut().drag_to(point);
            }
            MouseOutcome::Handled
        }
        MouseEventKind::Up(MouseButton::Left) => {
            app.stop_selection_autoscroll();
            if app.selection().anchor().is_none() {
                return MouseOutcome::Ignored;
            }
            let layout = compute_layout(area, app);
            let transcript = layout.transcript;
            if transcript.width == 0 || transcript.height == 0 {
                app.clear_selection();
                return MouseOutcome::Ignored;
            }
            let rendered = render_transcript_lines(app.transcript(), transcript.width as usize);
            if app.selection().has_range() {
                let text = app.selection().extract(&rendered);
                app.flash("Copied!");
                return MouseOutcome::Copy(text);
            }
            // No drag: a plain click toggles the block under the pointer.
            let height = transcript.height as usize;
            let (start, end) =
                transcript_viewport(rendered.len(), height, app.scroll_from_bottom());
            let point = selection_point(
                transcript,
                rendered.len(),
                start,
                end,
                event.column,
                event.row,
                false,
            );
            app.clear_selection();
            let Some(point) = point else {
                return MouseOutcome::Ignored;
            };
            if point.line >= end {
                return MouseOutcome::Ignored;
            }
            let Some(target) = rendered.get(point.line).and_then(|line| line.target) else {
                return MouseOutcome::Ignored;
            };
            if app.transcript_mut().toggle_at(target) {
                MouseOutcome::Handled
            } else {
                MouseOutcome::Ignored
            }
        }
        _ => MouseOutcome::Ignored,
    }
}

/// Render the whole chat screen into `area`.
pub fn render_app(frame: &mut Frame, area: Rect, app: &ChatApp) {
    let loader = app.loader_text();
    let overlays = overlay_lines(app, area.width as usize);
    let composer_rows = wrap_composer_lines(app.composer().lines(), area.width as usize);
    let composer_height = composer_rows.len().max(1);
    let status_rows = status_lines(app, area.width as usize);
    let layout = layout_areas(
        area,
        loader.is_some() as u16,
        composer_height as u16,
        status_rows.len() as u16,
    );
    let header_area = layout.header;
    let transcript_area = layout.transcript;
    let loader_area = layout.loader;
    let composer_area = layout.composer;
    let status_area = layout.status;

    // Header: muted context (port of `renderHeader`).
    draw_styled_line(
        frame,
        header_area,
        vec![Span::styled(
            app.header_text(),
            Style::default().fg(MUTED),
        )],
    );

    // Transcript (scrolled from the bottom)
    let width = transcript_area.width as usize;
    let height = transcript_area.height as usize;
    let rendered = render_transcript_lines(app.transcript(), width);
    app.set_transcript_geometry(rendered.len(), height);
    let (start, end) = transcript_viewport(rendered.len(), height, app.scroll_from_bottom());
    let visible: &[RenderedLine] = &rendered[start..end];
    draw_transcript_lines(frame, transcript_area, visible, start, app);

    // Loader: cyan spinner, muted phase (port of the pi-tui Loader colours).
    if let Some(loader) = loader {
        draw_styled_line(
            frame,
            loader_area,
            vec![
                Span::raw(" "),
                Span::styled(
                    app.loader_frame().to_string(),
                    Style::default().fg(Color::Cyan),
                ),
                Span::raw(" "),
                Span::styled(loader.clone(), Style::default().fg(MUTED)),
            ],
        );
    }

    // Modals (permission / searchable choice / completion menu) float over
    // the bottom of the transcript instead of taking layout space.
    if let Some(rect) = overlay_rect(transcript_area, overlays.len()) {
        let skip = overlays.len() - rect.height as usize;
        clear_rect(frame, rect);
        draw_lines(frame, rect, &overlays[skip..]);
    }

    // Composer top border (cyan, like the original Editor borderColor)
    draw_colored_lines(
        frame,
        layout.sep_above_composer,
        &[separator_text(layout.sep_above_composer.width)],
        HINT_ACCENT,
    );

    // Composer — an empty input during a turn shows the key hints as a dim
    // placeholder after the cursor cell (like the original HintEditor).
    let composer_text: Vec<String> = composer_rows.iter().map(|row| row.text.clone()).collect();
    let hint = app.composer_hint();
    if !hint.is_empty() && app.composer().is_empty() {
        let room = composer_area.width.saturating_sub(1) as usize;
        let placeholder = format!(" {}", truncate_to_width(hint, room, "…"));
        draw_dim_lines(frame, composer_area, &[placeholder]);
    } else {
        draw_lines(frame, composer_area, &composer_text);
    }

    // Composer bottom border (cyan, like the original Editor borderColor)
    draw_colored_lines(
        frame,
        layout.sep_below_composer,
        &[separator_text(layout.sep_below_composer.width)],
        HINT_ACCENT,
    );

    // Status line: muted (port of `renderStatus`), wrapped on narrow widths.
    draw_colored_lines(frame, status_area, &status_rows, MUTED);

    // Cursor inside the composer (mapped through the word wrap)
    let (cursor_line, cursor_col) = app.composer().cursor();
    let (visual_row, display_col) = visual_cursor(&composer_rows, cursor_line, cursor_col);
    if (visual_row as u16) < composer_area.height {
        let x = composer_area.x + display_col as u16;
        let x = x.min(composer_area.x + composer_area.width.saturating_sub(1));
        let y = composer_area.y + visual_row as u16;
        frame.set_cursor_position((x, y));
    }

    // Transient flash at the top-right corner (e.g. "Copied!")
    draw_flash(frame, area, app);
}
