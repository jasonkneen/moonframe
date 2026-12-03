//! A request as a provider asks for it, checked, and its answer as the
//! provider sees it.
//!
//! ```json
//! { "method": "POST", "url": "https://api.example.com/v1/messages",
//!   "headers": { "Authorization": "Bearer …", "Content-Type": "application/json" },
//!   "body": "{\"text\":\"hi\"}", "timeout": 30, "tag": "post" }
//! ```
//!
//! `body` is text; `body_base64` carries bytes instead. The answer is
//! `{ status, url, headers, body }` (`body_base64` when the body is not
//! UTF-8), with header names in lower case and repeats joined (`, `, or a
//! line break for `set-cookie`).

use {
    base64::Engine,
    serde::Deserialize,
    std::{collections::BTreeMap, time::Duration},
};

/// Most bytes a request's body may have, and a response's.
pub(super) const MAX_BODY: usize = 1024 * 1024;
pub(super) const MAX_RESPONSE: usize = 4 * 1024 * 1024;
/// Most request headers, and their bytes all told.
const MAX_HEADERS: usize = 64;
const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Longest address.
const MAX_URL: usize = 8 * 1024;
/// Longest `tag`.
const MAX_TAG: usize = 128;

/// Headers the host sets or that only make sense hop to hop: a provider
/// naming one is refused, not quietly overruled.
const HOST_HEADERS: &[&str] = &[
    // keep-sorted start
    "connection",
    "content-length",
    "expect",
    "host",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    // keep-sorted end
];

const METHODS: &[&str] = &[
    // keep-sorted start
    "DELETE", "GET", "HEAD", "OPTIONS", "PATCH", "POST", "PUT",
    // keep-sorted end
];

/// How long a request may take, by default and at most: `fetch` holds
/// the provider meanwhile, `send` does not, so it may wait out a long poll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Timeouts {
    pub(super) default: Duration,
    pub(super) most: Duration,
}

pub(super) const FETCH: Timeouts = Timeouts {
    default: Duration::from_secs(20),
    most: Duration::from_secs(30),
};
pub(super) const SEND: Timeouts = Timeouts {
    default: Duration::from_secs(30),
    most: Duration::from_secs(300),
};
/// A stream runs until the server ends it, up to an hour.
pub(super) const STREAM: Timeouts = Timeouts {
    default: Duration::from_secs(600),
    most: Duration::from_secs(3600),
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    #[serde(default)]
    method: Option<String>,
    url: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    body_base64: Option<String>,
    /// Seconds.
    #[serde(default)]
    timeout: Option<f64>,
    /// Handed back with `send`'s answer, to tell answers apart.
    #[serde(default)]
    tag: Option<String>,
    /// How `stream` splits the body: `sse` (the default) or `lines`.
    #[serde(default)]
    format: Option<String>,
}

/// How `stream` splits a body into the messages it sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Format {
    // keep-sorted start
    /// Each line, as newline-delimited JSON or a log is.
    Lines,
    /// Server-sent events: each event's `event`, `data` and `id`.
    Sse,
    // keep-sorted end
}

/// A request to make, checked.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Request {
    pub(super) method: String,
    pub(super) url: String,
    /// The address's host, as [`crate::host_name`] gives it.
    pub(super) host: String,
    pub(super) headers: Vec<(String, String)>,
    pub(super) body: Vec<u8>,
    pub(super) timeout: Duration,
    pub(super) tag: Option<String>,
    /// `stream`'s; none for the other methods.
    pub(super) format: Option<Format>,
}

