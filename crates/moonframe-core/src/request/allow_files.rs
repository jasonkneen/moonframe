//! `app:allow-files`: hands a provider with the `files` capability files
//! and folders the user picked (`app:pick`) or dropped for this mod:
//! `{ provider = "importer", paths = { "/Users/me/notes.md" }, reply = { ... } }`.
//! Only a mod the provider's `[files] grants` names may, and only paths the
//! user gave that mod: the app checks both. The provider may read them
//! until the app quits. With `reply`, the mod hears `paths` (as kept) or
//! `error`.

use {
    super::APP,
    crate::{Data, Error, with_fields},
    std::collections::BTreeMap,
};

/// Most paths one request hands over.
const MAX_PATHS: usize = 256;

/// Paths to hand a provider. The app checks the provider and each path.
#[derive(Clone, Debug, PartialEq)]
pub struct AllowFiles {
    pub provider: String,
    pub paths: Vec<String>,
    pub reply: Option<Data>,
}

impl AllowFiles {
    /// The answer to send back, if the mod asked for one: the paths as
    /// kept, or why not.
    pub fn answer(&self, done: Result<Vec<String>, String>) -> Option<Data> {
        let reply = self.reply.as_ref()?;
        let field = match done {
            Ok(paths) => (
                "paths".to_owned(),
                Data::List(paths.into_iter().map(Data::String).collect()),
            ),
            Err(problem) => ("error".to_owned(), Data::String(problem)),
        };
        Some(with_fields(reply, BTreeMap::from([field])))
    }
}

/// `{ provider, paths, reply }`.
pub(super) fn allow_files(msg: &Data) -> Result<AllowFiles, Error> {
    let fail = |problem: &str| Error::new(format!("`{APP}allow-files`: {problem}"));
    let Data::Map(fields) = msg else {
        return Err(fail(
            "takes { provider = <name>, paths = { <path>, ... }, reply = <msg>? }",
        ));
    };
    if let Some(key) = fields
        .keys()
        .find(|key| !matches!(key.as_str(), "provider" | "paths" | "reply"))
    {
        return Err(fail(&format!(
            "unknown key `{key}`; it takes provider, paths and reply"
        )));
    }
    let provider = match fields.get("provider") {
        Some(Data::String(name)) if !name.is_empty() => name.clone(),
        _ => return Err(fail("needs `provider`, a provider's name")),
    };
    let paths = match fields.get("paths") {
        Some(Data::List(paths)) if !paths.is_empty() && paths.len() <= MAX_PATHS => paths
            .iter()
            .map(|path| match path {
                Data::String(path) if !path.is_empty() => Ok(path.clone()),
                _ => Err(fail("`paths` are strings")),
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => {
            return Err(fail(&format!(
                "needs `paths`, a list of 1 to {MAX_PATHS} paths the user picked"
            )));
        },
    };
    Ok(AllowFiles {
        provider,
        paths,
        reply: fields
            .get("reply")
            .filter(|reply| **reply != Data::Nil)
            .cloned(),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn map(fields: &[(&str, Data)]) -> Data {
        Data::map(fields.iter().map(|(key, value)| (*key, value.clone())))
    }

    #[test]
    fn files_are_handed_to_a_provider_by_path() {
        let paths = Data::List(vec![Data::from("/a.md"), Data::from("/b")]);
        let request = allow_files(&map(&[
            ("provider", Data::from("importer")),
            ("paths", paths),
            ("reply", map(&[("handed", Data::Bool(true))])),
        ]))
        .unwrap();
        assert_eq!(request.paths, ["/a.md", "/b"]);
        assert_eq!(
            request.answer(Err("no".to_owned())),
            Some(map(&[
                ("handed", Data::Bool(true)),
                ("error", Data::from("no"))
            ]))
        );
        for (msg, problem) in [
            (Data::from("x"), "takes {"),
            (
                map(&[("paths", Data::List(vec![Data::from("/a")]))]),
                "needs `provider`",
            ),
            (map(&[("provider", Data::from("p"))]), "needs `paths`"),
            (
                map(&[
                    ("provider", Data::from("p")),
                    ("paths", Data::List(Vec::new())),
                ]),
                "needs `paths`",
            ),
            (
                map(&[
                    ("provider", Data::from("p")),
                    ("paths", Data::List(vec![Data::Integer(1)])),
                ]),
                "are strings",
            ),
        ] {
            let error = allow_files(&msg).unwrap_err().to_string();
            assert!(error.contains(problem), "{error}");
        }
    }
}
