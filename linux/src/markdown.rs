// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! A small Markdown reader for the quick view (port of `Markdown.swift`): it turns the text into
//! blocks (headings, paragraphs, lists, quotes, code, tables, rules) with styled inline spans.
//! Nothing is fetched: images show their alt text and links are only styled, not opened.

/// Inline style of a span.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: Style,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    /// Level 1–6.
    Heading(u8, Vec<Span>),
    Paragraph(Vec<Span>),
    /// A list item: nesting depth, its marker (“•”, “3.”, “☐”, “☑”) and text.
    Item { depth: usize, marker: String, spans: Vec<Span> },
    Quote(Vec<Span>),
    Code { language: String, text: String },
    /// Header cells, then rows (plain text, inline marks removed).
    Table { header: Vec<String>, rows: Vec<Vec<String>> },
    Rule,
}

/// Files shown rendered in the quick view.
pub fn is_markdown(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    match lower.rfind('.') {
        Some(index) if index > 0 => ["md", "markdown", "mdown", "mkd", "mkdn"].contains(&&lower[index + 1..]),
        _ => false,
    }
}

// MARK: Blocks

fn indent_width(line: &str) -> usize {
    let mut width = 0;
    for c in line.chars() {
        match c {
            ' ' => width += 1,
            '\t' => width += 4 - width % 4,
            _ => break,
        }
    }
    width
}

fn fence(line: &str) -> Option<(char, usize, String)> {
    let trimmed = line.trim_start();
    if indent_width(line) > 3 {
        return None;
    }
    let c = trimmed.chars().next()?;
    if c != '`' && c != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&x| x == c).count();
    if count < 3 {
        return None;
    }
    let info = trimmed[count..].trim();
    if c == '`' && info.contains('`') {
        return None;
    }
    Some((c, count, info.split_whitespace().next().unwrap_or("").to_string()))
}

fn heading(line: &str) -> Option<(u8, String)> {
    if indent_width(line) > 3 {
        return None;
    }
    let trimmed = line.trim_start();
    let level = trimmed.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &trimmed[level..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let mut text = rest.trim();
    // A closing run of #s preceded by a space is not part of the text.
    let without = text.trim_end_matches('#');
    if without.is_empty() || without.ends_with([' ', '\t']) {
        text = without.trim_end();
    }
    Some((level as u8, text.to_string()))
}

fn is_rule(line: &str) -> bool {
    if indent_width(line) > 3 {
        return false;
    }
    let chars: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).collect();
    chars.len() >= 3 && ['-', '*', '_'].contains(&chars[0]) && chars.iter().all(|&c| c == chars[0])
}

/// (indent, marker, text) of a list item line.
fn list_item(line: &str) -> Option<(usize, String, String)> {
    let indent = indent_width(line);
    let trimmed = line.trim_start();
    let (marker, rest) = if let Some(rest) = trimmed.strip_prefix(['-', '*', '+']) {
        (String::new(), rest)
    } else {
        let digits = trimmed.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        let after = &trimmed[digits..];
        let rest = after.strip_prefix(['.', ')'])?;
        (format!("{}.", &trimmed[..digits]), rest)
    };
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let text = rest.trim_start();
    if marker.is_empty() {
        let lower = text.get(..3).map(str::to_ascii_lowercase);
        if let Some(task) = lower.as_deref().filter(|t| *t == "[ ]" || *t == "[x]") {
            if text.len() == 3 || text[3..].starts_with(' ') {
                let mark = if task == "[ ]" { "☐" } else { "☑" };
                return Some((indent, mark.into(), text[3..].trim_start().to_string()));
            }
        }
    }
    Some((indent, marker, text.to_string()))
}

fn table_cells(line: &str) -> Vec<String> {
    let mut trimmed = line.trim();
    trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
    if trimmed.ends_with('|') && !trimmed.ends_with("\\|") {
        trimmed = &trimmed[..trimmed.len() - 1];
    }
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = trimmed.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                current.push('|');
                chars.next();
            }
            '|' => cells.push(std::mem::take(&mut current).trim().to_string()),
            _ => current.push(c),
        }
    }
    cells.push(current.trim().to_string());
    cells
}

