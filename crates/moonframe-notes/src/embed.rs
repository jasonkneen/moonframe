//! Resolving Obsidian-style embeds (`![[Note]]`, `![[Note#Heading]]`,
//! `![[Note#^block]]`, `![[Note|summary]]`) to their rendered Markdown slice.

use {
    crate::{
        Error, Vault,
        parse::{self, BlockKind, EmbedMode},
    },
    serde::Serialize,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ResolvedEmbed {
    pub path: String,
    pub title: String,
    pub mode: EmbedMode,
    pub heading: Option<String>,
    pub anchor: Option<String>,
    pub markdown: String,
}

impl Vault {
    /// Resolves an embed target (`"Note"`, `"Note#Section"`, `"Note#^a1b2"`)
    /// written inside `from`, with optional `display` (`Some("summary")` for
    /// `![[Note|summary]]`). Returns `Ok(None)` when the target note does not
    /// exist, or an error if the embed points at `from` itself (self-embed).
    pub fn resolve_embed(
        &self,
        target: &str,
        from: &str,
        display: Option<&str>,
    ) -> Result<Option<ResolvedEmbed>, Error> {
        let (note_part, anchor) = match target.split_once('#') {
            Some((name, anc)) => (
                name.trim(),
                Some(anc.trim().to_string()).filter(|s| !s.is_empty()),
            ),
            None => (target.trim(), None),
        };
        let Some(resolved_path) = self.index.resolve_path(note_part, from)? else {
            return Ok(None);
        };
        if resolved_path == from && anchor.is_none() {
            return Err(Error::Invalid(format!(
                "cannot embed {resolved_path} inside itself"
            )));
        }
        let source = self.read(&resolved_path)?;
        let parsed = parse::parse(&resolved_path, &source);
        let mode = EmbedMode::from_parts(anchor.as_deref(), display);

        let (heading, block_anchor, markdown) = match mode {
            EmbedMode::Full => (None, None, parsed.body.trim().to_string()),
            EmbedMode::Section => {
                let heading = anchor.clone().unwrap_or_default();
                let Some(body) = parse::section_body(&source, &heading) else {
                    return Ok(None);
                };
                (Some(heading), None, body.to_string())
            },
            EmbedMode::Block => {
                let id = anchor
                    .as_deref()
                    .and_then(|a| a.strip_prefix('^'))
                    .unwrap_or("");
                let blocks = parse::split_blocks(&source);
                let Some(block) = blocks.into_iter().find(|b| b.anchor.as_deref() == Some(id))
                else {
                    return Ok(None);
                };
                let cleaned = block
                    .text
                    .trim_end()
                    .strip_suffix(&format!("^{id}"))
                    .map(str::trim_end)
                    .unwrap_or(&block.text)
                    .to_string();
                (None, Some(id.to_string()), cleaned)
            },
            EmbedMode::Summary => {
                let mut parts = Vec::new();
                if let Some(desc) = parsed
                    .props
                    .get("description")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    parts.push(desc.to_string());
                }
                let blocks = parse::split_blocks(&source);
                if let Some(opening) = blocks.into_iter().find(|b| {
                    matches!(
                        b.kind,
                        BlockKind::Paragraph | BlockKind::Quote | BlockKind::List
                    )
                }) {
                    let cleaned = match &opening.anchor {
                        Some(id) => opening
                            .text
                            .trim_end()
                            .strip_suffix(&format!("^{id}"))
                            .map(str::trim_end)
                            .unwrap_or(&opening.text)
                            .to_string(),
                        None => opening.text,
                    };
                    if !parts.iter().any(|p| p == &cleaned) {
                        parts.push(cleaned);
                    }
                }
                (None, None, parts.join("\n\n"))
            },
        };

        Ok(Some(ResolvedEmbed {
            path: resolved_path,
            title: parsed.title,
            mode,
            heading,
            anchor: block_anchor,
            markdown,
        }))
    }
}
