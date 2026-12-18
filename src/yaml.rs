//! A tiny YAML reader — the subset rossii needs for its set files and goose's
//! `config.yaml` (the TypeScript port used `js-yaml`).
//!
//! Supported: nested mappings and sequences, quoted and plain scalars,
//! numbers/booleans/null, literal (`|`) and folded (`>`) block scalars with
//! chomping indicators, empty/simple flow collections, comments.
//! Not supported: anchors, tags, multi-document streams, complex flow
//! collections. Invalid documents return `None` instead of panicking.

use std::path::Path;

use serde_json::{Map, Value, json};

#[derive(Debug)]
struct Line {
    indent: usize,
    /// Line content with the indentation removed (trailing spaces kept for
    /// block scalars, trimmed where a scalar is parsed).
    text: String,
    blank: bool,
}

impl Line {
    fn is_ignorable(&self) -> bool {
        self.blank || self.text.trim_start().starts_with('#')
    }
}

fn tokenize(text: &str) -> Option<Vec<Line>> {
    let mut lines = Vec::new();
    for raw in text.lines() {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if raw.trim().is_empty() {
            lines.push(Line {
                indent: 0,
                text: String::new(),
                blank: true,
            });
            continue;
        }
        let indent = raw.chars().take_while(|c| *c == ' ').count();
        let rest = &raw[indent..];
        if rest.starts_with('\t') {
            return None;
        }
        lines.push(Line {
            indent,
            text: rest.to_string(),
            blank: false,
        });
    }
    if lines.is_empty() {
        None
    } else {
        Some(lines)
    }
}

fn is_sequence_item(content: &str) -> bool {
    content == "-" || content.starts_with("- ")
}

/// Split `key: value` at the first colon that is not inside quotes and is
/// followed by whitespace or the end of the line (so URLs stay scalars).
fn split_key(content: &str) -> Option<(&str, &str)> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let bytes = content.as_bytes();
    for (index, ch) in content.char_indices() {
        if let Some(q) = quote {
            if q == '"' && ch == '\\' && !escaped {
                escaped = true;
                continue;
            }
            if ch == q && !escaped {
                quote = None;
            }
            escaped = false;
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            ':' => {
                let next = bytes.get(index + 1).copied();
                if next.is_none() || next == Some(b' ') || next == Some(b'\t') {
                    let key = content[..index].trim();
                    let value = content[index + 1..].trim();
                    if key.is_empty() {
                        return None;
                    }
                    return Some((key, value));
                }
            }
            _ => {}
        }
    }
    None
}

