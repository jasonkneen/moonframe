//! `app:selection`: what the app in front has selected, for a capture: its
//! text, and the HTML and RTF it copies, with the app (name, bundle id,
//! pid), its window's title and a browser's page address. `app:accessibility`
//! says whether the app may read it (macOS's Accessibility permission), and
//! can ask the user for it.

use {
    super::APP,
    crate::{Data, Error, with_fields},
    std::collections::BTreeMap,
};

/// The most text, HTML or RTF an answer carries, in bytes: text past it is
/// cut, HTML and RTF past it left out. A string a mod can send on, so the
/// three together stay within a message.
pub const MAX_SELECTION: usize = crate::read::MAX_DOCUMENT;
/// The longest window title, cut past it, and address, left out past it.
const MAX_TITLE: usize = 1024;
const MAX_URL: usize = 4096;

/// `app:selection`'s request: what the mod hears back.
#[derive(Clone, Debug, PartialEq)]
pub struct SelectionRequest {
    pub reply: Data,
}

/// `app:accessibility`'s request: whether to show the system's prompt.
#[derive(Clone, Debug, PartialEq)]
pub struct AccessibilityRequest {
    pub prompt: bool,
    pub reply: Data,
}

/// The app in front.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrontApp {
    pub name: String,
    pub bundle: Option<String>,
    pub pid: i64,
}

/// What the app in front had selected, and where.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrontSelection {
    pub app: FrontApp,
    /// Its focused window's title.
    pub title: Option<String>,
    /// A browser's page, or a document window's file.
    pub url: Option<String>,
    pub text: Option<String>,
    pub html: Option<String>,
    pub rtf: Option<String>,
    /// How it was read: `"copy"` (the app copied it) or `"accessibility"`
    /// (its selected text); `None` when nothing was selected.
    pub via: Option<&'static str>,
}

impl SelectionRequest {
    /// The message `reply` becomes: the selection, or `error`.
    pub fn answer(&self, found: Result<FrontSelection, String>) -> Data {
        let found = match found {
            Ok(found) => found,
            Err(error) => {
                return with_fields(
                    &self.reply,
                    BTreeMap::from([("error".to_owned(), Data::String(error))]),
                );
            },
        };
        let app = BTreeMap::from([
            ("name".to_owned(), Data::String(found.app.name)),
            ("pid".to_owned(), Data::Integer(found.app.pid)),
        ])
        .into_iter()
        .chain(
            found
                .app
                .bundle
                .map(|bundle| ("bundle".to_owned(), Data::String(bundle))),
        )
        .collect();
        let whole = |text: Option<String>| text.filter(|text| text.len() <= MAX_SELECTION);
        let fields = [
            ("app", Some(Data::Map(app))),
            (
                "title",
                found.title.map(|title| Data::String(cut(title, MAX_TITLE))),
            ),
            (
                "url",
                found
                    .url
                    .filter(|url| url.len() <= MAX_URL)
                    .map(Data::String),
            ),
            (
                "text",
                found
                    .text
                    .map(|text| Data::String(cut(text, MAX_SELECTION))),
            ),
            ("html", whole(found.html).map(Data::String)),
            ("rtf", whole(found.rtf).map(Data::String)),
            ("via", found.via.map(Data::from)),
        ]
        .into_iter()
        .filter_map(|(key, value)| Some((key.to_owned(), value?)))
        .collect();
        with_fields(&self.reply, fields)
    }
}

impl AccessibilityRequest {
    /// The message `reply` becomes.
    pub fn answer(&self, trusted: bool) -> Data {
        with_fields(
            &self.reply,
            BTreeMap::from([("trusted".to_owned(), Data::Bool(trusted))]),
        )
    }
}

/// `text` cut to `max` bytes, on a character's edge.
fn cut(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// The fields of `msg`, a table taking only `keys`.
fn fields<'a>(
    what: &str,
    msg: &'a Data,
    keys: &[&str],
    usage: &str,
) -> Result<&'a BTreeMap<String, Data>, Error> {
    let fail = |problem: &str| Error::new(format!("`{APP}{what}`: {problem}"));
    let Data::Map(fields) = msg else {
        return Err(fail(usage));
    };
    if let Some(key) = fields.keys().find(|key| !keys.contains(&key.as_str())) {
        return Err(fail(&format!(
            "unknown key `{key}`; it takes {}",
            keys.join(", ")
        )));
    }
    Ok(fields)
}

fn reply(what: &str, fields: &BTreeMap<String, Data>) -> Result<Data, Error> {
    fields
        .get("reply")
        .cloned()
        .ok_or_else(|| Error::new(format!("`{APP}{what}`: needs `reply`, what the mod hears")))
}

/// `{ reply }`.
pub(super) fn selection(msg: &Data) -> Result<SelectionRequest, Error> {
    let fields = fields("selection", msg, &["reply"], "takes { reply = <msg> }")?;
    Ok(SelectionRequest {
        reply: reply("selection", fields)?,
    })
}

/// `{ prompt?, reply }`.
pub(super) fn accessibility(msg: &Data) -> Result<AccessibilityRequest, Error> {
    let fields = fields(
        "accessibility",
        msg,
        &["prompt", "reply"],
        "takes { prompt = true, reply = <msg> }",
    )?;
    let prompt = match fields.get("prompt") {
        None => false,
        Some(Data::Bool(prompt)) => *prompt,
        Some(_) => {
            return Err(Error::new(format!(
                "`{APP}accessibility`: `prompt` is true or false"
            )));
        },
    };
    Ok(AccessibilityRequest {
        prompt,
        reply: reply("accessibility", fields)?,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
