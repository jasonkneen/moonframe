//! Content-addressed binary attachments (`attachments/<YYYY>/<MM>/<sha256>.<ext>`,
//! gitignored and immutable) and Karpathy-style `raw/` companion source ingestion.

use {
    crate::{Error, Vault, parse, text, write::atomic_write},
    chrono::{Datelike, Utc},
    serde::Serialize,
    sha2::{Digest, Sha256},
    std::{
        fs,
        path::{Path, PathBuf},
    },
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StoredAttachment {
    /// Vault-relative path (`attachments/YYYY/MM/<sha256>.<ext>`).
    pub path: String,
    pub sha256: String,
    pub size: u64,
    pub ext: String,
    /// `true` when an identical content-addressed file already existed and was verified.
    pub reused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IngestedSource {
    /// Vault-relative path of the created immutable companion note (`raw/YYYY-MM-DD-<slug>.md`).
    pub source_path: String,
    pub attachment: StoredAttachment,
}

impl Vault {
    /// Stores `bytes` content-addressed under `attachments/<YYYY>/<MM>/<sha256>.<ext>`.
    /// Never overwrites an existing object: if the path exists, verifies its SHA-256
    /// matches (reusing it) and refuses if corrupt.
    pub fn store_attachment(
        &self,
        bytes: &[u8],
        original_name: &str,
        year_month: Option<(i32, u32)>,
    ) -> Result<StoredAttachment, Error> {
        store_attachment_at(&self.root, bytes, original_name, year_month)
    }

    /// Stores a binary in `attachments/YYYY/MM/<sha256>.<ext>` and creates an
    /// immutable companion Markdown source note under `raw/<date>-<slug>.md`
    /// so FTS5 and LLM agents can search, read, and cite it immediately.
    pub fn ingest_binary(
        &mut self,
        bytes: &[u8],
        original_name: &str,
        title: Option<&str>,
        mime: Option<&str>,
        extracted_text: Option<&str>,
        date: &str,
    ) -> Result<IngestedSource, Error> {
        let (stored, source_path, body) = prepare_ingest_source(
            &self.root,
            bytes,
            original_name,
            title,
            mime,
            extracted_text,
            date,
        )?;
        #[cfg(feature = "history")]
        self.create_as(&source_path, &body, crate::history::Actor::Capture)?;
        #[cfg(not(feature = "history"))]
        self.create(&source_path, &body)?;

        Ok(IngestedSource {
            source_path,
            attachment: stored,
        })
    }

    /// Safely resolves an indexed vault attachment (`attachments/...` or `raw/assets/...`)
    /// to its on-disk path. Returns `Ok(None)` if the path is outside attachment roots,
    /// not indexed as a kept file, or missing from disk.
    pub fn resolve_attachment(&self, rel_path: &str) -> Result<Option<PathBuf>, Error> {
        if !parse::is_kept_path(rel_path) {
            return Ok(None);
        }
        if !self.index.is_kept_file(rel_path)? {
            return Ok(None);
        }
        let disk = self.root.join(rel_path);
        Ok(disk.is_file().then_some(disk))
    }
}

pub(crate) fn store_attachment_at(
    root: &Path,
    bytes: &[u8],
    original_name: &str,
    year_month: Option<(i32, u32)>,
) -> Result<StoredAttachment, Error> {
    let sha256 = sha256_hex(bytes);
    let ext = normalize_extension(original_name);
    let (year, month) = year_month.unwrap_or_else(|| {
        let now = Utc::now();
        (now.year(), now.month())
    });
    let rel = format!("attachments/{year:04}/{month:02}/{sha256}.{ext}");
    let disk = root.join(&rel);
    let reused = if disk.is_file() {
        let existing = fs::read(&disk)?;
        if sha256_hex(&existing) != sha256 {
            return Err(Error::Invalid(format!(
                "existing attachment {rel} failed sha256 verification"
            )));
        }
        true
    } else {
        atomic_write(&disk, bytes)?;
        false
    };
    Ok(StoredAttachment {
        path: rel,
        sha256,
        size: bytes.len() as u64,
        ext,
        reused,
    })
}

pub(crate) fn prepare_ingest_source(
    root: &Path,
    bytes: &[u8],
    original_name: &str,
    title: Option<&str>,
    mime: Option<&str>,
    extracted_text: Option<&str>,
    date: &str,
) -> Result<(StoredAttachment, String, String), Error> {
    let ym = parse_year_month(date);
    let stored = store_attachment_at(root, bytes, original_name, ym)?;
    let display_title = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| file_stem(original_name));
    let slug = slugify(display_title);
    let prefix = if is_iso_date(date) {
        date.to_string()
    } else {
        Utc::now().format("%Y-%m-%d").to_string()
    };
    let mut source_path = format!("raw/{prefix}-{slug}.md");
    let mut n = 2;
    while root.join(&source_path).exists() {
        source_path = format!("raw/{prefix}-{slug}-{n}.md");
        n += 1;
    }

    let rel_link = format!("../{}", stored.path);
    let safe_label = escape_md_label(original_name);
    let embed_line = if is_image_ext(&stored.ext) {
        format!("![{safe_label}]({rel_link})")
    } else {
        format!("[{safe_label}]({rel_link})")
    };

    let mime_line = mime
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| format!("mime: {m}\n"))
        .unwrap_or_default();

    let mut body = format!(
        "---\ntype: source\nowner: source\ntitle: {}\ncreated: {prefix}\nattachment: {}\n{mime_line}sha256: {}\nsize: {}\n---\n\n{embed_line}\n",
        serde_json::to_string(display_title).unwrap_or_else(|_| format!("\"{display_title}\"")),
        stored.path,
        stored.sha256,
        stored.size,
    );
    if let Some(extracted) = extracted_text.map(str::trim).filter(|t| !t.is_empty()) {
        body.push_str("\n## Extracted text\n\n");
        body.push_str(extracted);
        body.push('\n');
    }

    Ok((stored, source_path, body))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn normalize_extension(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let ext = base
        .rsplit_once('.')
        .map(|(_, e)| e)
        .unwrap_or("bin")
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase();
    if ext.is_empty() {
        "bin".to_string()
    } else {
        ext
    }
}

fn file_stem(name: &str) -> &str {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    match base.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => base,
    }
}

fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 64 {
            break;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        format!("file-{}", text::ulid()[18..].to_ascii_lowercase())
    } else {
        trimmed.to_string()
    }
}

fn escape_md_label(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let mut out = String::with_capacity(base.len());
    for ch in base.chars() {
        if matches!(ch, '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn is_image_ext(ext: &str) -> bool {
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "heic" | "avif"
    )
}

fn is_iso_date(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

fn parse_year_month(date: &str) -> Option<(i32, u32)> {
    if !is_iso_date(date) {
        return None;
    }
    let year: i32 = date[0..4].parse().ok()?;
    let month: u32 = date[5..7].parse().ok()?;
    (1..=12).contains(&month).then_some((year, month))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn normalizes_extensions_and_slugs() {
        assert_eq!(normalize_extension("Paper.PDF"), "pdf");
        assert_eq!(normalize_extension("noext"), "bin");
        assert_eq!(
            slugify("Attention Is All You Need!"),
            "attention-is-all-you-need"
        );
    }
}