fn unquote(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.len() < 2 {
        return Some(raw.to_string());
    }
    let first = raw.chars().next()?;
    let last = raw.chars().last()?;
    if first != last || (first != '\'' && first != '"') {
        return Some(raw.to_string());
    }
    let inner = &raw[1..raw.len() - 1];
    if first == '\'' {
        return Some(inner.replace("''", "'"));
    }
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next()? {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            '0' => out.push('\0'),
            '\\' => out.push('\\'),
            '"' => out.push('"'),
            '/' => out.push('/'),
            'u' => {
                let hex: String = chars.by_ref().take(4).collect();
                let code = u32::from_str_radix(&hex, 16).ok()?;
                out.push(char::from_u32(code)?);
            }
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    Some(out)
}

fn strip_inline_comment(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.starts_with('\'') || trimmed.starts_with('"') {
        return trimmed;
    }
    let bytes = trimmed.as_bytes();
    for (index, ch) in trimmed.char_indices() {
        if ch == '#' && (index == 0 || bytes[index - 1].is_ascii_whitespace()) {
            return trimmed[..index].trim_end();
        }
    }
    trimmed
}

fn parse_scalar(raw: &str) -> Option<Value> {
    let raw = strip_inline_comment(raw);
    if raw.is_empty() {
        return Some(Value::Null);
    }
    if raw.starts_with('[') {
        if !raw.ends_with(']') {
            return None;
        }
        let inner = &raw[1..raw.len() - 1];
        if inner.trim().is_empty() {
            return Some(Value::Array(Vec::new()));
        }
        let mut items = Vec::new();
        for part in split_flow(inner)? {
            items.push(parse_scalar(&part)?);
        }
        return Some(Value::Array(items));
    }
    if raw.starts_with('{') {
        if !raw.ends_with('}') {
            return None;
        }
        let inner = &raw[1..raw.len() - 1];
        let mut map = Map::new();
        if inner.trim().is_empty() {
            return Some(Value::Object(map));
        }
        for part in split_flow(inner)? {
            let (key, value) = split_key(&part)?;
            let key = unquote(key)?;
            map.insert(key, parse_scalar(value)?);
        }
        return Some(Value::Object(map));
    }
    if raw.starts_with('\'') || raw.starts_with('"') {
        return Some(Value::String(unquote(raw)?));
    }
    match raw {
        "null" | "Null" | "NULL" | "~" => return Some(Value::Null),
        "true" | "True" | "TRUE" => return Some(Value::Bool(true)),
        "false" | "False" | "FALSE" => return Some(Value::Bool(false)),
        _ => {}
    }
    if let Ok(value) = raw.parse::<i64>() {
        return Some(json!(value));
    }
    if let Ok(value) = raw.parse::<f64>() {
        if value.is_finite() {
            return Some(json!(value));
        }
    }
    Some(Value::String(raw.to_string()))
}

/// Split a flow collection body on top-level commas.
fn split_flow(inner: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut depth = 0usize;
    let mut escaped = false;
    for ch in inner.chars() {
        if let Some(q) = quote {
            current.push(ch);
            if q == '"' && ch == '\\' && !escaped {
                escaped = true;
                continue;
            }
            if ch == q && !escaped {
                quote = None;
            }
            escaped = false;
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                current.push(ch);
            }
            '[' | '{' => {
                depth += 1;
                current.push(ch);
            }
            ']' | '}' => {
                depth = depth.checked_sub(1)?;
                current.push(ch);
            }
            ',' if depth == 0 => {
                parts.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if quote.is_some() || depth != 0 {
        return None;
    }
    if !current.trim().is_empty() || !parts.is_empty() {
        parts.push(current.trim().to_string());
    }
    Some(parts)
}

fn skip_ignorable(lines: &[Line], mut index: usize) -> usize {
    while index < lines.len() && lines[index].is_ignorable() {
        index += 1;
    }
    index
}

fn content_indent(lines: &[Line], index: usize) -> usize {
    lines[index].indent
}

fn parse_node(lines: &[Line], index: usize, indent: usize) -> Option<(Value, usize)> {
    let content = lines.get(index)?;
    if content.indent != indent {
        return None;
    }
    if is_sequence_item(content.text.trim_end()) {
        parse_sequence(lines, index, indent)
    } else {
        parse_map(lines, index, indent)
    }
}

fn parse_map(lines: &[Line], index: usize, indent: usize) -> Option<(Value, usize)> {
    let mut map = Map::new();
    let mut cursor = index;
    loop {
        let next = skip_ignorable(lines, cursor);
        if next >= lines.len() {
            cursor = next;
            break;
        }
        if lines[next].indent < indent {
            cursor = next;
            break;
        }
        if lines[next].indent > indent {
            return None;
        }
        if is_sequence_item(lines[next].text.trim_end()) {
            return None;
        }
        let (key, value, after) = parse_map_entry(lines, next, indent)?;
        map.insert(key, value);
        cursor = after;
    }
    Some((Value::Object(map), cursor))
}

/// Parse one `key: value` entry starting at `index`; `logical_indent` is the
/// indentation nested content must exceed (it differs from the raw line indent
/// for a mapping that starts on a `- key: value` sequence item).
fn parse_map_entry(
    lines: &[Line],
    index: usize,
    logical_indent: usize,
) -> Option<(String, Value, usize)> {
    let line = lines.get(index)?;
    parse_map_entry_content(lines, index, line.text.trim_end(), logical_indent)
}

fn parse_map_entry_content(
    lines: &[Line],
    index: usize,
    content: &str,
    logical_indent: usize,
) -> Option<(String, Value, usize)> {
    let (raw_key, raw_value) = split_key(content)?;
    let key = unquote(raw_key)?;
    let raw_value = raw_value.trim();

    if raw_value.is_empty() {
        let next = skip_ignorable(lines, index + 1);
        if next < lines.len() && lines[next].indent > logical_indent {
            let child_indent = content_indent(lines, next);
            let (value, after) = parse_node(lines, next, child_indent)?;
            return Some((key, value, after));
        }
        return Some((key, Value::Null, index + 1));
    }

    if let Some(header) = block_header(raw_value) {
        let (value, after) = parse_block_scalar(lines, index + 1, logical_indent, header)?;
        return Some((key, Value::String(value), after));
    }

    let value = parse_scalar(raw_value)?;
    Some((key, value, index + 1))
}

fn parse_sequence(lines: &[Line], index: usize, indent: usize) -> Option<(Value, usize)> {
    let mut items = Vec::new();
    let mut cursor = index;
    loop {
        let next = skip_ignorable(lines, cursor);
        if next >= lines.len() {
            cursor = next;
            break;
        }
        if lines[next].indent < indent {
            cursor = next;
            break;
        }
        if lines[next].indent > indent {
            return None;
        }
        let content = lines[next].text.trim_end();
        if !is_sequence_item(content) {
            break;
        }
        let rest = content[1..].trim_start();
        if rest.is_empty() {
            let child = skip_ignorable(lines, next + 1);
            if child < lines.len() && lines[child].indent > indent {
                let child_indent = content_indent(lines, child);
                let (value, after) = parse_node(lines, child, child_indent)?;
                items.push(value);
                cursor = after;
            } else {
                items.push(Value::Null);
                cursor = next + 1;
            }
            continue;
        }

        // `- key: value` starts a mapping whose remaining keys sit at the
        // indentation of the text after the dash.
        let item_indent = indent + (content.len() - rest.len());
        if split_key(rest).is_some() && !rest.trim_start().starts_with(['\'', '"', '[', '{']) {
            let (key, value, after) = parse_map_entry_content(lines, next, rest, item_indent)?;
            let mut map = Map::new();
            map.insert(key, value);
            let mut after = after;
            loop {
                let child = skip_ignorable(lines, after);
                if child >= lines.len() || lines[child].indent != item_indent {
                    after = child;
                    break;
                }
                let (key, value, next_after) = parse_map_entry(lines, child, item_indent)?;
                map.insert(key, value);
                after = next_after;
            }
            items.push(Value::Object(map));
            cursor = after;
            continue;
        }

        if let Some(header) = block_header(rest) {
            let (value, after) = parse_block_scalar(lines, next + 1, indent, header)?;
            items.push(Value::String(value));
            cursor = after;
            continue;
        }

        items.push(parse_scalar(rest)?);
        cursor = next + 1;
    }
    Some((Value::Array(items), cursor))
}

#[derive(Debug, Clone, Copy)]
struct BlockHeader {
    folded: bool,
    chomp: Chomp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chomp {
    Clip,
    Strip,
    Keep,
}

fn block_header(raw: &str) -> Option<BlockHeader> {
    let mut chars = raw.chars();
    let indicator = chars.next()?;
    if indicator != '|' && indicator != '>' {
        return None;
    }
    let mut chomp = Chomp::Clip;
    for ch in chars {
        match ch {
            '-' => chomp = Chomp::Strip,
            '+' => chomp = Chomp::Keep,
            '0'..='9' => {}
            _ => return None,
        }
    }
    Some(BlockHeader {
        folded: indicator == '>',
        chomp,
    })
}

fn parse_block_scalar(
    lines: &[Line],
    start: usize,
    parent_indent: usize,
    header: BlockHeader,
) -> Option<(String, usize)> {
    let mut end = start;
    while end < lines.len() {
        let line = &lines[end];
        if !line.blank && line.indent <= parent_indent {
            break;
        }
        end += 1;
    }
    let mut block_indent = usize::MAX;
    for line in &lines[start..end] {
        if !line.blank {
            block_indent = block_indent.min(line.indent);
        }
    }
    if block_indent == usize::MAX {
        block_indent = parent_indent + 1;
    }

    let mut body_lines: Vec<String> = Vec::new();
    for line in &lines[start..end] {
        if line.blank {
            body_lines.push(String::new());
        } else {
            let text = &line.text;
            let extra = line.indent.saturating_sub(block_indent);
            let stripped = text.chars().skip(extra).collect::<String>();
            body_lines.push(stripped);
        }
    }

    let mut body = if header.folded {
        fold_lines(&body_lines)
    } else {
        body_lines.join("\n")
    };
    // Every collected line had a line break in the source.
    if !body_lines.is_empty() {
        body.push('\n');
    }

    match header.chomp {
        Chomp::Strip => {
            while body.ends_with('\n') {
                body.pop();
            }
        }
        Chomp::Clip => {
            while body.ends_with('\n') {
                body.pop();
            }
            if !body.is_empty() {
                body.push('\n');
            }
        }
        Chomp::Keep => {}
    }
    Some((body, end))
}

fn fold_lines(lines: &[String]) -> String {
    let mut out = String::new();
    let mut previous_blank = true;
    for line in lines {
        if line.is_empty() {
            out.push('\n');
            previous_blank = true;
            continue;
        }
        if !out.is_empty() && !previous_blank {
            out.push(' ');
        }
        out.push_str(line);
        previous_blank = false;
    }
    out
}

/// Parse a YAML document into a JSON value, or `None` when the subset reader
/// cannot make sense of it.
pub fn parse(text: &str) -> Option<Value> {
    let lines = tokenize(text)?;
    let start = skip_ignorable(&lines, 0);
    if start >= lines.len() {
        return None;
    }
    if lines[start].indent != 0 {
        return None;
    }
    let (value, after) = parse_node(&lines, start, 0)?;
    if skip_ignorable(&lines, after) < lines.len() {
        return None;
    }
    Some(value)
}

/// Parse a YAML file; `None` for unreadable or invalid files.
pub fn parse_file(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    parse(&text)
}
