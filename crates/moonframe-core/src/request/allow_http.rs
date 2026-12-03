//! `app:allow-http`: lets a provider with the `http` capability reach a
//! host the user gave, as a sign-in form does:
//! `{ provider = "chat-zulip", host = "chat.example.org", reply = { ... } }`.
//! `allow = false` takes it back. Only a provider whose provider.toml says
//! `[http] grants = true` takes one; the app keeps it for that provider
//! across launches. With `reply`, the mod hears the `host` as kept, or
//! `error`.

use {
    super::APP,
    crate::{Data, Error, with_fields},
    std::collections::BTreeMap,
};

/// Longest host (or address it is read from) a mod may give.
const MAX_HOST: usize = 2048;

/// A grant to give or take back. The app checks the provider and the host.
#[derive(Clone, Debug, PartialEq)]
pub struct AllowHttp {
    pub provider: String,
    /// A host name, or an http(s) address whose host is meant.
    pub host: String,
    /// False takes the grant back.
    pub allow: bool,
    pub reply: Option<Data>,
}

impl AllowHttp {
    /// The answer to send back, if the mod asked for one: the host as
    /// kept, or why not.
    pub fn answer(&self, done: Result<String, String>) -> Option<Data> {
        let reply = self.reply.as_ref()?;
        let field = match done {
            Ok(host) => ("host".to_owned(), Data::String(host)),
            Err(problem) => ("error".to_owned(), Data::String(problem)),
        };
        Some(with_fields(reply, BTreeMap::from([field])))
    }
}

/// `{ provider, host, allow, reply }`.
pub(super) fn allow_http(msg: &Data) -> Result<AllowHttp, Error> {
    let fail = |problem: &str| Error::new(format!("`{APP}allow-http`: {problem}"));
    let Data::Map(fields) = msg else {
        return Err(fail(
            "takes { provider = <name>, host = <host or address>, allow = <bool>?, reply = <msg>? }",
        ));
    };
    if let Some(key) = fields
        .keys()
        .find(|key| !matches!(key.as_str(), "provider" | "host" | "allow" | "reply"))
    {
        return Err(fail(&format!(
            "unknown key `{key}`; it takes provider, host, allow and reply"
        )));
    }
    let text = |key: &str| match fields.get(key) {
        Some(Data::String(text)) if !text.is_empty() && text.len() <= MAX_HOST => Ok(text.clone()),
        _ => Err(fail(&format!("needs `{key}`, a string"))),
    };
    let allow = match fields.get("allow") {
        None | Some(Data::Nil) => true,
        Some(Data::Bool(allow)) => *allow,
        Some(_) => return Err(fail("`allow` is true or false")),
    };
    Ok(AllowHttp {
        provider: text("provider")?,
        host: text("host")?,
        allow,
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
    fn a_grant_names_a_provider_and_a_host() {
        let grant = allow_http(&map(&[
            ("provider", Data::from("chat")),
            ("host", Data::from("chat.example.org")),
            ("reply", map(&[("signed", Data::Bool(true))])),
        ]))
        .unwrap();
        assert_eq!(
            (grant.provider.as_str(), grant.host.as_str(), grant.allow),
            ("chat", "chat.example.org", true)
        );
        assert_eq!(
            grant.answer(Ok("chat.example.org".to_owned())),
            Some(map(&[
                ("signed", Data::Bool(true)),
                ("host", Data::from("chat.example.org")),
            ]))
        );
        assert_eq!(
            grant.answer(Err("no".to_owned())),
            Some(map(&[
                ("signed", Data::Bool(true)),
                ("error", Data::from("no"))
            ]))
        );
        let revoke = allow_http(&map(&[
            ("provider", Data::from("chat")),
            ("host", Data::from("chat.example.org")),
            ("allow", Data::Bool(false)),
        ]))
        .unwrap();
        assert!(!revoke.allow);
        assert_eq!(revoke.answer(Ok(String::new())), None, "no reply asked");
        for (msg, problem) in [
            (Data::from("chat"), "takes {"),
            (map(&[("host", Data::from("x"))]), "needs `provider`"),
            (map(&[("provider", Data::from("x"))]), "needs `host`"),
            (
                map(&[
                    ("provider", Data::from("x")),
                    ("host", Data::from("y")),
                    ("allow", Data::from("yes")),
                ]),
                "`allow` is",
            ),
            (
                map(&[
                    ("provider", Data::from("x")),
                    ("host", Data::from("y")),
                    ("port", Data::Integer(1)),
                ]),
                "unknown key `port`",
            ),
        ] {
            let error = allow_http(&msg).unwrap_err().to_string();
            assert!(error.contains(problem), "{error}");
        }
    }
}
