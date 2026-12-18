//! Coloured markdown rendering of model answers, thought bodies and tool
//! output (port of the pi-tui `Markdown` component + the original themes from
//! `chat-context.ts`, `thought.ts` and `tool-call-block.ts`).

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use rossii::acp::block_mode::BlockMode;
use rossii::tui::app::ChatApp;
use rossii::tui::markdown::{self, MdColor, MdSpan, MdStyle, MdTheme, StyledLine};
use rossii::tui::widget::render_app;
use serde_json::json;
use unicode_width::UnicodeWidthStr;

fn style_of(line: &StyledLine, needle: &str) -> MdStyle {
    let index = line
        .text
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} not in {:?}", line.text));
    let start = UnicodeWidthStr::width(&line.text[..index]);
    let end = start + UnicodeWidthStr::width(needle);
    let span = line
        .spans
        .iter()
        .find(|span| span.start <= start && span.end >= end)
        .unwrap_or_else(|| {
            panic!(
                "no span covers {needle:?} in {:?} ({:?})",
                line.text, line.spans
            )
        });
    span.style
}

fn has_span(line: &StyledLine, needle: &str) -> bool {
    let index = line.text.find(needle).unwrap();
    let start = UnicodeWidthStr::width(&line.text[..index]);
    line.spans
        .iter()
        .any(|span| span.start <= start && span.end > start)
}

fn texts(lines: &[StyledLine]) -> Vec<&str> {
    lines.iter().map(|line| line.text.as_str()).collect()
}

#[test]
fn headings_are_cyan_bold_h1_underlined_and_h3_keeps_its_prefix() {
    let lines = markdown::render("# Title\n\n## Sub\n\n### Deep", 40, MdTheme::Answer);
    assert_eq!(texts(&lines), ["Title", "", "Sub", "", "### Deep"]);

    let h1 = style_of(&lines[0], "Title");
    assert_eq!(h1.color, Some(MdColor::Cyan));
    assert!(h1.bold);
    assert!(h1.underline, "H1 is underlined");

    let h2 = style_of(&lines[2], "Sub");
    assert_eq!(h2.color, Some(MdColor::Cyan));
    assert!(h2.bold);
    assert!(!h2.underline, "H2 is not underlined");

    let h3 = style_of(&lines[4], "### Deep");
    assert_eq!(h3.color, Some(MdColor::Cyan));
    assert!(h3.bold);
    assert!(!h3.underline);
}

#[test]
fn inline_styles_follow_the_original_markdown_theme() {
    let source = "**bold** *it* ~~del~~ `code` [link](https://x.test)";
    let lines = markdown::render(source, 80, MdTheme::Answer);
    assert_eq!(texts(&lines), ["bold it del code link (https://x.test)"]);

    let bold = style_of(&lines[0], "bold");
    assert!(bold.bold && !bold.italic);
    let italic = style_of(&lines[0], "it");
    assert!(italic.italic && !italic.bold);
    let strike = style_of(&lines[0], "del");
    assert!(strike.strike);
    let code = style_of(&lines[0], "code");
    assert_eq!(code.color, Some(MdColor::Yellow));
    let link = style_of(&lines[0], "link");
    assert_eq!(link.color, Some(MdColor::Blue));
    assert!(link.underline);
    let url = style_of(&lines[0], "(https://x.test)");
    assert_eq!(url.color, Some(MdColor::Blue));
    assert!(url.dim, "link URL is dim blue");
}

#[test]
fn link_text_equal_to_href_does_not_append_the_url() {
    let lines = markdown::render("[https://x.test](https://x.test)", 80, MdTheme::Answer);
    assert_eq!(texts(&lines), ["https://x.test"]);
    let style = style_of(&lines[0], "https://x.test");
    assert_eq!(style.color, Some(MdColor::Blue));
    assert!(style.underline);
}