fn is_table_delimiter(line: &str) -> bool {
    line.contains('-')
        && line.contains(['|', ':'])
        && table_cells(line).iter().all(|cell| {
            let inner = cell.trim_matches(':');
            !inner.is_empty() && inner.chars().all(|c| c == '-')
        })
}

fn plain(text: &str) -> String {
    inline(text).into_iter().map(|span| span.text).collect()
}

/// Reads `text` into blocks.
pub fn parse(text: &str) -> Vec<Block> {
    let lines: Vec<&str> = text.lines().collect();
    let mut blocks = Vec::new();
    // The open paragraph or list item, joined later.
    let mut paragraph: Vec<String> = Vec::new();
    let mut item: Option<(usize, String, Vec<String>)> = None;
    let mut list_indents: Vec<usize> = Vec::new();

    fn join(lines: &[String]) -> String {
        let mut out = String::new();
        for (index, line) in lines.iter().enumerate() {
            let hard = line.ends_with("  ") || line.ends_with('\\');
            let line = if line.ends_with('\\') { &line[..line.len() - 1] } else { line.as_str() };
            out.push_str(line.trim());
            if index + 1 < lines.len() {
                out.push(if hard { '\n' } else { ' ' });
            }
        }
        out
    }
    let flush = |blocks: &mut Vec<Block>, paragraph: &mut Vec<String>, item: &mut Option<(usize, String, Vec<String>)>| {
        if !paragraph.is_empty() {
            blocks.push(Block::Paragraph(inline(&join(paragraph))));
            paragraph.clear();
        }
        if let Some((depth, marker, lines)) = item.take() {
            blocks.push(Block::Item { depth, marker, spans: inline(&join(&lines)) });
        }
    };

    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        index += 1;
        if line.trim().is_empty() {
            flush(&mut blocks, &mut paragraph, &mut item);
            continue;
        }
        if let Some((c, count, language)) = fence(line) {
            flush(&mut blocks, &mut paragraph, &mut item);
            let indent = indent_width(line);
            let mut code = Vec::new();
            while index < lines.len() {
                let next = lines[index];
                index += 1;
                if let Some((nc, ncount, info)) = fence(next) {
                    if nc == c && ncount >= count && info.is_empty() {
                        break;
                    }
                }
                let strip = indent_width(next).min(indent);
                code.push(next.chars().skip(strip).collect::<String>());
            }
            blocks.push(Block::Code { language, text: code.join("\n") });
            list_indents.clear();
            continue;
        }
        // Setext headings underline the paragraph above.
        if !paragraph.is_empty() && item.is_none() && indent_width(line) <= 3 {
            let trimmed = line.trim();
            if !trimmed.is_empty() && (trimmed.chars().all(|c| c == '=') || trimmed.chars().all(|c| c == '-')) {
                let level = if trimmed.starts_with('=') { 1 } else { 2 };
                blocks.push(Block::Heading(level, inline(&join(&paragraph))));
                paragraph.clear();
                continue;
            }
        }
        if let Some((level, text)) = heading(line) {
            flush(&mut blocks, &mut paragraph, &mut item);
            blocks.push(Block::Heading(level, inline(&text)));
            list_indents.clear();
            continue;
        }
        if is_rule(line) {
            flush(&mut blocks, &mut paragraph, &mut item);
            blocks.push(Block::Rule);
            list_indents.clear();
            continue;
        }
        if let Some(quoted) = line.trim_start().strip_prefix('>').filter(|_| indent_width(line) <= 3) {
            flush(&mut blocks, &mut paragraph, &mut item);
            let mut quote = vec![quoted.strip_prefix(' ').unwrap_or(quoted).to_string()];
            while index < lines.len() {
                let next = lines[index].trim_start();
                let Some(rest) = next.strip_prefix('>') else { break };
                quote.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
                index += 1;
            }
            for part in quote.split(|l| l.trim().is_empty()).filter(|p| !p.is_empty()) {
                blocks.push(Block::Quote(inline(&join(part))));
            }
            list_indents.clear();
            continue;
        }
        if line.contains('|') && index < lines.len() && is_table_delimiter(lines[index]) && item.is_none() {
            flush(&mut blocks, &mut paragraph, &mut item);
            let header: Vec<String> = table_cells(line).iter().map(|c| plain(c)).collect();
            index += 1;
            let mut rows = Vec::new();
            while index < lines.len() && lines[index].contains('|') && !lines[index].trim().is_empty() {
                let mut cells: Vec<String> = table_cells(lines[index]).iter().map(|c| plain(c)).collect();
                cells.resize(header.len(), String::new());
                rows.push(cells);
                index += 1;
            }
            blocks.push(Block::Table { header, rows });
            list_indents.clear();
            continue;
        }
        if let Some((indent, marker, text)) = list_item(line) {
            // Inside a paragraph only bullets and "1." start a list (so "in 2024. we…" stays text).
            let ordered_after_one = marker.ends_with('.') && marker != "1.";
            if paragraph.is_empty() || !ordered_after_one {
                flush(&mut blocks, &mut paragraph, &mut item);
                while list_indents.last().is_some_and(|&last| last > indent) {
                    list_indents.pop();
                }
                if list_indents.last().map_or(true, |&last| last < indent) {
                    list_indents.push(indent);
                }
                let depth = list_indents.len().saturating_sub(1).min(6);
                let marker = if marker.is_empty() { ["•", "◦", "▪"][depth % 3].to_string() } else { marker };
                item = Some((depth, marker, vec![text]));
                continue;
            }
        }
        if paragraph.is_empty() && item.is_none() && indent_width(line) >= 4 {
            // Indented code.
            let mut code = vec![line.chars().skip(4).collect::<String>()];
            while index < lines.len() && (indent_width(lines[index]) >= 4 || lines[index].trim().is_empty()) {
                code.push(lines[index].chars().skip(4).collect());
                index += 1;
            }
            while code.last().is_some_and(|l| l.trim().is_empty()) {
                code.pop();
            }
            blocks.push(Block::Code { language: String::new(), text: code.join("\n") });
            continue;
        }
        if let Some((_, _, lines)) = item.as_mut() {
            lines.push(line.to_string());
        } else {
            list_indents.clear();
            paragraph.push(line.to_string());
        }
    }
    flush(&mut blocks, &mut paragraph, &mut item);
    blocks
}

