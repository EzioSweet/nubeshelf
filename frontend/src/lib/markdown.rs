//! A deliberately small, safe Markdown subset for file previews.
//!
//! The text preview renders a drive file's bytes, and a drive is untrusted
//! input: this parser therefore turns source into a block/inline tree of
//! plain strings only. It never produces markup from the source — the
//! renderer builds Yew nodes from these strings as text nodes, so a file
//! containing `<script>` displays those characters instead of running
//! them. HTML in the source is literal text.
//!
//! Supported: ATX headings, paragraphs, fenced code blocks, `-`/`*`
//! unordered lists, `1.` ordered lists, `>` blockquotes, `---` rules, and
//! inline `code`, **strong**, *emph*, and `[text](url)` links. Link URLs
//! must be `http://`, `https://`, `mailto:`, or start with `#` or `/`;
//! anything else (`javascript:` and friends) degrades to its link text.
//! Image syntax shows only its alt text — the preview fetches no remote
//! images from untrusted files. Tables, task lists and footnotes are out
//! of scope and render as the literal paragraphs they are.

/// One block-level piece of a parsed document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// ATX heading, level 1–6.
    Heading(u8, Vec<Inline>),
    Paragraph(Vec<Inline>),
    CodeBlock(String),
    UnorderedList(Vec<Vec<Inline>>),
    OrderedList(Vec<Vec<Inline>>),
    Blockquote(Vec<Inline>),
    HorizontalRule,
}

/// One inline run inside a block. Every payload is literal text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    Text(String),
    Code(String),
    Emph(String),
    Strong(String),
    Link { text: String, url: String },
}

/// Splits a document into blocks. Blank lines separate blocks; a list,
/// quote, fence or heading interrupts a paragraph even without one.
pub fn parse_blocks(source: &str) -> Vec<Block> {
    let lines: Vec<&str> = source.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if trimmed.starts_with("```") {
            i += 1;
            let mut buf: Vec<&str> = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                buf.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            blocks.push(Block::CodeBlock(buf.join("\n")));
            continue;
        }
        if let Some((level, content)) = heading_of(trimmed) {
            blocks.push(Block::Heading(level, parse_inline(content)));
            i += 1;
            continue;
        }
        if is_horizontal_rule(trimmed) {
            blocks.push(Block::HorizontalRule);
            i += 1;
            continue;
        }
        if trimmed.starts_with('>') {
            let mut parts: Vec<&str> = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                parts.push(lines[i].trim_start().trim_start_matches('>').trim());
                i += 1;
            }
            blocks.push(Block::Blockquote(parse_inline(&parts.join(" "))));
            continue;
        }
        if let Some(item) = unordered_item(trimmed) {
            let mut items = vec![parse_inline(item)];
            i += 1;
            while i < lines.len() {
                match unordered_item(lines[i].trim()) {
                    Some(next) => {
                        items.push(parse_inline(next));
                        i += 1;
                    }
                    None => break,
                }
            }
            blocks.push(Block::UnorderedList(items));
            continue;
        }
        if let Some(item) = ordered_item(trimmed) {
            let mut items = vec![parse_inline(item)];
            i += 1;
            while i < lines.len() {
                match ordered_item(lines[i].trim()) {
                    Some(next) => {
                        items.push(parse_inline(next));
                        i += 1;
                    }
                    None => break,
                }
            }
            blocks.push(Block::OrderedList(items));
            continue;
        }
        // Paragraph: consume until a blank line or a line that starts a
        // block of its own, joining soft breaks with a single space.
        let mut parts: Vec<&str> = Vec::new();
        while i < lines.len() {
            let t = lines[i].trim();
            if t.is_empty() || starts_block(t) {
                break;
            }
            parts.push(t);
            i += 1;
        }
        blocks.push(Block::Paragraph(parse_inline(&parts.join(" "))));
    }
    blocks
}

/// Whether a nonblank line opens a block other than a paragraph.
fn starts_block(trimmed: &str) -> bool {
    trimmed.starts_with("```")
        || heading_of(trimmed).is_some()
        || is_horizontal_rule(trimmed)
        || trimmed.starts_with('>')
        || unordered_item(trimmed).is_some()
        || ordered_item(trimmed).is_some()
}

