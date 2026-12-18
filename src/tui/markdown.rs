//! Styled markdown rendering of model output (port of the pi-tui `Markdown`
//! component with the original answer / thought / tool themes).
//!
//! The renderer returns plain text lines plus display-cell style spans; the
//! ratatui layer (`tui::widget`) maps `MdStyle` onto terminal styles and adds
//! the active selection on top.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{LazyLock, Mutex};

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Original themes: the chat answer theme (`markdownTheme`) and the light-gray
/// tinted theme shared by thought bodies and tool output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdTheme {
    Answer,
    Tinted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdColor {
    Cyan,
    Blue,
    Yellow,
}

/// Semantic style of a character run. Colours are resolved by the widget
/// (`Cyan`/`Blue`/`Yellow`/`dim`); tinted-theme lines keep the `LineKind` body
/// colour whenever `color` is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MdStyle {
    pub color: Option<MdColor>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub dim: bool,
    pub strike: bool,
}

impl MdStyle {
    /// Overlay `inner` on top of `self`: inner colour wins, modifiers add up.
    fn merge(self, inner: MdStyle) -> MdStyle {
        MdStyle {
            color: inner.color.or(self.color),
            bold: self.bold || inner.bold,
            italic: self.italic || inner.italic,
            underline: self.underline || inner.underline,
            dim: self.dim || inner.dim,
            strike: self.strike || inner.strike,
        }
    }
}

/// Style range in display cells (start inclusive, end exclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MdSpan {
    pub start: usize,
    pub end: usize,
    pub style: MdStyle,
}

/// One rendered line: plain text plus non-overlapping style spans.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StyledLine {
    pub text: String,
    pub spans: Vec<MdSpan>,
}

impl StyledLine {
    fn width(&self) -> usize {
        UnicodeWidthStr::width(self.text.as_str())
    }

    fn push(&mut self, text: &str, style: MdStyle) {
        if text.is_empty() {
            return;
        }
        let start = self.width();
        self.text.push_str(text);
        if style == MdStyle::default() {
            return;
        }
        let end = start + UnicodeWidthStr::width(text);
        if let Some(last) = self.spans.last_mut() {
            if last.end == start && last.style == style {
                last.end = end;
                return;
            }
        }
        self.spans.push(MdSpan { start, end, style });
    }

    fn push_char(&mut self, ch: char, style: MdStyle) {
        let start = self.width();
        self.text.push(ch);
        let width = char_width(ch);
        if style == MdStyle::default() || width == 0 {
            return;
        }
        if let Some(last) = self.spans.last_mut() {
            if last.end == start && last.style == style {
                last.end = start + width;
                return;
            }
        }
        self.spans.push(MdSpan {
            start,
            end: start + width,
            style,
        });
    }

    fn append(&mut self, other: StyledLine) {
        let offset = self.width();
        self.text.push_str(&other.text);
        for mut span in other.spans {
            span.start += offset;
            span.end += offset;
            if let Some(last) = self.spans.last_mut() {
                if last.end == span.start && last.style == span.style {
                    last.end = span.end;
                    continue;
                }
            }
            self.spans.push(span);
        }
    }
}

// ─── Theme ──────────────────────────────────────────────────────────────────

impl MdTheme {
    fn heading(self, level: u8) -> MdStyle {
        match self {
            MdTheme::Answer => MdStyle {
                color: Some(MdColor::Cyan),
                bold: true,
                underline: level == 1,
                ..Default::default()
            },
            MdTheme::Tinted => MdStyle {
                bold: true,
                underline: level == 1,
                ..Default::default()
            },
        }
    }

    /// `theme.link(theme.underline(text))`.
    fn link(self) -> MdStyle {
        match self {
            MdTheme::Answer => MdStyle {
                color: Some(MdColor::Blue),
                underline: true,
                ..Default::default()
            },
            MdTheme::Tinted => MdStyle {
                underline: true,
                ..Default::default()
            },
        }
    }

    fn link_url(self) -> MdStyle {
        match self {
            MdTheme::Answer => MdStyle {
                color: Some(MdColor::Blue),
                dim: true,
                ..Default::default()
            },
            MdTheme::Tinted => MdStyle {
                underline: true,
                ..Default::default()
            },
        }
    }

    fn border(self) -> MdStyle {
        match self {
            MdTheme::Answer => MdStyle {
                dim: true,
                ..Default::default()
            },
            MdTheme::Tinted => MdStyle::default(),
        }
    }

    fn bullet() -> MdStyle {
        MdStyle {
            color: Some(MdColor::Cyan),
            ..Default::default()
        }
    }

    fn quote_text() -> MdStyle {
        MdStyle {
            italic: true,
            ..Default::default()
        }
    }
}

// ─── Styled characters & wrapping ───────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
struct SChar {
    ch: char,
    style: MdStyle,
}

fn char_width(ch: char) -> usize {
    UnicodeWidthChar::width(ch).unwrap_or(0)
}

fn chars_width(chars: &[SChar]) -> usize {
    chars.iter().map(|sc| char_width(sc.ch)).sum()
}

fn line_from_chars(chars: &[SChar]) -> StyledLine {
    line_from_chars_with(chars, MdStyle::default(), 0)
}

fn line_from_chars_with(chars: &[SChar], extra: MdStyle, pad_to: usize) -> StyledLine {
    let mut line = StyledLine::default();
    for sc in chars {
        line.push_char(sc.ch, extra.merge(sc.style));
    }
    let used = line.width();
    if pad_to > used {
        line.push(&" ".repeat(pad_to - used), extra);
    }
    line
}

fn plain_chars(text: &str) -> Vec<SChar> {
    text.chars()
        .map(|ch| SChar {
            ch,
            style: MdStyle::default(),
        })
        .collect()
}

/// Word-wrap styled characters to `width` display cells, preserving whitespace
/// runs (like pi-tui's `wrapTextWithAnsi`) and hard-breaking `\n`.
fn wrap_chars(chars: &[SChar], width: usize) -> Vec<Vec<SChar>> {
    if width == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start = 0;
    for i in 0..chars.len() {
        if chars[i].ch == '\n' {
            wrap_line(&chars[start..i], width, &mut out);
            start = i + 1;
        }
    }
    wrap_line(&chars[start..], width, &mut out);
    out
}