#[test]
fn thought_and_tool_theme_ticks_everything_without_blue_links() {
    let lines = markdown::render("## Head\n\n**b** `c` [l](u)", 80, MdTheme::Tinted);

    let head = style_of(&lines[0], "Head");
    assert!(head.bold);
    assert_eq!(head.color, None, "tinted heading keeps the body tint");
    assert!(!head.underline);

    let bold = style_of(&lines[2], "b");
    assert!(bold.bold);
    assert_eq!(bold.color, None);

    let code = style_of(&lines[2], "c");
    assert_eq!(code.color, Some(MdColor::Yellow));

    let link = style_of(&lines[2], "l");
    assert_eq!(link.color, None, "no blue in tinted theme");
    assert!(link.underline);
    let url = style_of(&lines[2], "(u)");
    assert_eq!(url.color, None);
    assert!(url.underline);
    assert!(!url.dim);
}

#[test]
fn fenced_code_block_has_dim_borders_and_indented_plain_body() {
    let source = "```rust\nlet x = 1;\n```";
    let lines = markdown::render(source, 40, MdTheme::Answer);
    assert_eq!(texts(&lines), ["```rust", "  let x = 1;", "```"]);
    assert!(style_of(&lines[0], "```rust").dim);
    assert!(
        !has_span(&lines[1], "let x = 1;"),
        "code block body is plain"
    );
    assert!(style_of(&lines[2], "```").dim);

    let tinted = markdown::render(source, 40, MdTheme::Tinted);
    assert_eq!(texts(&tinted), ["```rust", "  let x = 1;", "```"]);
    assert!(
        !has_span(&tinted[0], "```rust"),
        "tinted borders use the body tint"
    );
}

#[test]
fn blockquote_has_dim_border_and_italic_text() {
    let lines = markdown::render("> quoted *text*\n\nnext", 40, MdTheme::Answer);
    assert_eq!(texts(&lines), ["│ quoted text", "", "next"]);
    assert!(style_of(&lines[0], "│ ").dim);
    assert!(style_of(&lines[0], "quoted").italic);
    assert!(style_of(&lines[0], "text").italic);
}

#[test]
fn horizontal_rule_is_dim_and_fits_the_width() {
    let lines = markdown::render("---", 20, MdTheme::Answer);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].text, "─".repeat(20));
    assert!(lines[0].spans.iter().all(|span| span.style.dim));

    let wide = markdown::render("---", 120, MdTheme::Answer);
    assert_eq!(wide[0].text, "─".repeat(80));
}

#[test]
fn lists_have_cyan_bullets_and_hanging_indent() {
    let lines = markdown::render("- one\n- alpha beta gamma", 12, MdTheme::Answer);
    assert_eq!(texts(&lines), ["- one", "- alpha beta", "  gamma"]);
    assert_eq!(style_of(&lines[0], "- ").color, Some(MdColor::Cyan));
    assert_eq!(style_of(&lines[1], "- ").color, Some(MdColor::Cyan));
    assert!(
        !has_span(&lines[2], "  "),
        "continuation prefix is unstyled"
    );

    let ordered = markdown::render("1. one\n2. two", 20, MdTheme::Answer);
    assert_eq!(texts(&ordered), ["1. one", "2. two"]);
    assert_eq!(style_of(&ordered[0], "1. ").color, Some(MdColor::Cyan));
}

#[test]
fn nested_lists_are_indented_by_four_spaces_per_depth() {
    let lines = markdown::render("- one\n  - nested\n- two", 40, MdTheme::Answer);
    assert_eq!(texts(&lines), ["- one", "    - nested", "- two"]);
}

#[test]
fn tables_render_as_box_drawing_with_bold_header() {
    let source = "| a | b |\n|---|---|\n| 1 | 2 |";
    let lines = markdown::render(source, 40, MdTheme::Answer);
    assert_eq!(
        texts(&lines),
        [
            "┌───┬───┐",
            "│ a │ b │",
            "├───┼───┤",
            "│ 1 │ 2 │",
            "└───┴───┘"
        ]
    );
    assert!(style_of(&lines[1], "a").bold);
    assert!(!has_span(&lines[3], "1"));
}

#[test]
fn paragraphs_are_separated_by_a_single_blank_line() {
    assert_eq!(
        texts(&markdown::render("one\n\ntwo", 40, MdTheme::Answer)),
        ["one", "", "two"]
    );
    assert_eq!(
        texts(&markdown::render("para\n- a\n- b", 40, MdTheme::Answer)),
        ["para", "- a", "- b"]
    );
    assert_eq!(
        texts(&markdown::render("- a\n- b\n\nafter", 40, MdTheme::Answer)),
        ["- a", "- b", "", "after"]
    );
}

