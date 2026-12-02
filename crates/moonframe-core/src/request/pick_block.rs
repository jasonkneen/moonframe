//! `app:pick-block`: the user picks one block of what the window shows, for
//! a mod (a capture, a quote): a text element, or a part of a markdown
//! document (a paragraph, a heading, a list, one list item, a quote, one
//! table cell...), and the mod hears what it holds, whole.
//!
//! The pointer frames the top-level block under it; ↓ and ↑ step through
//! the parts inside it (a list's items, a table's cells, a quote's
//! paragraphs), highlighted. Enter or a click takes it; Escape leaves.

use {
    super::APP,
    crate::{Data, Error, with_fields},
    std::collections::BTreeMap,
};

/// The longest `text` or `markdown` an answer carries, in bytes: a string a
/// mod can send on.
const MAX_BLOCK: usize = crate::read::MAX_DOCUMENT;

/// `app:pick-block`'s request: what the mod hears back.
#[derive(Clone, Debug, PartialEq)]
pub struct PickBlock {
    pub reply: Data,
}

/// The block the user took.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickedBlock {
    /// `text` (a `ui.text`), or a markdown block's: `paragraph`, `heading`,
    /// `list`, `list-item`, `quote`, `table`, `table-cell`, `code`,
    /// `definition`, `math`, `html`, `break`.
    pub kind: &'static str,
    /// A heading's level, 1 to 6.
    pub level: Option<u8>,
    /// Its whole text, as the window shows it.
    pub text: String,
    /// A markdown block's source.
    pub markdown: Option<String>,
    /// The mod that drew it.
    pub owner: String,
}

impl PickBlock {
    /// The message `reply` becomes: `picked = true` with the block, or
    /// `picked = false` when the user left with Escape.
    pub fn answer(&self, picked: Option<PickedBlock>) -> Data {
        let Some(picked) = picked else {
            return with_fields(
                &self.reply,
                BTreeMap::from([("picked".to_owned(), Data::Bool(false))]),
            );
        };
        let fields = [
            ("picked", Some(Data::Bool(true))),
            ("kind", Some(Data::from(picked.kind))),
            (
                "level",
                picked.level.map(|level| Data::Integer(level.into())),
            ),
            ("text", Some(Data::String(cut(picked.text)))),
            (
                "markdown",
                picked.markdown.map(|source| Data::String(cut(source))),
            ),
            ("mod", Some(Data::String(picked.owner))),
        ]
        .into_iter()
        .filter_map(|(key, value)| Some((key.to_owned(), value?)))
        .collect();
        with_fields(&self.reply, fields)
    }
}

/// `text` cut to [`MAX_BLOCK`] bytes, on a character's edge.
fn cut(mut text: String) -> String {
    if text.len() > MAX_BLOCK {
        let mut end = MAX_BLOCK;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// `{ reply }`.
pub(super) fn pick_block(msg: &Data) -> Result<PickBlock, Error> {
    let fail = |problem: &str| Error::new(format!("`{APP}pick-block`: {problem}"));
    let Data::Map(fields) = msg else {
        return Err(fail(
            "takes { reply = <msg> }: what the mod hears with the block",
        ));
    };
    if let Some(key) = fields.keys().find(|key| key.as_str() != "reply") {
        return Err(fail(&format!("unknown key `{key}`; it takes reply")));
    }
    let reply = fields
        .get("reply")
        .cloned()
        .ok_or_else(|| fail("needs `reply`: what the mod hears with the block"))?;
    Ok(PickBlock { reply })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, Data)]) -> Data {
        Data::Map(
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
        )
    }

    fn field(msg: &Data, key: &str) -> Option<Data> {
        match msg {
            Data::Map(map) => map.get(key).cloned(),
            _ => None,
        }
    }

    #[test]
    fn a_pick_needs_a_reply_and_takes_nothing_else() {
        assert_eq!(
            pick_block(&map(&[("reply", Data::from("took"))])),
            Ok(PickBlock {
                reply: Data::from("took")
            })
        );
        for (bad, said) in [
            (map(&[]), "needs `reply`"),
            (
                map(&[("reply", Data::Nil), ("deep", Data::Bool(true))]),
                "unknown key `deep`",
            ),
            (Data::from("took"), "takes {"),
        ] {
            let error = pick_block(&bad).unwrap_err().to_string();
            assert!(error.contains(said), "{error}");
        }
    }

    #[test]
    fn the_answer_carries_the_block_whole_or_says_none_was_taken() {
        let asked = PickBlock {
            reply: Data::from("took"),
        };
        let taken = asked.answer(Some(PickedBlock {
            kind: "list-item",
            level: None,
            text: "Ship the acme release".into(),
            markdown: Some("- Ship the **acme** release".into()),
            owner: "notes".into(),
        }));
        assert_eq!(field(&taken, "msg"), Some(Data::from("took")));
        assert_eq!(field(&taken, "picked"), Some(Data::Bool(true)));
        assert_eq!(field(&taken, "kind"), Some(Data::from("list-item")));
        assert_eq!(
            field(&taken, "text"),
            Some(Data::from("Ship the acme release"))
        );
        assert_eq!(
            field(&taken, "markdown"),
            Some(Data::from("- Ship the **acme** release"))
        );
        assert_eq!(field(&taken, "mod"), Some(Data::from("notes")));
        assert_eq!(field(&taken, "level"), None);
        let left = asked.answer(None);
        assert_eq!(field(&left, "picked"), Some(Data::Bool(false)));
        assert_eq!(field(&left, "text"), None);
    }

    #[test]
    fn long_text_is_cut_on_a_characters_edge() {
        let cut = cut("é".repeat(MAX_BLOCK));
        assert!(cut.len() <= MAX_BLOCK);
        assert!(cut.chars().all(|c| c == 'é'));
    }
}