impl Request {
    pub(super) fn read(args: &str, timeouts: Timeouts) -> Result<Self, String> {
        let args: Args =
            serde_json::from_str(args).map_err(|error| format!("http's arguments: {error}"))?;
        let method = args.method.as_deref().unwrap_or("GET").to_ascii_uppercase();
        if !METHODS.contains(&method.as_str()) {
            return Err(format!(
                "`method` is one of {}, not `{method}`",
                METHODS.join(", ")
            ));
        }
        if args.url.len() > MAX_URL {
            return Err(format!("`url` is longer than {MAX_URL} bytes"));
        }
        let url = url::Url::parse(&args.url).map_err(|error| format!("`url`: {error}"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err("`url` must be an https (or http) address".to_owned());
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(
                "`url` may not carry a user name or password; send an `Authorization` header"
                    .to_owned(),
            );
        }
        let host = crate::host_name(url.as_str())?;
        let headers = headers(args.headers)?;
        let body = match (args.body, args.body_base64) {
            (Some(_), Some(_)) => {
                return Err("give `body` or `body_base64`, not both".to_owned());
            },
            (Some(text), None) => text.into_bytes(),
            (None, Some(encoded)) => base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|error| format!("`body_base64`: {error}"))?,
            (None, None) => Vec::new(),
        };
        if body.len() > MAX_BODY {
            return Err(format!("the body is larger than {MAX_BODY} bytes"));
        }
        let timeout = match args.timeout {
            None => timeouts.default,
            Some(seconds) if seconds >= 1.0 && seconds <= timeouts.most.as_secs_f64() => {
                Duration::from_secs_f64(seconds)
            },
            Some(_) => {
                return Err(format!(
                    "`timeout` is 1 to {} seconds",
                    timeouts.most.as_secs()
                ));
            },
        };
        if args.tag.as_ref().is_some_and(|tag| tag.len() > MAX_TAG) {
            return Err(format!("`tag` is at most {MAX_TAG} bytes"));
        }
        Ok(Self {
            method,
            url: url.into(),
            host,
            headers,
            body,
            timeout,
            tag: args.tag,
            format: match (args.format.as_deref(), timeouts == STREAM) {
                (None | Some("sse"), true) => Some(Format::Sse),
                (Some("lines"), true) => Some(Format::Lines),
                (Some(other), true) => {
                    return Err(format!("`format` is `sse` or `lines`, not `{other}`"));
                },
                (None, false) => None,
                (Some(_), false) => return Err("`format` is for `stream`".to_owned()),
            },
        })
    }
}

/// Request headers as a provider gave them, checked: none of the host's
/// own, names that are names, values without line breaks.
pub(super) fn headers(given: BTreeMap<String, String>) -> Result<Vec<(String, String)>, String> {
    if given.len() > MAX_HEADERS
        || given
            .iter()
            .map(|(name, value)| name.len() + value.len())
            .sum::<usize>()
            > MAX_HEADER_BYTES
    {
        return Err(format!(
            "`headers`: at most {MAX_HEADERS}, of {MAX_HEADER_BYTES} bytes all told"
        ));
    }
    let mut headers = Vec::with_capacity(given.len());
    for (name, value) in given {
        let lower = name.to_ascii_lowercase();
        if HOST_HEADERS.contains(&lower.as_str()) || lower.starts_with("sec-websocket-") {
            return Err(format!("the header `{name}` is the host's to set"));
        }
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        {
            return Err(format!("`{name}` is not a header name"));
        }
        if value.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
            return Err(format!("the header `{name}` has a line break in its value"));
        }
        headers.push((name, value));
    }
    Ok(headers)
}

/// Longest `tag`, for the other requests that take one.
pub(super) const TAG_MOST: usize = MAX_TAG;

/// What came back.
#[derive(Debug, PartialEq)]
pub(super) struct Answer {
    pub(super) status: u16,
    /// Where it ended up, after redirects.
    pub(super) url: String,
    pub(super) headers: Vec<(String, String)>,
    pub(super) body: Vec<u8>,
}

impl Answer {
    pub(super) fn json(self) -> serde_json::Value {
        let mut headers = serde_json::Map::new();
        for (name, value) in self.headers {
            let name = name.to_ascii_lowercase();
            let joint = if name == "set-cookie" {
                "\n"
            } else {
                ", "
            };
            match headers.get_mut(&name) {
                Some(serde_json::Value::String(had)) => {
                    had.push_str(joint);
                    had.push_str(&value);
                },
                _ => {
                    headers.insert(name, value.into());
                },
            }
        }
        let mut answer = serde_json::json!({
            "status": self.status,
            "url": self.url,
            "headers": headers,
        });
        match String::from_utf8(self.body) {
            Ok(text) => answer["body"] = text.into(),
            Err(bytes) => {
                answer["body_base64"] = base64::engine::general_purpose::STANDARD
                    .encode(bytes.into_bytes())
                    .into();
            },
        }
        answer
    }
}