#[test]
fn bold_italic_and_code_inside_strong_combine() {
    let lines = markdown::render("***both*** and **bold `code`**", 60, MdTheme::Answer);
    assert_eq!(texts(&lines), ["both and bold code"]);
    let both = style_of(&lines[0], "both");
    assert!(both.bold && both.italic);
    let code = style_of(&lines[0], "code");
    assert_eq!(code.color, Some(MdColor::Yellow));
    assert!(code.bold);
}

#[test]
fn styled_lines_keep_rust_out_of_spans() {
    let lines = markdown::render("plain", 20, MdTheme::Answer);
    assert_eq!(lines[0].text, "plain");
    assert!(lines[0].spans.is_empty());
    let span = MdSpan {
        start: 0,
        end: 5,
        style: MdStyle::default(),
    };
    assert_eq!(span.end, 5);
}

// ─── Widget integration ─────────────────────────────────────────────────────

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
fn widget_paints_answer_markdown_colours() {
    use ratatui::style::{Color, Modifier};

    let mut app = ChatApp::new(BlockMode::Closed);
    app.set_provider_model("openai", "gpt-5");
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_message_chunk",
            "messageId": "m1",
            "content": {"type": "text", "text": "## Head\n\n`code` and **bold**"}
        }}));
    let buf = buffer_of(&app, 80, 12);

    let (x, y) = find_cell(&buf, "Head");
    assert_eq!(buf[(x, y)].fg, Color::Cyan, "heading is cyan");
    assert!(buf[(x, y)].modifier.contains(Modifier::BOLD));
    let (x, y) = find_cell(&buf, "code");
    assert_eq!(buf[(x, y)].fg, Color::Yellow, "inline code is yellow");
    let (x, y) = find_cell(&buf, "bold");
    assert!(buf[(x, y)].modifier.contains(Modifier::BOLD));
    assert_eq!(
        buf[(x, y)].fg,
        Color::Reset,
        "bold text stays default colour"
    );
}

#[test]
fn widget_paints_thought_markdown_on_the_tint() {
    use ratatui::style::{Color, Modifier};

    let mut app = ChatApp::new(BlockMode::Live);
    app.set_provider_model("openai", "gpt-5");
    app.transcript_mut()
        .handle_session_update(&json!({"update": {
            "sessionUpdate": "agent_thought_chunk",
            "content": {"type": "text", "text": "**bold** and `code` and [site](u)"}
        }}));
    let buf = buffer_of(&app, 80, 14);

    let (x, y) = find_cell(&buf, "bold");
    assert_eq!(
        buf[(x, y)].fg,
        Color::Indexed(248),
        "thought body keeps the tint"
    );
    assert!(buf[(x, y)].modifier.contains(Modifier::BOLD));
    let (x, y) = find_cell(&buf, "code");
    assert_eq!(buf[(x, y)].fg, Color::Yellow);
    let (x, y) = find_cell(&buf, "site");
    assert_eq!(
        buf[(x, y)].fg,
        Color::Indexed(248),
        "link has no blue in thoughts"
    );
    assert!(buf[(x, y)].modifier.contains(Modifier::UNDERLINED));
}

#[test]
fn rich_markdown_respects_every_width_and_span_bounds() {
    let source = "# Title\n\npara with **bold** and `code` and [link](https://example.test) and ~~gone~~\n\n> quoted line that wraps\n> second line\n\n- item one\n- item two with **bold**\n  - nested\n\n```rust\nfn main() { println!(\"hi\"); }\n```\n\n| name | value |\n|------|-------|\n| a | some longer cell |\n\n---";
    for theme in [MdTheme::Answer, MdTheme::Tinted] {
        for width in [1usize, 2, 3, 5, 8, 12, 20, 40, 80] {
            for line in markdown::render(source, width, theme) {
                assert!(
                    UnicodeWidthStr::width(line.text.as_str()) <= width,
                    "width {width} overflow: {:?}",
                    line.text
                );
                for span in &line.spans {
                    assert!(span.start < span.end, "empty span in {:?}", line.text);
                    assert!(
                        span.end <= UnicodeWidthStr::width(line.text.as_str()),
                        "span out of bounds in {:?}",
                        line.text
                    );
                }
            }
        }
    }
}
