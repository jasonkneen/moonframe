//! Lossless block and `##` section structure over plain Markdown bodies.
//!
//! Works on any Obsidian/Markdown file with or without `^block-id` anchors.
//! Anchors are minted lazily (4 hex characters with at least one `a-f`,
//! matching Obsidian's convention) only when a block is referenced or edited
//! structurally.

use {
    super::{frontmatter, inline},
    crate::{Error, text::Lines},
    serde::Serialize,
    std::ops::Range,
    unicode_normalization::UnicodeNormalization,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockKind {
    Heading,
    Paragraph,
    List,
    Quote,
    Code,
    Footnote,
    Other,
}

/// One logical block in a note's body, with its exact byte range in `source`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DocumentBlock {
    pub kind: BlockKind,
    pub anchor: Option<String>,
    /// Byte span of the block in the full note source (excluding trailing newline).
    pub range: Range<usize>,
    /// 1-based starting line number in the full note source.
    pub line: u32,
    /// Enclosing `##` section title, if any.
    pub section: Option<String>,
    /// Raw Markdown text of the block (without trailing newline).
    pub text: String,
}

/// A `##` section in a note's body, from its heading line to the next `##` or `#` heading (or EOF).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Section {
    pub title: String,
    pub level: u8,
    /// Byte offset where the `## Title` line begins.
    pub start: usize,
    /// Byte offset immediately after the heading line's newline (or `end` if none).
    pub body_start: usize,
    /// Exclusive byte offset where the section ends.
    pub end: usize,
    /// 1-based line number of the heading.
    pub line: u32,
}

/// Normalizes a section title for case- and Unicode-insensitive comparison
/// (the same way `[[Note#Heading]]` and `![[Note#Heading]]` match headings).
pub fn section_key(title: &str) -> String {
    title.nfkc().collect::<String>().trim().to_lowercase()
}

/// `%% ... %%` comment ranges outside fenced code, whose headings are not structure.
fn hidden_comments(source: &str) -> Vec<Range<usize>> {
    if !source.contains("%%") {
        return Vec::new();
    }
    let lines = Lines::new(source);
    let mut code = inline::Mask::default();
    let mut line_no = 1;
    while line_no <= lines.count() {
        let Some(fence) = fence_marker(lines.text(source, line_no)) else {
            line_no += 1;
            continue;
        };
        let start = lines.start(line_no);
        let mut end_line = line_no;
        line_no += 1;
        while line_no <= lines.count() {
            end_line = line_no;
            line_no += 1;
            if closes_fence(lines.text(source, end_line), fence) {
                break;
            }
        }
        code.add(start..line_end_offset(source, &lines, end_line));
    }
    code.seal();
    inline::comments(source, &code)
}