// MARK: Inline

fn is_punctuation(c: char) -> bool {
    c.is_ascii_punctuation()
}

/// Length of the run of `c` starting at `at`.
fn run(chars: &[char], at: usize, c: char) -> usize {
    chars[at..].iter().take_while(|&&x| x == c).count()
}

/// The end of a code span opened by `n` backticks at `at`: (start of content, end of content, next index).
fn code_span(chars: &[char], at: usize, n: usize) -> Option<(usize, usize, usize)> {
    let mut i = at + n;
    while i < chars.len() {
        if chars[i] == '`' {
            let r = run(chars, i, '`');
            if r == n {
                return Some((at + n, i, i + r));
            }
            i += r;
        } else {
            i += 1;
        }
    }
    None
}

/// The index of the closing `delimiter` (a run of exactly its length) for an opener ending at `from`.
fn closer(chars: &[char], from: usize, c: char, n: usize) -> Option<usize> {
    let mut i = from;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '`' => {
                let r = run(chars, i, '`');
                i = code_span(chars, i, r).map_or(i + r, |(_, _, next)| next);
            }
            x if x == c => {
                let r = run(chars, i, c);
                let before_ok = i > from && !chars[i - 1].is_whitespace();
                let after_ok = c != '_' || chars.get(i + r).map_or(true, |a| !a.is_alphanumeric());
                if r == n && before_ok && after_ok {
                    return Some(i);
                }
                i += r;
            }
            _ => i += 1,
        }
    }
    None
}

/// The end of a bracketed text starting at `at` ('['), honouring nesting.
fn bracket_end(chars: &[char], at: usize) -> Option<usize> {
    let mut depth = 0;
    let mut i = at;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// `[text](destination)` starting at `at`: (text range end, index after the closing parenthesis).
fn link(chars: &[char], at: usize) -> Option<(usize, usize)> {
    let end = bracket_end(chars, at)?;
    if chars.get(end + 1) != Some(&'(') {
        return None;
    }
    let mut depth = 0;
    let mut i = end + 1;
    while i < chars.len() {
        match chars[i] {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((end, i + 1));
                }
            }
            '\n' => return None,
            _ => {}
        }
        i += 1;
    }
    None
}