fn trim_schars(chars: &mut Vec<SChar>) {
    while let Some(last) = chars.last() {
        if last.ch.is_whitespace() {
            chars.pop();
        } else {
            break;
        }
    }
}

fn split_tokens(chars: &[SChar]) -> Vec<(bool, &[SChar])> {
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let is_ws = chars[i].ch.is_whitespace();
        let start = i;
        while i < chars.len() && chars[i].ch.is_whitespace() == is_ws {
            i += 1;
        }
        tokens.push((is_ws, &chars[start..i]));
    }
    tokens
}

fn wrap_line(line: &[SChar], width: usize, out: &mut Vec<Vec<SChar>>) {
    if line.is_empty() {
        out.push(Vec::new());
        return;
    }
    let mut current: Vec<SChar> = Vec::new();
    let mut current_width = 0usize;
    let mut produced_word = false;
    for (is_ws, token) in split_tokens(line) {
        let token_width = chars_width(token);
        if token_width > width {
            if !current.is_empty() {
                trim_schars(&mut current);
                out.push(std::mem::take(&mut current));
                current_width = 0;
            }
            let mut chunk: Vec<SChar> = Vec::new();
            let mut chunk_width = 0usize;
            for sc in token {
                let w = char_width(sc.ch);
                if chunk_width + w > width && !chunk.is_empty() {
                    out.push(std::mem::take(&mut chunk));
                    chunk_width = 0;
                }
                chunk.push(*sc);
                chunk_width += w;
            }
            if is_ws {
                continue;
            }
            current = chunk;
            current_width = chunk_width;
            produced_word = true;
            continue;
        }
        if current_width + token_width > width && current_width > 0 {
            trim_schars(&mut current);
            out.push(std::mem::take(&mut current));
            current_width = 0;
            if is_ws {
                continue;
            }
        }
        current.extend_from_slice(token);
        current_width += token_width;
        if !is_ws {
            produced_word = true;
        }
    }
    if !current.is_empty() {
        out.push(current);
    } else if !produced_word && out.is_empty() {
        out.push(Vec::new());
    }
}

fn wrap_styled(chars: &[SChar], width: usize) -> Vec<StyledLine> {
    wrap_chars(chars, width)
        .iter()
        .map(|line| line_from_chars(line))
        .collect()
}

fn prepend_line(prefix: StyledLine, line: StyledLine) -> StyledLine {
    let mut out = prefix;
    out.append(line);
    out
}

fn map_line_styles(line: &StyledLine, map: impl Fn(MdStyle) -> MdStyle) -> StyledLine {
    let mut out = StyledLine::default();
    let mut cell = 0usize;
    for ch in line.text.chars() {
        let width = char_width(ch);
        let mut style = MdStyle::default();
        if let Some(span) = line
            .spans
            .iter()
            .find(|span| span.start <= cell && cell < span.end)
        {
            style = span.style;
        }
        out.push_char(ch, map(style));
        cell += width;
    }
    out
}

// ─── Inline parsing ─────────────────────────────────────────────────────────

fn is_escapable(ch: char) -> bool {
    ch.is_ascii_punctuation()
}

fn count_run(chars: &[char], start: usize, ch: char) -> usize {
    let mut end = start;
    while end < chars.len() && chars[end] == ch {
        end += 1;
    }
    end - start
}

fn find_backtick_close(chars: &[char], from: usize, run: usize) -> Option<usize> {
    let mut i = from;
    while i < chars.len() {
        if chars[i] == '`' {
            let length = count_run(chars, i, '`');
            if length == run {
                return Some(i);
            }
            i += length;
        } else {
            i += 1;
        }
    }
    None
}

/// Find the closing delimiter for an emphasis run of `len` copies of `ch`.
fn find_emphasis_close(chars: &[char], from: usize, ch: char, len: usize) -> Option<usize> {
    let mut fallback = None;
    let mut i = from;
    while i < chars.len() {
        if chars[i] == '\\' {
            i += 2;
            continue;
        }
        if chars[i] == ch {
            let run = count_run(chars, i, ch);
            if i > from && !chars[i - 1].is_whitespace() {
                let boundary_ok =
                    ch != '_' || i + run >= chars.len() || !chars[i + run].is_alphanumeric();
                if boundary_ok {
                    if run == len {
                        return Some(i);
                    }
                    if run > len && fallback.is_none() {
                        fallback = Some(i);
                    }
                }
            }
            i += run;
        } else {
            i += 1;
        }
    }
    fallback
}

fn parse_inline(src: &str, theme: MdTheme, text_style: MdStyle, wrap: MdStyle) -> Vec<SChar> {
    let chars: Vec<char> = src.chars().collect();
    parse_inline_chars(&chars, theme, text_style, wrap)
}

fn push_str_chars(out: &mut Vec<SChar>, text: &str, style: MdStyle) {
    for ch in text.chars() {
        out.push(SChar { ch, style });
    }
}