/// Splits `source`'s body (after frontmatter) into logical Markdown blocks.
pub fn split_blocks(source: &str) -> Vec<DocumentBlock> {
    let lines = Lines::new(source);
    let comments = hidden_comments(source);
    let hidden = |offset: usize| comments.iter().any(|range| range.contains(&offset));
    let heading_at = |line_no: u32| {
        let raw = lines.text(source, line_no);
        if hidden(lines.start(line_no)) {
            return None;
        }
        parse_atx_heading(raw)
    };
    let start_offset = frontmatter::find(source).map_or(0, |fenced| fenced.body_start);
    let mut blocks = Vec::new();
    let mut current_section: Option<String> = None;

    let mut line_no = if start_offset == 0 {
        1
    } else {
        lines.line(start_offset)
    };
    let total = lines.count();

    while line_no <= total {
        let line_start = lines.start(line_no);
        if line_start < start_offset {
            line_no += 1;
            continue;
        }
        let raw = lines.text(source, line_no);
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            line_no += 1;
            continue;
        }

        // Fenced code block.
        if let Some(fence) = fence_marker(raw) {
            let block_start = line_start;
            let first_line = line_no;
            let mut end_line = line_no;
            line_no += 1;
            while line_no <= total {
                let candidate = lines.text(source, line_no);
                end_line = line_no;
                line_no += 1;
                if closes_fence(candidate, fence) {
                    break;
                }
            }
            // A code block's anchor sits on its own line after the closing fence.
            let mut anchor = None;
            if line_no <= total {
                let next = lines.text(source, line_no);
                if next.trim_start().starts_with('^')
                    && let Some(id) = inline::anchor(next)
                {
                    anchor = Some(id.to_string());
                    end_line = line_no;
                    line_no += 1;
                }
            }
            let block_end = line_end_offset(source, &lines, end_line);
            let text = source[block_start..block_end].to_string();
            blocks.push(DocumentBlock {
                kind: BlockKind::Code,
                anchor,
                range: block_start..block_end,
                line: first_line,
                section: current_section.clone(),
                text,
            });
            continue;
        }

        // ATX heading.
        if let Some((level, title)) = heading_at(line_no) {
            let block_end = line_end_offset(source, &lines, line_no);
            let anchor = inline::anchor(raw).map(str::to_string);
            let clean_title = match &anchor {
                Some(id) => title
                    .strip_suffix(&format!("^{id}"))
                    .map(str::trim)
                    .unwrap_or(&title)
                    .to_string(),
                None => title,
            };
            if level <= 2 {
                current_section = if level == 2 {
                    Some(clean_title)
                } else {
                    None
                };
            }
            blocks.push(DocumentBlock {
                kind: BlockKind::Heading,
                anchor,
                range: line_start..block_end,
                line: line_no,
                section: current_section.clone(),
                text: source[line_start..block_end].to_string(),
            });
            line_no += 1;
            continue;
        }

        // Footnote definition `[^label]: ...`.
        if is_footnote_def(raw) {
            let block_start = line_start;
            let first_line = line_no;
            let mut end_line = line_no;
            line_no += 1;
            while line_no <= total {
                let next = lines.text(source, line_no);
                if next.starts_with("  ") || next.starts_with('\t') {
                    end_line = line_no;
                    line_no += 1;
                } else {
                    break;
                }
            }
            let block_end = line_end_offset(source, &lines, end_line);
            blocks.push(DocumentBlock {
                kind: BlockKind::Footnote,
                anchor: None,
                range: block_start..block_end,
                line: first_line,
                section: current_section.clone(),
                text: source[block_start..block_end].to_string(),
            });
            continue;
        }

        // Blockquote run.
        if trimmed.starts_with('>') {
            let block_start = line_start;
            let first_line = line_no;
            let mut end_line = line_no;
            line_no += 1;
            while line_no <= total {
                let next = lines.text(source, line_no);
                if next.trim().starts_with('>') {
                    end_line = line_no;
                    line_no += 1;
                } else {
                    break;
                }
            }
            let block_end = line_end_offset(source, &lines, end_line);
            let anchor = inline::anchor(lines.text(source, end_line)).map(str::to_string);
            blocks.push(DocumentBlock {
                kind: BlockKind::Quote,
                anchor,
                range: block_start..block_end,
                line: first_line,
                section: current_section.clone(),
                text: source[block_start..block_end].to_string(),
            });
            continue;
        }

        // List item (each top-level list item with its indented children is one block).
        if is_list_line(raw) {
            let block_start = line_start;
            let first_line = line_no;
            let base_indent = indent_len(raw);
            let mut end_line = line_no;
            line_no += 1;
            while line_no <= total {
                let next = lines.text(source, line_no);
                if next.trim().is_empty() {
                    break;
                }
                if indent_len(next) > base_indent {
                    end_line = line_no;
                    line_no += 1;
                } else {
                    break;
                }
            }
            let block_end = line_end_offset(source, &lines, end_line);
            let anchor = inline::anchor(lines.text(source, end_line)).map(str::to_string);
            blocks.push(DocumentBlock {
                kind: BlockKind::List,
                anchor,
                range: block_start..block_end,
                line: first_line,
                section: current_section.clone(),
                text: source[block_start..block_end].to_string(),
            });
            continue;
        }

        // Thematic break / rule.
        if is_thematic_break(trimmed) {
            let block_end = line_end_offset(source, &lines, line_no);
            blocks.push(DocumentBlock {
                kind: BlockKind::Other,
                anchor: None,
                range: line_start..block_end,
                line: line_no,
                section: current_section.clone(),
                text: source[line_start..block_end].to_string(),
            });
            line_no += 1;
            continue;
        }

        // Paragraph run.
        let block_start = line_start;
        let first_line = line_no;
        let mut end_line = line_no;
        line_no += 1;
        while line_no <= total {
            let next = lines.text(source, line_no);
            let next_trimmed = next.trim();
            if next_trimmed.is_empty()
                || fence_marker(next).is_some()
                || heading_at(line_no).is_some()
                || is_footnote_def(next)
                || next_trimmed.starts_with('>')
                || is_list_line(next)
                || is_thematic_break(next_trimmed)
            {
                break;
            }
            end_line = line_no;
            line_no += 1;
        }
        let block_end = line_end_offset(source, &lines, end_line);
        let anchor = inline::anchor(lines.text(source, end_line)).map(str::to_string);
        blocks.push(DocumentBlock {
            kind: BlockKind::Paragraph,
            anchor,
            range: block_start..block_end,
            line: first_line,
            section: current_section.clone(),
            text: source[block_start..block_end].to_string(),
        });
    }

    blocks
}

