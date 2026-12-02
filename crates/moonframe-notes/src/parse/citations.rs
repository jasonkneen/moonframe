//! GFM footnote citations: `[^1]: Author · [Title](https://...)` or
//! `[^1]: Capture · [[raw/2026-12-01-paper]]`, as well as plain footnotes.

use {
    super::inline::{Mask, wikilinks},
    crate::text::Lines,
    serde::Serialize,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Citation {
    pub label: String,
    pub raw: String,
    pub author: Option<String>,
    /// First wikilink target in the citation, if any.
    pub target: Option<String>,
    /// First `http://` or `https://` URL in the citation, if any.
    pub url: Option<String>,
    pub line: u32,
}

/// Extracts all footnote definitions outside masked regions (frontmatter, code, comments).
pub(crate) fn extract(source: &str, lines: &Lines, mask: &Mask) -> Vec<Citation> {
    let mut out = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for line_no in 1..=lines.count() {
        let start = lines.start(line_no);
        if mask.hides(start) {
            continue;
        }
        let line = lines.text(source, line_no);
        let Some(rest) = line.strip_prefix("[^") else {
            continue;
        };
        let Some((label, body)) = rest.split_once("]:") else {
            continue;
        };
        if label.is_empty()
            || label.chars().any(char::is_whitespace)
            || seen.iter().any(|existing| existing == label)
        {
            continue;
        }
        seen.push(label.to_string());
        let raw = body.trim().to_string();
        let author = parse_author(&raw);
        let target = wikilinks(&raw, &Mask::default())
            .into_iter()
            .next()
            .map(|link| link.target);
        let url = extract_url(&raw);
        out.push(Citation {
            label: label.to_string(),
            raw,
            author,
            target,
            url,
            line: line_no,
        });
    }
    out
}

/// Parses an MS-HUB style `Author · ...` prefix before the first middle dot `·`.
fn parse_author(raw: &str) -> Option<String> {
    let (head, _) = raw.split_once('·')?;
    let author = head.trim();
    if author.is_empty() || author.contains("[[") || author.contains("http") {
        return None;
    }
    Some(author.to_string())
}

fn extract_url(raw: &str) -> Option<String> {
    for scheme in ["https://", "http://"] {
        if let Some(at) = raw.find(scheme) {
            let tail = &raw[at..];
            let end = tail
                .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '>' | '"'))
                .unwrap_or(tail.len());
            let url = tail[..end].trim_end_matches(['.', ',', ';']);
            if url.len() > scheme.len() {
                return Some(url.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn extracts_structured_and_plain_footnotes() {
        let doc = "Claim[^1] and more[^2].\n\n[^1]: Capture · [[raw/2026-12-01-paper]]\n[^2]: Assistant · [Attention Is All You Need](https://arxiv.org/abs/1706.03762)\n";
        let lines = Lines::new(doc);
        let found = extract(doc, &lines, &Mask::default());
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].label, "1");
        assert_eq!(found[0].author.as_deref(), Some("Capture"));
        assert_eq!(found[0].target.as_deref(), Some("raw/2026-12-01-paper"));
        assert_eq!(found[0].url, None);

        assert_eq!(found[1].label, "2");
        assert_eq!(found[1].author.as_deref(), Some("Assistant"));
        assert_eq!(
            found[1].url.as_deref(),
            Some("https://arxiv.org/abs/1706.03762")
        );
    }
}