fn parse_inline_chars(
    chars: &[char],
    theme: MdTheme,
    text_style: MdStyle,
    wrap: MdStyle,
) -> Vec<SChar> {
    let mut out = Vec::new();
    let plain = wrap.merge(text_style);
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '\\' => {
                if i + 1 < chars.len() && is_escapable(chars[i + 1]) {
                    out.push(SChar {
                        ch: chars[i + 1],
                        style: plain,
                    });
                    i += 2;
                } else {
                    out.push(SChar {
                        ch: '\\',
                        style: plain,
                    });
                    i += 1;
                }
            }
            '`' => {
                let run = count_run(chars, i, '`');
                if let Some(end) = find_backtick_close(chars, i + run, run) {
                    let mut content: String = chars[i + run..end].iter().collect();
                    if content.starts_with(' ')
                        && content.ends_with(' ')
                        && content.trim().chars().any(|c| c != ' ')
                        && content.len() >= 2
                    {
                        content = content[1..content.len() - 1].to_string();
                    }
                    let style = MdStyle {
                        color: Some(MdColor::Yellow),
                        ..wrap
                    };
                    push_str_chars(&mut out, &content, style);
                    i = end + run;
                } else {
                    for _ in 0..run {
                        out.push(SChar {
                            ch: '`',
                            style: plain,
                        });
                    }
                    i += run;
                }
            }
            '*' | '_' => {
                let run = count_run(chars, i, ch);
                let boundary_ok = ch != '_'
                    || i == 0
                    || (!chars[i - 1].is_alphanumeric() && !chars[i - 1].is_whitespace());
                let opens = boundary_ok && i + run < chars.len() && !chars[i + run].is_whitespace();
                let mut matched = None;
                if opens {
                    let max_take = run.min(3);
                    for take in (1..=max_take).rev() {
                        let close_len = if take == 3 {
                            3
                        } else if take == 2 {
                            2
                        } else {
                            1
                        };
                        if take == 2 && run < 2 {
                            continue;
                        }
                        if let Some(close) = find_emphasis_close(chars, i + take, ch, close_len) {
                            matched = Some((take, close));
                            break;
                        }
                    }
                }
                if let Some((take, close)) = matched {
                    let mut inner_wrap = wrap;
                    if take >= 2 {
                        inner_wrap.bold = true;
                    }
                    if take == 1 || take == 3 {
                        inner_wrap.italic = true;
                    }
                    let mut inner =
                        parse_inline_chars(&chars[i + take..close], theme, text_style, inner_wrap);
                    out.append(&mut inner);
                    i = close + take;
                } else {
                    for _ in 0..run {
                        out.push(SChar { ch, style: plain });
                    }
                    i += run;
                }
            }
            '~' if count_run(chars, i, '~') >= 2 => {
                let run = count_run(chars, i, '~');
                let take = 2usize.min(run);
                if i + take < chars.len() && !chars[i + take].is_whitespace() {
                    let mut close_at = None;
                    let mut j = i + take;
                    while j < chars.len() {
                        if chars[j] == '~' && count_run(chars, j, '~') >= 2 {
                            if !chars[j - 1].is_whitespace() {
                                close_at = Some(j);
                            }
                            break;
                        }
                        j += 1;
                    }
                    if let Some(close) = close_at {
                        let mut inner_wrap = wrap;
                        inner_wrap.strike = true;
                        let mut inner = parse_inline_chars(
                            &chars[i + take..close],
                            theme,
                            text_style,
                            inner_wrap,
                        );
                        out.append(&mut inner);
                        i = close + 2;
                        continue;
                    }
                }
                for _ in 0..run {
                    out.push(SChar {
                        ch: '~',
                        style: plain,
                    });
                }
                i += run;
            }
            '!' if i + 1 < chars.len() && chars[i + 1] == '[' => {
                if let Some((text_start, text_end, next)) = parse_link_parts(chars, i + 1) {
                    out.extend(parse_inline_chars(
                        &chars[text_start..text_end],
                        theme,
                        text_style,
                        wrap,
                    ));
                    i = next;
                } else {
                    out.push(SChar {
                        ch: '!',
                        style: plain,
                    });
                    i += 1;
                }
            }
            '[' => {
                if let Some((text_start, text_end, next)) = parse_link_parts(chars, i) {
                    let after_bracket = next;
                    // next points past `)` when a destination exists.
                    let inner_raw: String = chars[text_start..text_end].iter().collect();
                    let href = link_destination(chars, i).unwrap_or_default();
                    let mut link_wrap = wrap;
                    link_wrap = link_wrap.merge(theme.link());
                    let mut inner = parse_inline_chars(
                        &chars[text_start..text_end],
                        theme,
                        text_style,
                        link_wrap,
                    );
                    out.append(&mut inner);
                    let href_for_comparison = href
                        .strip_prefix("mailto:")
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| href.clone());
                    if inner_raw.trim() != href && inner_raw.trim() != href_for_comparison {
                        push_str_chars(&mut out, &format!(" ({href})"), theme.link_url());
                    } else if href.is_empty() {
                        // Plain `[text]` without destination: no URL suffix.
                    }
                    i = after_bracket;
                } else {
                    out.push(SChar {
                        ch: '[',
                        style: plain,
                    });
                    i += 1;
                }
            }
            '<' => {
                if let Some(close) = chars[i + 1..].iter().position(|c| *c == '>') {
                    let close = i + 1 + close;
                    let inner: String = chars[i + 1..close].iter().collect();
                    if is_autolink(&inner) {
                        let display = inner.strip_prefix("mailto:").unwrap_or(&inner);
                        push_str_chars(&mut out, display, wrap.merge(theme.link()));
                        i = close + 1;
                    } else {
                        out.push(SChar {
                            ch: '<',
                            style: plain,
                        });
                        i += 1;
                    }
                } else {
                    out.push(SChar {
                        ch: '<',
                        style: plain,
                    });
                    i += 1;
                }
            }
            'h' if starts_with_url(chars, i) => {
                let mut end = i;
                while end < chars.len() && !chars[end].is_whitespace() {
                    end += 1;
                }
                let mut url: String = chars[i..end].iter().collect();
                while url
                    .chars()
                    .last()
                    .map(|c| ".,;:!?)]}".contains(c))
                    .unwrap_or(false)
                {
                    url.pop();
                }
                push_str_chars(&mut out, &url, wrap.merge(theme.link()));
                i += url.chars().count();
            }
            '\n' => {
                out.push(SChar {
                    ch: '\n',
                    style: plain,
                });
                i += 1;
            }
            _ => {
                out.push(SChar { ch, style: plain });
                i += 1;
            }
        }
    }
    out
}

fn is_autolink(inner: &str) -> bool {
    inner.starts_with("http://") || inner.starts_with("https://") || inner.starts_with("mailto:")
}

fn starts_with_url(chars: &[char], i: usize) -> bool {
    let rest: String = chars[i..].iter().take(8).collect();
    rest.starts_with("http://") || rest.starts_with("https://")
}