/// All `##` sections in `source`, in document order.
pub fn sections(source: &str) -> Vec<Section> {
    let blocks = split_blocks(source);
    let mut out = Vec::new();
    let heading_positions: Vec<(usize, u8, String, usize, usize, u32)> = blocks
        .iter()
        .enumerate()
        .filter_map(|(idx, block)| {
            if block.kind != BlockKind::Heading {
                return None;
            }
            let (level, raw_title) = parse_atx_heading(&block.text)?;
            let title = match &block.anchor {
                Some(id) => raw_title
                    .strip_suffix(&format!("^{id}"))
                    .map(str::trim)
                    .unwrap_or(&raw_title)
                    .to_string(),
                None => raw_title,
            };
            let body_start = after_line_break(source, block.range.end);
            Some((idx, level, title, block.range.start, body_start, block.line))
        })
        .collect();

    for (pos, &(_, level, ref title, start, body_start, line)) in
        heading_positions.iter().enumerate()
    {
        if level != 2 {
            continue;
        }
        let end = heading_positions[pos + 1..]
            .iter()
            .find(|(_, next_level, ..)| *next_level <= 2)
            .map_or(source.len(), |(_, _, _, next_start, ..)| *next_start);
        out.push(Section {
            title: title.clone(),
            level,
            start,
            body_start: body_start.min(end),
            end,
            line,
        });
    }
    out
}

/// The body text of the `## <heading>` section (matched case-insensitively), trimmed.
pub fn section_body<'a>(source: &'a str, heading: &str) -> Option<&'a str> {
    let key = section_key(heading);
    let section = sections(source)
        .into_iter()
        .find(|section| section_key(&section.title) == key)?;
    Some(source[section.body_start..section.end].trim())
}

/// Mints a new 4-hex block ID unused in `taken` (at least one `a-f` letter,
/// matching Obsidian's convention), widening only if crowded.
pub fn new_block_id(taken: &[String]) -> String {
    for width in [4usize, 6, 8] {
        for _ in 0..32 {
            let hex = uuid::Uuid::new_v4().simple().to_string();
            let candidate = &hex[..width];
            if candidate.bytes().any(|b| (b'a'..=b'f').contains(&b))
                && !taken.iter().any(|existing| existing == candidate)
            {
                return candidate.to_string();
            }
        }
    }
    format!("a{}", &uuid::Uuid::new_v4().simple().to_string()[..7])
}

/// Ensures the block covering 1-based `line` has a `^id` anchor, minting one
/// lazily if absent. Returns `(updated_source, anchor_id)`.
pub fn ensure_block_anchor(source: &str, line: u32) -> Result<(String, String), Error> {
    let blocks = split_blocks(source);
    let taken: Vec<String> = blocks
        .iter()
        .filter_map(|block| block.anchor.clone())
        .collect();
    let target = blocks
        .iter()
        .find(|block| {
            let end_line = block.line + block.text.lines().count().saturating_sub(1) as u32;
            line >= block.line && line <= end_line
        })
        .ok_or_else(|| Error::Invalid(format!("no block at line {line}")))?;

    if let Some(existing) = &target.anchor {
        return Ok((source.to_string(), existing.clone()));
    }
    let id = new_block_id(&taken);
    let mut out = String::with_capacity(source.len() + id.len() + 2);
    out.push_str(&source[..target.range.end]);
    out.push_str(&anchor_suffix(&target.text, &id, newline_of(source)));
    out.push_str(&source[target.range.end..]);
    Ok((out, id))
}