fn heading_of(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.starts_with(' ') && !rest.is_empty() {
        return None;
    }
    // ATX closing sequence: a trailing run of hashes preceded by a space.
    let mut content = rest.trim();
    while let Some(stripped) = content.strip_suffix('#') {
        if stripped.ends_with(' ') || stripped.is_empty() {
            content = stripped.trim_end();
        } else {
            break;
        }
    }
    Some((hashes as u8, content))
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|c| c == '-')
            || compact.chars().all(|c| c == '*')
            || compact.chars().all(|c| c == '_'))
}

fn unordered_item(trimmed: &str) -> Option<&str> {
    if let Some(rest) = trimmed.strip_prefix("- ") {
        Some(rest.trim())
    } else if let Some(rest) = trimmed.strip_prefix("* ") {
        Some(rest.trim())
    } else {
        None
    }
}

fn ordered_item(trimmed: &str) -> Option<&str> {
    let digits = trimmed.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let rest = &trimmed[digits..];
    rest.strip_prefix(". ").map(|s| s.trim())
}

/// Parses the inline markup of one line (or joined paragraph text).
pub fn parse_inline(text: &str) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::new();
    let mut buf = String::new();
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        // Image syntax: keep only the alt text, fetch nothing.
        if let Some(after) = rest.strip_prefix("![") {
            if let Some((label, _url, consumed)) = scan_link(after) {
                buf.push_str(&label);
                i += 2 + consumed;
                continue;
            }
        }
        if let Some(code) = rest.strip_prefix('`') {
            if let Some(end) = code.find('`') {
                push_text(&mut out, &mut buf);
                out.push(Inline::Code(code[..end].to_string()));
                i += 1 + end + 1;
                continue;
            }
        } else if let Some(strong) = rest.strip_prefix("**") {
            if let Some(end) = strong.find("**") {
                if end > 0 {
                    push_text(&mut out, &mut buf);
                    out.push(Inline::Strong(strong[..end].to_string()));
                    i += 2 + end + 2;
                    continue;
                }
            }
        } else if rest.starts_with('*') {
            if let Some(end) = rest[1..].find('*') {
                if end > 0 {
                    push_text(&mut out, &mut buf);
                    out.push(Inline::Emph(rest[1..1 + end].to_string()));
                    i += 1 + end + 1;
                    continue;
                }
            }
        } else if let Some(after) = rest.strip_prefix('[') {
            if let Some((label, url, consumed)) = scan_link(after) {
                if safe_url(&url) {
                    push_text(&mut out, &mut buf);
                    out.push(Inline::Link { text: label, url });
                } else {
                    // Unsafe scheme: the words stay, the target goes.
                    buf.push_str(&label);
                }
                i += 1 + consumed;
                continue;
            }
        }
        let ch = rest.chars().next().expect("scanner stays on a boundary");
        buf.push(ch);
        i += ch.len_utf8();
    }
    push_text(&mut out, &mut buf);
    out
}

fn push_text(out: &mut Vec<Inline>, buf: &mut String) {
    if !buf.is_empty() {
        out.push(Inline::Text(std::mem::take(buf)));
    }
}

/// Scans `label](url)` in the text just after an opening `[`. Returns the
/// label, the raw URL, and bytes consumed after the `[` (label, `](`,
/// URL and the balancing `)`), so nested parens in a URL close correctly.
/// Scan bounds for `[label](url)`: each failed `[` rescans its lookahead,
/// so an unbounded scan is quadratic on a paragraph full of unclosed
/// brackets — and rendered is the default view, so the freeze would hit
/// on open with no chance to switch to source. Past the bound the syntax
/// simply stays literal text.
const MAX_LINK_LABEL: usize = 1024;
const MAX_LINK_URL: usize = 2048;

fn scan_link(after_open: &str) -> Option<(String, String, usize)> {
    let close = after_open.find(']')?;
    if close > MAX_LINK_LABEL {
        return None;
    }
    let inner = after_open[close + 1..].strip_prefix('(')?;
    let mut depth = 1usize;
    for (idx, ch) in inner.char_indices() {
        if idx > MAX_LINK_URL {
            return None;
        }
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((
                        after_open[..close].to_string(),
                        inner[..idx].trim().to_string(),
                        close + 2 + idx + 1,
                    ));
                }
            }
            _ => {}
        }
    }
    None
}