/// Return `(text_start, text_end, next_index)` for a `[text](href)` link whose
/// `[` is at `open`. `next_index` points past the closing `)`.
fn parse_link_parts(chars: &[char], open: usize) -> Option<(usize, usize, usize)> {
    if chars.get(open) != Some(&'[') {
        return None;
    }
    let mut depth = 0usize;
    let mut close = None;
    let mut i = open;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '[' => {
                depth += 1;
                i += 1;
            }
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    close = Some(i);
                    break;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    let close = close?;
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let mut parens = 0usize;
    let mut end = None;
    let mut j = close + 1;
    while j < chars.len() {
        match chars[j] {
            '\\' => j += 2,
            '(' => {
                parens += 1;
                j += 1;
            }
            ')' => {
                parens = parens.saturating_sub(1);
                if parens == 0 {
                    end = Some(j);
                    break;
                }
                j += 1;
            }
            _ => j += 1,
        }
    }
    let end = end?;
    Some((open + 1, close, end + 1))
}

fn link_destination(chars: &[char], open: usize) -> Option<String> {
    let close = {
        let mut depth = 0usize;
        let mut close = None;
        let mut i = open;
        while i < chars.len() {
            match chars[i] {
                '\\' => i += 2,
                '[' => {
                    depth += 1;
                    i += 1;
                }
                ']' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        close = Some(i);
                        break;
                    }
                    i += 1;
                }
                _ => i += 1,
            }
        }
        close?
    };
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let mut depth = 0usize;
    let mut end = None;
    let mut i = close + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '(' => {
                depth += 1;
                i += 1;
            }
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    end = Some(i);
                    break;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    let end = end?;
    let raw: String = chars[close + 2..end].iter().collect();
    let raw = raw.trim();
    if raw.starts_with('<') {
        if let Some(gt) = raw.find('>') {
            return Some(raw[1..gt].to_string());
        }
    }
    Some(raw.split_whitespace().next().unwrap_or("").to_string())
}

// ─── Block parsing ──────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
enum Token {
    Space,
    Heading { level: u8, text: String },
    Paragraph(String),
    Code { lang: String, text: String },
    List(ListToken),
    Table(TableToken),
    Quote(Vec<Token>),
    Hr,
}

impl Token {
    fn kind(&self) -> &'static str {
        match self {
            Token::Space => "space",
            Token::Heading { .. } => "heading",
            Token::Paragraph(_) => "paragraph",
            Token::Code { .. } => "code",
            Token::List(_) => "list",
            Token::Table(_) => "table",
            Token::Quote(_) => "blockquote",
            Token::Hr => "hr",
        }
    }
}

#[derive(Debug, Clone)]
struct ListToken {
    ordered: bool,
    start: usize,
    loose: bool,
    items: Vec<ListItem>,
}

#[derive(Debug, Clone)]
struct ListItem {
    task: Option<bool>,
    tokens: Vec<Token>,
}

#[derive(Debug, Clone)]
struct TableToken {
    header: Vec<String>,
    rows: Vec<Vec<String>>,
    raw: String,
}

struct Marker {
    ordered: bool,
    number: usize,
    indent: usize,
    content_start: usize,
}

fn leading_spaces(line: &str) -> usize {
    line.chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

fn parse_marker(line: &str) -> Option<Marker> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    let indent = i;
    if i >= bytes.len() {
        return None;
    }
    let first = bytes[i];
    if matches!(first, b'-' | b'+' | b'*') {
        let after = i + 1;
        if after == bytes.len() {
            return Some(Marker {
                ordered: false,
                number: 1,
                indent,
                content_start: after,
            });
        }
        if bytes[after] == b' ' || bytes[after] == b'\t' {
            let mut c = after;
            while c < bytes.len() && (bytes[c] == b' ' || bytes[c] == b'\t') {
                c += 1;
            }
            return Some(Marker {
                ordered: false,
                number: 1,
                indent,
                content_start: c,
            });
        }
        return None;
    }
    if first.is_ascii_digit() {
        let mut j = i;
        let mut number = 0usize;
        while j < bytes.len() && bytes[j].is_ascii_digit() && j - i < 9 {
            number = number * 10 + (bytes[j] - b'0') as usize;
            j += 1;
        }
        if j > i && j < bytes.len() && (bytes[j] == b'.' || bytes[j] == b')') {
            let after = j + 1;
            if after == bytes.len() {
                return Some(Marker {
                    ordered: true,
                    number,
                    indent,
                    content_start: after,
                });
            }
            if bytes[after] == b' ' || bytes[after] == b'\t' {
                let mut c = after;
                while c < bytes.len() && (bytes[c] == b' ' || bytes[c] == b'\t') {
                    c += 1;
                }
                return Some(Marker {
                    ordered: true,
                    number,
                    indent,
                    content_start: c,
                });
            }
        }
    }
    None
}

fn fence_open(line: &str) -> Option<(char, usize, String)> {
    let trimmed = line.trim_start_matches(' ');
    let indent = line.len() - trimmed.len();
    if indent > 3 {
        return None;
    }
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let run = trimmed.chars().take_while(|c| *c == ch).count();
    if run < 3 {
        return None;
    }
    let info = trimmed[run..].trim().to_string();
    if ch == '`' && info.contains('`') {
        return None;
    }
    Some((ch, run, info))
}

fn is_fence_close(line: &str, ch: char, run: usize) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let count = trimmed.chars().take_while(|c| *c == ch).count();
    count >= run && trimmed.chars().all(|c| c == ch)
}

fn atx_heading(line: &str) -> Option<(u8, String)> {
    let trimmed = line.trim_start_matches(' ');
    let indent = line.len() - trimmed.len();
    if indent > 3 {
        return None;
    }
    let level = trimmed.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &trimmed[level..];
    if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let text = rest.trim();
    Some((level as u8, strip_closing_hashes(text)))
}

fn strip_closing_hashes(text: &str) -> String {
    let trimmed = text.trim_end();
    let without = trimmed.trim_end_matches('#');
    if without.is_empty() {
        return String::new();
    }
    if without.ends_with(char::is_whitespace) {
        without.trim_end().to_string()
    } else {
        trimmed.to_string()
    }
}

fn setext_level(line: &str) -> Option<u8> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().all(|c| c == '=') {
        Some(1)
    } else if trimmed.chars().all(|c| c == '-') {
        Some(2)
    } else {
        None
    }
}

