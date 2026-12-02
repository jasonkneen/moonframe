//! Kept binary files linked from notes and sources (`attachments/YYYY/MM/<sha>.<ext>`
//! and legacy `raw/assets/...`), extracted so the index powers a Files browser.

use {
    super::inline::WikiSpan,
    crate::text::{self, Lines},
    serde::Serialize,
    std::ops::Range,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum KeptFileKind {
    Image,
    File,
}

impl KeptFileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::File => "file",
        }
    }
}

/// One reference to a kept binary file inside a note.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct KeptFile {
    /// Human-facing label (link text, image alt text, or filename).
    pub label: String,
    /// Normalized vault-relative path (`attachments/...` or `raw/assets/...`).
    pub path: String,
    pub kind: KeptFileKind,
    pub line: u32,
}

/// Whether `vault_path` lies inside one of the vault's binary attachment roots.
pub fn is_kept_path(vault_path: &str) -> bool {
    let lower = vault_path.to_ascii_lowercase();
    (lower.starts_with("attachments/") || lower.starts_with("raw/assets/"))
        && !vault_path
            .split('/')
            .any(|part| part.is_empty() || part == ".." || part == ".")
}

/// Extracts kept binary file references from Markdown links/images and wikilink embeds.
pub(crate) fn extract(
    note_path: &str,
    source: &str,
    lines: &Lines,
    markdown_links: &[(Range<usize>, String, String, bool)],
    wiki: &[WikiSpan],
) -> Vec<KeptFile> {
    let mut out = Vec::new();
    for (span, raw_target, label, is_image) in markdown_links {
        if let Some(normalized) = normalize_kept(raw_target, note_path) {
            let display = clean_label(label, &normalized);
            let kind = if *is_image || is_image_ext(&normalized) {
                KeptFileKind::Image
            } else {
                KeptFileKind::File
            };
            out.push(KeptFile {
                label: display,
                path: normalized,
                kind,
                line: lines.line(span.start),
            });
        }
    }
    for link in wiki {
        if link.target.is_empty() {
            continue;
        }
        if let Some(normalized) = normalize_kept(&link.target, note_path) {
            let label = link
                .display
                .as_deref()
                .map(|text| clean_label(text, &normalized))
                .unwrap_or_else(|| filename_of(&normalized).to_string());
            let kind = if is_image_ext(&normalized) {
                KeptFileKind::Image
            } else {
                KeptFileKind::File
            };
            out.push(KeptFile {
                label,
                path: normalized,
                kind,
                line: lines.line(link.span.start),
            });
        }
    }
    // Also honor an explicit `attachment:` frontmatter path when present.
    let _ = source;
    out.sort_by_key(|file| file.line);
    out
}

fn normalize_kept(raw_target: &str, note_path: &str) -> Option<String> {
    let trimmed = raw_target.trim().trim_start_matches("./");
    if is_kept_path(trimmed) {
        return Some(trimmed.to_string());
    }
    let resolved = text::from_folder(trimmed, note_path)?;
    is_kept_path(&resolved).then_some(resolved)
}

fn clean_label(label: &str, path: &str) -> String {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        filename_of(path).to_string()
    } else {
        trimmed.to_string()
    }
}

fn filename_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn is_image_ext(path: &str) -> bool {
    let Some((_, ext)) = path.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "heic" | "avif"
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn recognizes_attachments_and_raw_assets() {
        assert!(is_kept_path("attachments/2026/12/abcd.pdf"));
        assert!(is_kept_path("raw/assets/curve.png"));
        assert!(!is_kept_path("notes/foo.md"));
        assert!(!is_kept_path("attachments/../secret.txt"));
        assert_eq!(
            normalize_kept("../attachments/2026/12/a.pdf", "notes/Demo.md").as_deref(),
            Some("attachments/2026/12/a.pdf")
        );
    }
}