/// Appends a Markdown block to `section` (creating `## <section>` if absent)
/// or to the end of the note when `section` is `None`. When `anchor` is
/// `Some(id)` and the block does not already carry one, appends ` ^<id>`.
pub fn append_block(
    source: &str,
    section: Option<&str>,
    markdown: &str,
    anchor: Option<&str>,
) -> String {
    let body = markdown.trim();
    let block = match anchor {
        Some(id) if inline::anchor(body.lines().last().unwrap_or("")).is_none() => {
            format!("{body}{}", anchor_suffix(body, id, newline_of(source)))
        },
        _ => body.to_string(),
    };
    let nl = newline_of(source);

    if let Some(heading) = section {
        let key = section_key(heading);
        if let Some(found) = sections(source)
            .into_iter()
            .find(|sec| section_key(&sec.title) == key)
        {
            let before = source[..found.end].trim_end_matches(['\r', '\n']);
            let after = &source[found.end..];
            let mut out = String::with_capacity(source.len() + block.len() + 8);
            out.push_str(before);
            out.push_str(nl);
            out.push_str(nl);
            out.push_str(&block);
            out.push_str(nl);
            if !after.is_empty() {
                out.push_str(nl);
                out.push_str(after);
            }
            return out;
        }
        // Section absent: append a new `## <heading>` at the end of the note.
        let mut out = source.trim_end_matches(['\r', '\n']).to_string();
        if !out.is_empty() {
            out.push_str(nl);
            out.push_str(nl);
        }
        out.push_str(&format!("## {heading}{nl}{nl}{block}{nl}"));
        return out;
    }

    let mut out = source.trim_end_matches(['\r', '\n']).to_string();
    if !out.is_empty() {
        out.push_str(nl);
        out.push_str(nl);
    }
    out.push_str(&block);
    out.push_str(nl);
    out
}

/// Replaces the block identified by `anchor` with `markdown`, preserving `^<anchor>`.
pub fn replace_block(source: &str, anchor: &str, markdown: &str) -> Result<String, Error> {
    let blocks = split_blocks(source);
    let target = blocks
        .iter()
        .find(|block| block.anchor.as_deref() == Some(anchor))
        .ok_or_else(|| Error::NotFound(format!("block ^{anchor}")))?;
    let trimmed = markdown.trim();
    let replacement = if inline::anchor(trimmed.lines().last().unwrap_or("")) == Some(anchor) {
        trimmed.to_string()
    } else {
        format!(
            "{trimmed}{}",
            anchor_suffix(trimmed, anchor, newline_of(source))
        )
    };
    let mut out = String::with_capacity(source.len() + replacement.len());
    out.push_str(&source[..target.range.start]);
    out.push_str(&replacement);
    out.push_str(&source[target.range.end..]);
    Ok(out)
}

/// Removes the block identified by `anchor`, collapsing any extra blank line left behind.
pub fn remove_block(source: &str, anchor: &str) -> Result<String, Error> {
    let blocks = split_blocks(source);
    let target = blocks
        .iter()
        .find(|block| block.anchor.as_deref() == Some(anchor))
        .ok_or_else(|| Error::NotFound(format!("block ^{anchor}")))?;
    let before = &source[..target.range.start];
    let after = &source[after_line_break(source, target.range.end)..];
    let nl = newline_of(source);
    let mut out = before.trim_end_matches(['\r', '\n']).to_string();
    let rest = after.trim_start_matches(['\r', '\n']);
    if !out.is_empty() && !rest.is_empty() {
        out.push_str(nl);
        out.push_str(nl);
        out.push_str(rest);
    } else if !out.is_empty() {
        out.push_str(nl);
    } else {
        out.push_str(rest);
    }
    Ok(out)
}