fn is_hr(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.len() < 3 {
        return false;
    }
    let Some(first) = trimmed.chars().find(|c| !c.is_whitespace()) else {
        return false;
    };
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    let mut count = 0;
    for ch in trimmed.chars() {
        if ch == first {
            count += 1;
        } else if !ch.is_whitespace() {
            return false;
        }
    }
    count >= 3
}

fn is_quote_line(line: &str) -> bool {
    let trimmed = line.trim_start_matches(' ');
    let indent = line.len() - trimmed.len();
    indent <= 3 && trimmed.starts_with('>')
}

fn strip_quote_marker(line: &str) -> &str {
    let trimmed = line.trim_start_matches(' ');
    let rest = trimmed.strip_prefix('>').unwrap_or(trimmed);
    rest.strip_prefix(' ').unwrap_or(rest)
}

// ─── Tables ─────────────────────────────────────────────────────────────────

fn split_table_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let trimmed = if trimmed.ends_with('|') && !trimmed.ends_with("\\|") {
        &trimmed[..trimmed.len() - 1]
    } else {
        trimmed
    };
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = trimmed.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                if next == '|' {
                    current.push('|');
                } else {
                    current.push('\\');
                    current.push(next);
                }
            }
        } else if ch == '|' {
            cells.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(ch);
        }
    }
    cells.push(current.trim().to_string());
    cells
}

fn is_table_delimiter(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || !trimmed.contains('-') {
        return false;
    }
    if !trimmed
        .chars()
        .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
    {
        return false;
    }
    let cells = split_table_row(trimmed);
    if cells.is_empty() {
        return false;
    }
    for cell in cells {
        let c = cell.trim();
        let c = c.strip_prefix(':').unwrap_or(c);
        let c = c.strip_suffix(':').unwrap_or(c);
        if c.is_empty() || !c.chars().all(|ch| ch == '-') {
            return false;
        }
    }
    true
}

fn is_table_start(lines: &[String], i: usize) -> bool {
    if i + 1 >= lines.len() {
        return false;
    }
    let header = &lines[i];
    let delimiter = &lines[i + 1];
    header.contains('|') && is_table_delimiter(delimiter)
}

// ─── Block parser ───────────────────────────────────────────────────────────

fn parse_blocks(lines: &[String]) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = &lines[i];
        if line.trim().is_empty() {
            while i < lines.len() && lines[i].trim().is_empty() {
                i += 1;
            }
            tokens.push(Token::Space);
            continue;
        }
        if let Some((ch, run, lang)) = fence_open(line) {
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() && !is_fence_close(&lines[i], ch, run) {
                code_lines.push(lines[i].clone());
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            tokens.push(Token::Code {
                lang,
                text: code_lines.join("\n"),
            });
            continue;
        }
        if let Some((level, text)) = atx_heading(line) {
            tokens.push(Token::Heading { level, text });
            i += 1;
            continue;
        }
        if is_hr(line) {
            tokens.push(Token::Hr);
            i += 1;
            continue;
        }
        if i + 1 < lines.len() {
            if let Some(level) = setext_level(&lines[i + 1]) {
                tokens.push(Token::Heading {
                    level,
                    text: line.trim().to_string(),
                });
                i += 2;
                continue;
            }
        }
        if is_quote_line(line) {
            let mut inner = Vec::new();
            while i < lines.len() && is_quote_line(&lines[i]) {
                inner.push(strip_quote_marker(&lines[i]).to_string());
                i += 1;
            }
            tokens.push(Token::Quote(parse_blocks(&inner)));
            continue;
        }
        if is_table_start(lines, i) {
            let (table, consumed) = parse_table(lines, i);
            tokens.push(Token::Table(table));
            i += consumed;
            continue;
        }
        if parse_marker(line).is_some() {
            let (list, consumed) = parse_list(&lines[i..]);
            tokens.push(Token::List(list));
            i += consumed;
            continue;
        }
        // Paragraph: gather lines until a blank or the start of another block.
        let mut para = Vec::new();
        loop {
            if i >= lines.len() {
                break;
            }
            let l = &lines[i];
            if l.trim().is_empty() {
                break;
            }
            if !para.is_empty() {
                if atx_heading(l).is_some()
                    || fence_open(l).is_some()
                    || is_hr(l)
                    || is_quote_line(l)
                    || parse_marker(l).is_some()
                    || is_table_start(lines, i)
                {
                    break;
                }
            }
            para.push(l.trim().to_string());
            i += 1;
        }
        tokens.push(Token::Paragraph(para.join("\n")));
    }
    tokens
}

fn parse_table(lines: &[String], start: usize) -> (TableToken, usize) {
    let header_cells = split_table_row(&lines[start]);
    let cols = header_cells.len();
    let mut header = header_cells;
    header.resize(cols, String::new());

    let mut rows = Vec::new();
    let mut i = start + 2;
    while i < lines.len() {
        let line = &lines[i];
        if line.trim().is_empty() || !line.contains('|') {
            break;
        }
        let mut cells = split_table_row(line);
        cells.resize(cols, String::new());
        cells.truncate(cols);
        rows.push(cells);
        i += 1;
    }
    let raw = lines[start..i].join("\n");
    (TableToken { header, rows, raw }, i - start)
}

