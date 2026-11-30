//! `app:capture`: an area of the screen the user picks with the system's
//! crosshair, kept as a PNG in the image cache (where `ui.image` shows it),
//! and with `text = true` the words read in it on this machine. Answered
//! with `reply`: `{ path, width, height, text? }`, `{ cancelled = true }` when
//! the user pressed Escape, or `{ error }`.

use {
    super::APP,
    crate::{Data, Error, with_fields},
    std::collections::BTreeMap,
};

/// What `app:capture` asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct Capture {
    /// Read the text in it too (on this machine).
    pub text: bool,
    /// What the mod hears back.
    pub reply: Data,
}

/// How a capture ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Captured {
    /// The picture, in pixels, and its text when asked for.
    Taken {
        path: String,
        width: u32,
        height: u32,
        text: Option<String>,
    },
    /// The user pressed Escape, or picked nothing.
    Cancelled,
    Failed(String),
}

impl Capture {
    /// The message `reply` becomes for how it ended.
    pub fn answer(&self, captured: Captured) -> Data {
        let fields: BTreeMap<String, Data> = match captured {
            Captured::Taken {
                path,
                width,
                height,
                text,
            } => [
                ("path", Some(Data::String(path))),
                ("width", Some(Data::Integer(width.into()))),
                ("height", Some(Data::Integer(height.into()))),
                ("text", text.map(Data::String)),
            ]
            .into_iter()
            .filter_map(|(key, value)| Some((key.to_owned(), value?)))
            .collect(),
            Captured::Cancelled => BTreeMap::from([("cancelled".to_owned(), Data::Bool(true))]),
            Captured::Failed(error) => BTreeMap::from([("error".to_owned(), Data::String(error))]),
        };
        with_fields(&self.reply, fields)
    }
}

/// `{ text?, reply }`.
pub(super) fn capture(msg: &Data) -> Result<Capture, Error> {
    let fail = |problem: &str| Error::new(format!("`{APP}capture`: {problem}"));
    let usage = "takes { text = true, reply = <msg> }: the area the user picks, and its text";
    let Data::Map(fields) = msg else {
        return Err(fail(usage));
    };
    if let Some(key) = fields
        .keys()
        .find(|key| !matches!(key.as_str(), "text" | "reply"))
    {
        return Err(fail(&format!(
            "unknown key `{key}`; it takes text and reply"
        )));
    }
    let text = match fields.get("text") {
        None => false,
        Some(Data::Bool(text)) => *text,
        Some(_) => return Err(fail("`text` is true or false")),
    };
    let reply = fields
        .get("reply")
        .cloned()
        .ok_or_else(|| fail("needs `reply`: what the mod hears with the picture"))?;
    Ok(Capture { text, reply })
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

    #[test]
    fn a_capture_takes_text_and_needs_a_reply() {
        let asked = capture(&map(&[
            ("text", Data::Bool(true)),
            ("reply", Data::from("shot")),
        ]));
        assert_eq!(
            asked,
            Ok(Capture {
                text: true,
                reply: Data::from("shot")
            })
        );
        for (bad, said) in [
            (map(&[("text", Data::Bool(true))]), "needs `reply`"),
            (
                map(&[("reply", Data::Nil), ("area", Data::Bool(true))]),
                "unknown key `area`",
            ),
            (
                map(&[("text", Data::from("yes")), ("reply", Data::Nil)]),
                "true or false",
            ),
            (Data::Bool(true), "takes {"),
        ] {
            let error = capture(&bad).unwrap_err().to_string();
            assert!(error.contains(said), "{error}");
        }
    }

    #[test]
    fn the_answer_says_how_it_ended() {
        let asked = Capture {
            text: true,
            reply: Data::from("shot"),
        };
        let Data::Map(taken) = asked.answer(Captured::Taken {
            path: "/cache/images/captures/a.png".into(),
            width: 640,
            height: 480,
            text: Some("Acme".into()),
        }) else {
            panic!("a map")
        };
        assert_eq!(taken.get("msg"), Some(&Data::from("shot")));
        assert_eq!(taken.get("width"), Some(&Data::Integer(640)));
        assert_eq!(taken.get("text"), Some(&Data::from("Acme")));
        let Data::Map(cancelled) = asked.answer(Captured::Cancelled) else {
            panic!("a map")
        };
        assert_eq!(cancelled.get("cancelled"), Some(&Data::Bool(true)));
        assert!(!cancelled.contains_key("path"));
    }
}