/// Replaces the body of `## <heading>` (or appends the section if absent),
/// leaving everything outside that section untouched.
pub fn replace_section(source: &str, heading: &str, body: &str) -> String {
    let nl = newline_of(source);
    let key = section_key(heading);
    let clean = body.trim();
    if let Some(found) = sections(source)
        .into_iter()
        .find(|sec| section_key(&sec.title) == key)
    {
        let head = source[..found.body_start].trim_end_matches(['\r', '\n']);
        let tail = source[found.end..].trim_start_matches(['\r', '\n']);
        let mut out = String::with_capacity(source.len() + clean.len() + 8);
        out.push_str(head);
        out.push_str(nl);
        if !clean.is_empty() {
            out.push_str(nl);
            out.push_str(clean);
            out.push_str(nl);
        }
        if !tail.is_empty() {
            out.push_str(nl);
            out.push_str(tail);
        }
        return out;
    }

    let mut out = source.trim_end_matches(['\r', '\n']).to_string();
    if !out.is_empty() {
        out.push_str(nl);
        out.push_str(nl);
    }
    out.push_str(&format!("## {heading}{nl}"));
    if !clean.is_empty() {
        out.push_str(nl);
        out.push_str(clean);
        out.push_str(nl);
    }
    out
}

/// Renames the `## <old_heading>` heading line to `## <new_heading>`.
/// Returns `None` if no matching `##` section exists.
pub fn rename_section_heading(
    source: &str,
    old_heading: &str,
    new_heading: &str,
) -> Option<String> {
    let key = section_key(old_heading);
    let found = sections(source)
        .into_iter()
        .find(|sec| section_key(&sec.title) == key)?;
    let line_end = source[found.start..found.body_start]
        .trim_end_matches(['\r', '\n'])
        .len()
        + found.start;
    let raw_line = &source[found.start..line_end];
    let anchor = inline::anchor(raw_line);
    let replacement = match anchor {
        Some(id) => format!("## {new_heading} ^{id}"),
        None => format!("## {new_heading}"),
    };
    let mut out = String::with_capacity(source.len() + new_heading.len());
    out.push_str(&source[..found.start]);
    out.push_str(&replacement);
    out.push_str(&source[line_end..]);
    Some(out)
}

/// What to append to `block` to anchor it: ` ^id` ending its last line, or, after
/// a fenced code block (where text on the closing fence would unclose it), `^id` on its own line.
fn anchor_suffix(block: &str, id: &str, nl: &str) -> String {
    let last = block.lines().last().unwrap_or("");
    let first = block.lines().next().unwrap_or("");
    match (fence_marker(first), fence_marker(last)) {
        (Some(open), Some(_)) if block.lines().count() > 1 && closes_fence(last, open) => {
            format!("{nl}^{id}")
        },
        _ => format!(" ^{id}"),
    }
}

fn newline_of(source: &str) -> &'static str {
    if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn line_end_offset(source: &str, lines: &Lines, line_no: u32) -> usize {
    let start = lines.start(line_no);
    let text = lines.text(source, line_no);
    start + text.len()
}

fn after_line_break(source: &str, offset: usize) -> usize {
    let rest = &source[offset..];
    if rest.starts_with("\r\n") {
        offset + 2
    } else if rest.starts_with('\n') {
        offset + 1
    } else {
        offset
    }
}

fn fence_marker(line: &str) -> Option<(u8, usize)> {
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    if indent > 3 {
        return None;
    }
    let first = *trimmed.as_bytes().first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = trimmed.bytes().take_while(|&b| b == first).count();
    (count >= 3).then_some((first, count))
}

fn closes_fence(line: &str, (marker, min_count): (u8, usize)) -> bool {
    let trimmed = line.trim_start();
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let count = trimmed.bytes().take_while(|&b| b == marker).count();
    count >= min_count && trimmed[count..].trim().is_empty()
}

fn parse_atx_heading(line: &str) -> Option<(u8, String)> {
    let trimmed = line.trim_start();
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let title = rest.trim().trim_end_matches('#').trim();
    Some((hashes as u8, title.to_string()))
}

fn is_footnote_def(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("[^") else {
        return false;
    };
    let Some((label, _)) = rest.split_once("]:") else {
        return false;
    };
    !label.is_empty() && !label.chars().any(char::is_whitespace)
}

fn is_list_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ ") {
        return true;
    }
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && (trimmed[digits..].starts_with(". ") || trimmed[digits..].starts_with(") "))
}

fn indent_len(line: &str) -> usize {
    line.bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .map(|b| {
            if b == b'\t' {
                4
            } else {
                1
            }
        })
        .sum()
}