fn parse_list(lines: &[String]) -> (ListToken, usize) {
    let Some(first) = parse_marker(&lines[0]) else {
        return (
            ListToken {
                ordered: false,
                start: 1,
                loose: false,
                items: Vec::new(),
            },
            0,
        );
    };
    let list_indent = first.indent;
    let ordered = first.ordered;
    let start_number = first.number;
    let mut items: Vec<ListItem> = Vec::new();
    let mut loose = false;
    let mut i = 0;

    while i < lines.len() {
        if lines[i].trim().is_empty() {
            let mut j = i;
            while j < lines.len() && lines[j].trim().is_empty() {
                j += 1;
            }
            if j >= lines.len() {
                break;
            }
            let next_line = &lines[j];
            if let Some(marker) = parse_marker(next_line) {
                if marker.ordered == ordered && marker.indent == list_indent {
                    loose = true;
                    i = j;
                    continue;
                }
            }
            if leading_spaces(next_line) > list_indent && !items.is_empty() {
                if let Some(item) = items.last_mut() {
                    if let Some(Token::Space) = item.tokens.last() {
                    } else {
                        item.tokens.push(Token::Space);
                    }
                }
                loose = true;
                i = j;
                continue;
            }
            break;
        }
        let Some(marker) = parse_marker(&lines[i]) else {
            break;
        };
        if marker.ordered != ordered || marker.indent != list_indent {
            break;
        }
        let mut content_lines: Vec<String> = vec![lines[i][marker.content_start..].to_string()];
        i += 1;
        // Continuation lines of this item.
        loop {
            if i >= lines.len() {
                break;
            }
            let l = &lines[i];
            if l.trim().is_empty() {
                let mut j = i + 1;
                while j < lines.len() && lines[j].trim().is_empty() {
                    j += 1;
                }
                if j < lines.len() && leading_spaces(&lines[j]) > marker.indent {
                    content_lines.push(String::new());
                    i = j;
                    continue;
                }
                break;
            }
            let indent_cols = leading_spaces(l);
            if let Some(next_marker) = parse_marker(l) {
                if next_marker.ordered == ordered && next_marker.indent == list_indent {
                    break;
                }
            }
            if indent_cols > marker.indent {
                let rest = if indent_cols >= marker.content_start {
                    strip_leading_columns(l, marker.content_start)
                } else {
                    l.trim_start().to_string()
                };
                content_lines.push(rest);
                i += 1;
                continue;
            }
            // Lazy paragraph continuation.
            if parse_marker(l).is_none()
                && atx_heading(l).is_none()
                && fence_open(l).is_none()
                && !is_hr(l)
                && !is_quote_line(l)
            {
                content_lines.push(l.trim_start().to_string());
                i += 1;
                continue;
            }
            break;
        }
        // Task list marker `[ ] ` / `[x] `.
        let mut task = None;
        if let Some(first_line) = content_lines.first_mut() {
            let trimmed = first_line.trim_start();
            let (checked, rest) = if let Some(r) = trimmed.strip_prefix("[x] ") {
                (Some(true), Some(r))
            } else if let Some(r) = trimmed.strip_prefix("[X] ") {
                (Some(true), Some(r))
            } else if let Some(r) = trimmed.strip_prefix("[ ] ") {
                (Some(false), Some(r))
            } else {
                (None, None)
            };
            if let Some(rest) = rest {
                task = checked;
                *first_line = rest.to_string();
            }
        }
        let tokens = parse_blocks(&content_lines);
        items.push(ListItem { task, tokens });
    }
    (
        ListToken {
            ordered,
            start: start_number,
            loose,
            items,
        },
        i,
    )
}

fn strip_leading_columns(line: &str, columns: usize) -> String {
    let mut remaining = columns;
    let mut byte_index = 0;
    for (index, ch) in line.char_indices() {
        if remaining == 0 {
            byte_index = index;
            break;
        }
        if ch == ' ' {
            remaining -= 1;
            byte_index = index + 1;
        } else if ch == '\t' {
            if remaining >= 4 {
                remaining -= 4;
                byte_index = index + 1;
            } else {
                // Partial tab: replace the remaining spaces of the tab.
                let extra = " ".repeat(4 - remaining);
                let rest = &line[index + 1..];
                return format!("{extra}{rest}");
            }
        } else {
            byte_index = index;
            break;
        }
    }
    if byte_index == 0 && columns == 0 {
        return line.to_string();
    }
    line[byte_index.min(line.len())..].to_string()
}

// ─── Block rendering ────────────────────────────────────────────────────────

fn render_token(
    token: &Token,
    width: usize,
    next: Option<&'static str>,
    theme: MdTheme,
) -> Vec<StyledLine> {
    let mut out = Vec::new();
    if width == 0 {
        return out;
    }
    match token {
        Token::Space => out.push(StyledLine::default()),
        Token::Heading { level, text } => {
            let style = theme.heading(*level);
            let mut chars = Vec::new();
            if *level >= 3 {
                let prefix = format!("{} ", "#".repeat(*level as usize));
                for ch in prefix.chars() {
                    chars.push(SChar { ch, style });
                }
            }
            chars.extend(parse_inline(text, theme, style, MdStyle::default()));
            out.extend(wrap_styled(&chars, width));
            if next.is_some() && next != Some("space") {
                out.push(StyledLine::default());
            }
        }
        Token::Paragraph(text) => {
            let chars = parse_inline(text, theme, MdStyle::default(), MdStyle::default());
            out.extend(wrap_styled(&chars, width));
            if next.is_some() && next != Some("list") && next != Some("space") {
                out.push(StyledLine::default());
            }
        }
        Token::Code { lang, text } => {
            let mut border = String::from("```");
            border.push_str(lang);
            out.push(line_from_chars_with(
                &plain_chars(&border),
                theme.border(),
                0,
            ));
            for code_line in text.split('\n') {
                let mut chars = Vec::new();
                chars.extend(plain_chars("  "));
                chars.extend(plain_chars(code_line));
                out.extend(wrap_styled(&chars, width));
            }
            out.push(line_from_chars_with(&plain_chars("```"), theme.border(), 0));
            if next.is_some() && next != Some("space") {
                out.push(StyledLine::default());
            }
        }
        Token::List(list) => {
            out.extend(render_list(list, 0, width, theme));
        }
        Token::Table(table) => {
            out.extend(render_table(table, width, next, theme));
        }
        Token::Quote(inner_tokens) => {
            if width < 3 {
                out.extend(render_tokens(inner_tokens, width, theme));
            } else {
                let child_width = width - 2;
                let mut inner = render_tokens(inner_tokens, child_width, theme);
                while inner
                    .last()
                    .map(|line| line.text.is_empty())
                    .unwrap_or(false)
                {
                    inner.pop();
                }
                for line in inner {
                    let italic = map_line_styles(&line, |style| style.merge(MdTheme::quote_text()));
                    let mut prefix = StyledLine::default();
                    prefix.push("│ ", theme.border());
                    out.push(prepend_line(prefix, italic));
                }
            }
            if next.is_some() && next != Some("space") {
                out.push(StyledLine::default());
            }
        }
        Token::Hr => {
            let count = width.min(80);
            out.push(line_from_chars_with(
                &plain_chars(&"─".repeat(count)),
                theme.border(),
                0,
            ));
            if next.is_some() && next != Some("space") {
                out.push(StyledLine::default());
            }
        }
    }
    out
}