fn push(spans: &mut Vec<Span>, text: &str, style: Style) {
    if text.is_empty() {
        return;
    }
    match spans.last_mut() {
        Some(last) if last.style == style => last.text.push_str(text),
        _ => spans.push(Span { text: text.to_string(), style }),
    }
}

fn inline_into(chars: &[char], style: Style, spans: &mut Vec<Span>) {
    let mut text = String::new();
    let mut i = 0;
    macro_rules! emit {
        () => {
            push(spans, &std::mem::take(&mut text), style)
        };
    }
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' if chars.get(i + 1).is_some_and(|&n| is_punctuation(n)) => {
                text.push(chars[i + 1]);
                i += 2;
            }
            '`' => {
                let n = run(chars, i, '`');
                if let Some((start, end, next)) = code_span(chars, i, n) {
                    emit!();
                    let mut code: String = chars[start..end].iter().map(|&c| if c == '\n' { ' ' } else { c }).collect();
                    if code.len() > 2 && code.starts_with(' ') && code.ends_with(' ') && !code.trim().is_empty() {
                        code = code[1..code.len() - 1].to_string();
                    }
                    push(spans, &code, Style { code: true, ..style });
                    i = next;
                } else {
                    text.extend(&chars[i..i + n]);
                    i += n;
                }
            }
            '!' if chars.get(i + 1) == Some(&'[') => {
                if let Some((end, next)) = link(chars, i + 1) {
                    emit!();
                    let alt: String = chars[i + 2..end].iter().collect();
                    let label = if alt.trim().is_empty() { "image".to_string() } else { plain(&alt) };
                    push(spans, &format!("[{label}]"), Style { italic: true, ..style });
                    i = next;
                } else {
                    text.push(c);
                    i += 1;
                }
            }
            '[' => {
                if let Some((end, next)) = link(chars, i) {
                    emit!();
                    inline_into(&chars[i + 1..end], Style { link: true, ..style }, spans);
                    i = next;
                } else {
                    text.push(c);
                    i += 1;
                }
            }
            '<' => {
                // Autolinks: <https://…>, <mailto:…>.
                let end = chars[i..].iter().position(|&x| x == '>' || x.is_whitespace()).map(|p| i + p);
                let end = end.filter(|&e| chars[e] == '>');
                let inner: String = end.map(|e| chars[i + 1..e].iter().collect()).unwrap_or_default();
                let scheme = ["http://", "https://", "mailto:"].iter().any(|s| inner.starts_with(s));
                if let (Some(end), true) = (end, scheme) {
                    emit!();
                    push(spans, &inner, Style { link: true, ..style });
                    i = end + 1;
                } else {
                    text.push(c);
                    i += 1;
                }
            }
            '*' | '_' | '~' => {
                let r = run(chars, i, c);
                let n = if c == '~' { if r == 2 { 2 } else { 0 } } else { r.min(3) };
                let next = chars.get(i + r);
                let prev = if i > 0 { Some(chars[i - 1]) } else { None };
                let opens = n > 0
                    && next.is_some_and(|x| !x.is_whitespace())
                    && (c != '_' || prev.map_or(true, |p| !p.is_alphanumeric()));
                if opens && r == n {
                    if let Some(end) = closer(chars, i + n, c, n) {
                        emit!();
                        let inner = match (c, n) {
                            ('~', _) => Style { strike: true, ..style },
                            (_, 1) => Style { italic: true, ..style },
                            (_, 2) => Style { bold: true, ..style },
                            _ => Style { bold: true, italic: true, ..style },
                        };
                        inline_into(&chars[i + n..end], inner, spans);
                        i = end + n;
                        continue;
                    }
                }
                text.extend(&chars[i..i + r]);
                i += r;
            }
            _ => {
                text.push(c);
                i += 1;
            }
        }
    }
    emit!();
}