fn is_thematic_break(trimmed: &str) -> bool {
    let non_space: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    non_space.len() >= 3
        && (non_space.bytes().all(|b| b == b'-')
            || non_space.bytes().all(|b| b == b'*')
            || non_space.bytes().all(|b| b == b'_'))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn splits_blocks_and_sections_losslessly() {
        let doc = "---\ntitle: Demo\n---\n\n# Demo\n\n## Article\n\nFirst para ^a1b2\n\n- bullet one\n  - nested\n\n## Notes\n\n> quoted line\n\n```rust\n## not a heading\n```\n";
        let blocks = split_blocks(doc);
        assert_eq!(blocks.len(), 7);
        assert_eq!(blocks[2].kind, BlockKind::Paragraph);
        assert_eq!(blocks[2].anchor.as_deref(), Some("a1b2"));
        assert_eq!(blocks[2].section.as_deref(), Some("Article"));
        assert_eq!(blocks[3].kind, BlockKind::List);
        assert!(blocks[3].text.contains("nested"));
        assert_eq!(blocks[6].kind, BlockKind::Code);

        let secs = sections(doc);
        assert_eq!(secs.len(), 2);
        assert_eq!(secs[0].title, "Article");
        assert_eq!(secs[1].title, "Notes");
        assert!(section_body(doc, "article").unwrap().contains("First para"));
    }

    #[test]
    fn lazy_block_anchors_and_block_mutations() {
        let doc = "# Title\n\nAlpha paragraph.\n\nBeta paragraph.\n";
        let (with_id, id) = ensure_block_anchor(doc, 3).unwrap();
        assert!(with_id.contains(&format!("Alpha paragraph. ^{id}")));
        let (same, id2) = ensure_block_anchor(&with_id, 3).unwrap();
        assert_eq!(id, id2);
        assert_eq!(with_id, same);

        let updated = replace_block(&with_id, &id, "Alpha revised.").unwrap();
        assert!(updated.contains(&format!("Alpha revised. ^{id}")));
        assert!(updated.contains("Beta paragraph."));

        let removed = remove_block(&updated, &id).unwrap();
        assert!(!removed.contains("Alpha revised."));
        assert!(removed.contains("Beta paragraph."));
    }

    #[test]
    fn append_replace_and_rename_sections() {
        let doc = "## Article\n\nSummary.\n\n## Notes\n\nOld note.\n";
        let appended = append_block(doc, Some("Notes"), "New note.", Some("c3d4"));
        assert!(appended.contains("Old note.\n\nNew note. ^c3d4"));

        let replaced = replace_section(&appended, "Article", "Fresh summary.");
        assert!(replaced.contains("## Article\n\nFresh summary.\n\n## Notes"));
        assert!(replaced.contains("New note. ^c3d4"));

        let renamed = rename_section_heading(&replaced, "Notes", "Log").unwrap();
        assert!(renamed.contains("## Log"));
        assert!(!renamed.contains("## Notes"));
    }

    #[test]
    fn code_block_anchors_sit_on_their_own_line() {
        let doc = "## Code\n\n```rust\nfn main() {}\n```\n\nAfter the code.\n";
        let (with_id, id) = ensure_block_anchor(doc, 4).unwrap();
        assert!(with_id.contains(&format!("```\n^{id}\n")), "{with_id}");
        let blocks = split_blocks(&with_id);
        let code = blocks.iter().find(|b| b.kind == BlockKind::Code).unwrap();
        assert_eq!(code.anchor.as_deref(), Some(id.as_str()));
        assert!(blocks.iter().any(|b| b.text == "After the code."));

        let replaced = replace_block(&with_id, &id, "```\nnew\n```").unwrap();
        assert!(replaced.contains(&format!("```\n^{id}")));
        assert!(replaced.contains("After the code."));
    }

    #[test]
    fn headings_inside_comments_are_not_sections() {
        let doc = "## Real\n\nText.\n\n%%\n## Changes\n%%\n\nHuman text.\n";
        let titles: Vec<String> = sections(doc).into_iter().map(|s| s.title).collect();
        assert_eq!(titles, vec!["Real"]);
        let updated = replace_section(doc, "Changes", "Generated.");
        assert!(updated.contains("Human text."));
        assert!(updated.contains("%%\n## Changes\n%%"));
    }
}