fn render_tokens(tokens: &[Token], width: usize, theme: MdTheme) -> Vec<StyledLine> {
    let mut out = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let next = tokens.get(index + 1).map(|token| token.kind());
        out.extend(render_token(token, width, next, theme));
    }
    out
}

fn render_list(list: &ListToken, depth: usize, width: usize, theme: MdTheme) -> Vec<StyledLine> {
    if width == 0 {
        return Vec::new();
    }
    let indent_width = 4 * depth;
    let mut out = Vec::new();
    for (index, item) in list.items.iter().enumerate() {
        let bullet = if list.ordered {
            format!("{}. ", list.start + index)
        } else {
            "- ".to_string()
        };
        let task = match item.task {
            Some(true) => "[x] ",
            Some(false) => "[ ] ",
            None => "",
        };
        let marker = format!("{bullet}{task}");
        let marker_width = UnicodeWidthStr::width(marker.as_str());
        let first_prefix_width = indent_width + marker_width;
        let item_width = width.saturating_sub(first_prefix_width).max(1);
        let mut rendered_any = false;
        for token in &item.tokens {
            if let Token::List(nested) = token {
                out.extend(render_list(nested, depth + 1, width, theme));
                rendered_any = true;
                continue;
            }
            for line in render_token(token, item_width, None, theme) {
                let prefix = if rendered_any {
                    let mut p = StyledLine::default();
                    p.push(&" ".repeat(first_prefix_width), MdStyle::default());
                    p
                } else {
                    let mut p = StyledLine::default();
                    p.push(&" ".repeat(indent_width), MdStyle::default());
                    p.push(&marker, MdTheme::bullet());
                    p
                };
                out.push(prepend_line(prefix, line));
                rendered_any = true;
            }
        }
        if !rendered_any {
            let mut p = StyledLine::default();
            p.push(&" ".repeat(indent_width), MdStyle::default());
            p.push(&marker, MdTheme::bullet());
            out.push(p);
        }
        if list.loose && index + 1 < list.items.len() {
            out.push(StyledLine::default());
        }
    }
    out
}

// ─── Table rendering ────────────────────────────────────────────────────────

fn longest_word_width(chars: &[SChar], cap: usize) -> usize {
    let mut longest = 0usize;
    let mut current = 0usize;
    for sc in chars {
        if sc.ch.is_whitespace() {
            current = 0;
        } else {
            current += char_width(sc.ch);
            longest = longest.max(current);
        }
    }
    longest.min(cap).max(1)
}