fn safe_url(url: &str) -> bool {
    let url = url.trim();
    url.starts_with("http://")
        || url.starts_with("https://")
        || url.starts_with("mailto:")
        || url.starts_with('#')
        || url.starts_with('/')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Inline {
        Inline::Text(s.to_string())
    }

    #[test]
    fn headings_and_paragraphs() {
        assert_eq!(
            parse_blocks("# Title\n\nHello world."),
            vec![
                Block::Heading(1, vec![text("Title")]),
                Block::Paragraph(vec![text("Hello world.")]),
            ]
        );
        // No space after the hashes: not a heading.
        assert_eq!(
            parse_blocks("#nope"),
            vec![Block::Paragraph(vec![text("#nope")])]
        );
        assert_eq!(
            parse_blocks("###### deep\n\n####### seven"),
            vec![
                Block::Heading(6, vec![text("deep")]),
                Block::Paragraph(vec![text("####### seven")]),
            ]
        );
    }

    #[test]
    fn soft_line_breaks_join_one_paragraph_and_blank_lines_split() {
        assert_eq!(
            parse_blocks("line one\nline two\n\nnext"),
            vec![
                Block::Paragraph(vec![text("line one line two")]),
                Block::Paragraph(vec![text("next")]),
            ]
        );
        assert!(parse_blocks("").is_empty());
        assert!(parse_blocks("\n\n  \n").is_empty());
    }

    #[test]
    fn fenced_code_keeps_lines_literal() {
        assert_eq!(
            parse_blocks("```rust\nlet x = \"**not bold**\";\n```"),
            vec![Block::CodeBlock("let x = \"**not bold**\";".to_string())]
        );
        // Unclosed fence runs to end of input.
        assert_eq!(
            parse_blocks("```\na\nb"),
            vec![Block::CodeBlock("a\nb".to_string())]
        );
    }

    #[test]
    fn lists_quotes_and_rules() {
        assert_eq!(
            parse_blocks("- one\n- two\n\n1. first\n2. second\n\n> quoted\n\n---"),
            vec![
                Block::UnorderedList(vec![vec![text("one")], vec![text("two")]]),
                Block::OrderedList(vec![vec![text("first")], vec![text("second")]]),
                Block::Blockquote(vec![text("quoted")]),
                Block::HorizontalRule,
            ]
        );
    }

    #[test]
    fn inline_code_emph_strong_and_links() {
        assert_eq!(
            parse_inline("a `x=1` **bold** *soft* [site](https://example.com) end"),
            vec![
                text("a "),
                Inline::Code("x=1".to_string()),
                text(" "),
                Inline::Strong("bold".to_string()),
                text(" "),
                Inline::Emph("soft".to_string()),
                text(" "),
                Inline::Link {
                    text: "site".to_string(),
                    url: "https://example.com".to_string(),
                },
                text(" end"),
            ]
        );
    }

    #[test]
    fn unsafe_link_schemes_degrade_to_link_text() {
        assert_eq!(
            parse_inline("[click](javascript:alert(1))"),
            vec![text("click")]
        );
        assert_eq!(
            parse_inline("[rel](/docs/x.md)"),
            vec![Inline::Link {
                text: "rel".to_string(),
                url: "/docs/x.md".to_string(),
            }]
        );
    }

    #[test]
    fn unclosed_delimiters_and_html_are_literal_text() {
        assert_eq!(parse_inline("a **open"), vec![text("a **open")]);
        assert_eq!(parse_inline("a `open"), vec![text("a `open")]);
        assert_eq!(
            parse_inline("<b>not bold</b>"),
            vec![text("<b>not bold</b>")]
        );
        assert_eq!(parse_inline("[broken]( "), vec![text("[broken]( ")]);
    }

    #[test]
    fn overlong_link_label_degrades_to_literal_text() {
        // A pathological paragraph of unclosed `[x](` must not rescan to
        // end-of-input per bracket (quadratic freeze on open, rendered
        // being the default): scans are bounded, excess stays literal.
        let label = "a".repeat(2000);
        let src = format!("[{label}](https://example.com)");
        assert_eq!(parse_inline(&src), vec![text(&src)]);
    }

    #[test]
    fn image_syntax_shows_only_alt_text() {
        assert_eq!(
            parse_inline("![a chart](https://example.com/x.png)"),
            vec![text("a chart")]
        );
    }
}