/// Inline marks of one paragraph: emphasis, code, links, images (alt text only), strikethrough.
pub fn inline(text: &str) -> Vec<Span> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans = Vec::new();
    inline_into(&chars, Style::default(), &mut spans);
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(text: &str, style: Style) -> Span {
        Span { text: text.into(), style }
    }
    const PLAIN: Style = Style { bold: false, italic: false, code: false, strike: false, link: false };

    #[test]
    fn markdown_names() {
        assert!(is_markdown("README.md"));
        assert!(is_markdown("notes.Markdown"));
        assert!(!is_markdown("md"));
        assert!(!is_markdown("notes.txt"));
    }

    #[test]
    fn inline_marks() {
        assert_eq!(
            inline("a **b** *c* `d` ~~e~~"),
            vec![
                span("a ", PLAIN),
                span("b", Style { bold: true, ..PLAIN }),
                span(" ", PLAIN),
                span("c", Style { italic: true, ..PLAIN }),
                span(" ", PLAIN),
                span("d", Style { code: true, ..PLAIN }),
                span(" ", PLAIN),
                span("e", Style { strike: true, ..PLAIN }),
            ]
        );
        assert_eq!(inline("snake_case_name and 2 * 3 * 4"), vec![span("snake_case_name and 2 * 3 * 4", PLAIN)]);
        assert_eq!(inline("`a*b*c`"), vec![span("a*b*c", Style { code: true, ..PLAIN })]);
        assert_eq!(inline("\\*not\\*"), vec![span("*not*", PLAIN)]);
        assert_eq!(inline("unclosed **bold"), vec![span("unclosed **bold", PLAIN)]);
        assert_eq!(
            inline("see [the **docs**](https://x.y/(a)) ok"),
            vec![
                span("see ", PLAIN),
                span("the ", Style { link: true, ..PLAIN }),
                span("docs", Style { link: true, bold: true, ..PLAIN }),
                span(" ok", PLAIN),
            ]
        );
        assert_eq!(inline("![logo](http://x/l.png)"), vec![span("[logo]", Style { italic: true, ..PLAIN })]);
        assert_eq!(inline("<https://a.b>"), vec![span("https://a.b", Style { link: true, ..PLAIN })]);
        assert_eq!(inline("a < b"), vec![span("a < b", PLAIN)]);
    }

    #[test]
    fn blocks() {
        let text = "# Title #\n\nFirst line\nsecond line\n\nSub\n---\n\n- one\n  - nested\n- [x] done\n1. first\n\n> quoted\n> more\n\n```rust\nfn main() {}\n```\n\n***\n\n| a | b |\n|---|:-:|\n| 1 | `2` |\n";
        let blocks = parse(text);
        assert_eq!(blocks[0], Block::Heading(1, vec![span("Title", PLAIN)]));
        assert_eq!(blocks[1], Block::Paragraph(vec![span("First line second line", PLAIN)]));
        assert_eq!(blocks[2], Block::Heading(2, vec![span("Sub", PLAIN)]));
        assert_eq!(blocks[3], Block::Item { depth: 0, marker: "•".into(), spans: vec![span("one", PLAIN)] });
        assert_eq!(blocks[4], Block::Item { depth: 1, marker: "◦".into(), spans: vec![span("nested", PLAIN)] });
        assert_eq!(blocks[5], Block::Item { depth: 0, marker: "☑".into(), spans: vec![span("done", PLAIN)] });
        assert_eq!(blocks[6], Block::Item { depth: 0, marker: "1.".into(), spans: vec![span("first", PLAIN)] });
        assert_eq!(blocks[7], Block::Quote(vec![span("quoted more", PLAIN)]));
        assert_eq!(blocks[8], Block::Code { language: "rust".into(), text: "fn main() {}".into() });
        assert_eq!(blocks[9], Block::Rule);
        assert_eq!(
            blocks[10],
            Block::Table { header: vec!["a".into(), "b".into()], rows: vec![vec!["1".into(), "2".into()]] }
        );
        assert_eq!(blocks.len(), 11);
    }

    #[test]
    fn unclosed_fence_and_continuations() {
        let blocks = parse("- item\ncontinued\n\n```\ncode\n");
        assert_eq!(blocks[0], Block::Item { depth: 0, marker: "•".into(), spans: vec![span("item continued", PLAIN)] });
        assert_eq!(blocks[1], Block::Code { language: String::new(), text: "code".into() });
        assert_eq!(parse("    indented\n    code"), vec![Block::Code { language: String::new(), text: "indented\ncode".into() }]);
        assert_eq!(parse("a  \nb"), vec![Block::Paragraph(vec![span("a\nb", PLAIN)])]);
    }
}