fn render_table(
    table: &TableToken,
    width: usize,
    next: Option<&'static str>,
    theme: MdTheme,
) -> Vec<StyledLine> {
    let cols = table.header.len();
    if cols == 0 {
        return Vec::new();
    }
    let border_overhead = 3 * cols + 1;
    if width < border_overhead + cols {
        let mut out: Vec<StyledLine> = Vec::new();
        for raw_line in table.raw.lines() {
            let chars = plain_chars(raw_line);
            out.extend(wrap_styled(&chars, width));
        }
        if next.is_some() && next != Some("space") {
            out.push(StyledLine::default());
        }
        return out;
    }
    let available_for_cells = width - border_overhead;

    let inline_cells = |row: &[String]| -> Vec<Vec<SChar>> {
        row.iter()
            .map(|cell| parse_inline(cell, theme, MdStyle::default(), MdStyle::default()))
            .collect()
    };
    let header_cells = inline_cells(&table.header);
    let row_cells: Vec<Vec<Vec<SChar>>> = table.rows.iter().map(|row| inline_cells(row)).collect();

    let mut natural = vec![0usize; cols];
    let mut min_words = vec![1usize; cols];
    let mut observe = |cells: &[Vec<SChar>]| {
        for (i, cell) in cells.iter().enumerate() {
            if i >= cols {
                break;
            }
            natural[i] = natural[i].max(chars_width(cell));
            min_words[i] = min_words[i].max(longest_word_width(cell, 30));
        }
    };
    observe(&header_cells);
    for cells in &row_cells {
        observe(cells);
    }
    // Empty columns still need room.
    for i in 0..cols {
        min_words[i] = min_words[i].max(1);
    }

    let mut min_cols = min_words.clone();
    let mut min_cells: usize = min_cols.iter().sum();
    if min_cells > available_for_cells {
        min_cols = vec![1; cols];
        let remaining = available_for_cells.saturating_sub(cols);
        if remaining > 0 {
            let total_weight: usize = min_words.iter().map(|w| w.saturating_sub(1)).sum();
            let mut growth = vec![0usize; cols];
            for i in 0..cols {
                let weight = min_words[i].saturating_sub(1);
                growth[i] = if total_weight > 0 {
                    (weight * remaining) / total_weight
                } else {
                    0
                };
            }
            for i in 0..cols {
                min_cols[i] += growth[i];
            }
            let allocated: usize = growth.iter().sum();
            let mut leftover = remaining.saturating_sub(allocated);
            let mut i = 0;
            while leftover > 0 && i < cols {
                min_cols[i] += 1;
                leftover -= 1;
                i += 1;
            }
        }
        min_cells = min_cols.iter().sum();
    }

    let total_natural = natural.iter().sum::<usize>() + border_overhead;
    let column_widths: Vec<usize> = if total_natural <= width {
        natural
            .iter()
            .zip(&min_cols)
            .map(|(n, m)| (*n).max(*m))
            .collect()
    } else {
        let total_grow_potential: usize = natural
            .iter()
            .zip(&min_cols)
            .map(|(n, m)| n.saturating_sub(*m))
            .sum();
        let extra_width = available_for_cells.saturating_sub(min_cells);
        let mut widths: Vec<usize> = (0..cols)
            .map(|i| {
                let min_width = min_cols[i];
                let delta = natural[i].saturating_sub(min_width);
                let grow = if total_grow_potential > 0 {
                    (delta * extra_width) / total_grow_potential
                } else {
                    0
                };
                min_width + grow
            })
            .collect();
        let allocated: usize = widths.iter().sum();
        let mut remaining = available_for_cells.saturating_sub(allocated);
        while remaining > 0 {
            let mut grew = false;
            for i in 0..cols {
                if remaining > 0 && widths[i] < natural[i] {
                    widths[i] += 1;
                    remaining -= 1;
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        widths
    };

    let mut out = Vec::new();
    out.push(border_line('┌', '┬', '┐', &column_widths));
    out.extend(render_table_row(&header_cells, &column_widths, true, theme));
    let separator = border_line('├', '┼', '┤', &column_widths);
    out.push(separator.clone());
    for (index, cells) in row_cells.iter().enumerate() {
        out.extend(render_table_row(cells, &column_widths, false, theme));
        if index + 1 < row_cells.len() {
            out.push(separator.clone());
        }
    }
    out.push(border_line('└', '┴', '┘', &column_widths));
    if next.is_some() && next != Some("space") {
        out.push(StyledLine::default());
    }
    out
}

fn border_line(left: char, mid: char, right: char, widths: &[usize]) -> StyledLine {
    let mut text = String::new();
    text.push(left);
    text.push('─');
    for (index, width) in widths.iter().enumerate() {
        if index > 0 {
            text.push('─');
            text.push(mid);
            text.push('─');
        }
        text.push_str(&"─".repeat(*width));
    }
    text.push('─');
    text.push(right);
    line_from_chars(&plain_chars(&text))
}

fn render_table_row(
    cells: &[Vec<SChar>],
    widths: &[usize],
    bold: bool,
    _theme: MdTheme,
) -> Vec<StyledLine> {
    let extra = if bold {
        MdStyle {
            bold: true,
            ..Default::default()
        }
    } else {
        MdStyle::default()
    };
    let wrapped: Vec<Vec<Vec<SChar>>> = cells
        .iter()
        .enumerate()
        .map(|(i, cell)| wrap_chars(cell, widths[i].max(1)))
        .collect();
    let line_count = wrapped.iter().map(|lines| lines.len()).max().unwrap_or(1);
    let mut out = Vec::new();
    for line_index in 0..line_count {
        let mut line = StyledLine::default();
        line.push("│ ", MdStyle::default());
        for (col, width) in widths.iter().enumerate() {
            if col > 0 {
                line.push(" │ ", MdStyle::default());
            }
            let cell_chars = wrapped
                .get(col)
                .and_then(|lines| lines.get(line_index))
                .map(|chars| chars.as_slice())
                .unwrap_or(&[]);
            let cell_line = line_from_chars_with(cell_chars, extra, *width);
            line.append(cell_line);
        }
        line.push(" │", MdStyle::default());
        out.push(line);
    }
    out
}

// ─── Public API ─────────────────────────────────────────────────────────────

fn line_to_chars(line: &StyledLine) -> Vec<SChar> {
    let mut out = Vec::new();
    let mut cell = 0usize;
    for ch in line.text.chars() {
        let width = char_width(ch);
        let style = line
            .spans
            .iter()
            .find(|span| span.start <= cell && cell < span.end)
            .map(|span| span.style)
            .unwrap_or_default();
        out.push(SChar { ch, style });
        cell += width;
    }
    out
}

fn render_uncached(text: &str, width: usize, theme: MdTheme) -> Vec<StyledLine> {
    let lines: Vec<String> = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(|line| line.to_string())
        .collect();
    let tokens = parse_blocks(&lines);
    let rendered = render_tokens(&tokens, width, theme);
    // Final wrap like pi-tui's `renderBlock` (clips block prefixes such as
    // list bullets on very narrow widths).
    let mut out = Vec::new();
    for line in rendered {
        let chars = line_to_chars(&line);
        for wrapped in wrap_chars(&chars, width) {
            out.push(line_from_chars(&wrapped));
        }
    }
    out
}

// ─── Render cache ───────────────────────────────────────────────────────────
//
// The whole transcript is re-rendered on every frame and on every replayed
// `session/update`; re-parsing every unchanged message is what made history
// replay crawl. Completed blocks hit this cache, so only the block that is
// currently streaming is parsed again.

const CACHE_CAPACITY: usize = 1024;

struct CacheEntry {
    text: String,
    width: usize,
    theme: MdTheme,
    generation: u64,
    lines: Vec<StyledLine>,
}

struct RenderCache {
    entries: HashMap<u64, CacheEntry>,
    generation: u64,
}

impl RenderCache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            generation: 0,
        }
    }

    fn evict(&mut self) {
        if self.entries.len() < CACHE_CAPACITY {
            return;
        }
        // Drop the oldest quarter so long sessions do not thrash the cache.
        let mut generations: Vec<u64> = self
            .entries
            .values()
            .map(|entry| entry.generation)
            .collect();
        generations.sort_unstable();
        let cutoff = generations[generations.len() / 4];
        self.entries.retain(|_, entry| entry.generation > cutoff);
    }
}

static RENDER_CACHE: LazyLock<Mutex<RenderCache>> =
    LazyLock::new(|| Mutex::new(RenderCache::new()));

fn cache_key(text: &str, width: usize, theme: MdTheme) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    width.hash(&mut hasher);
    match theme {
        MdTheme::Answer => 0u8.hash(&mut hasher),
        MdTheme::Tinted => 1u8.hash(&mut hasher),
    }
    hasher.finish()
}

/// Render markdown `text` to styled lines no wider than `width` display cells.
pub fn render(text: &str, width: usize, theme: MdTheme) -> Vec<StyledLine> {
    if width == 0 {
        return Vec::new();
    }
    let key = cache_key(text, width, theme);
    {
        let mut cache = RENDER_CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.generation += 1;
        let generation = cache.generation;
        if let Some(entry) = cache.entries.get_mut(&key) {
            if entry.width == width && entry.theme == theme && entry.text == text {
                entry.generation = generation;
                return entry.lines.clone();
            }
        }
    }
    let lines = render_uncached(text, width, theme);
    {
        let mut cache = RENDER_CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.generation += 1;
        let generation = cache.generation;
        cache.evict();
        cache.entries.insert(
            key,
            CacheEntry {
                text: text.to_string(),
                width,
                theme,
                generation,
                lines: lines.clone(),
            },
        );
    }
    lines
}
