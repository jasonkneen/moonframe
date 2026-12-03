//! A small client for qBittorrent's Web API (v2): sign in, then read. Every
//! answer has a deadline and a size cap, the password only ever travels in
//! the sign-in form, and the session cookie stays in memory.

use {
    serde_json::Value,
    std::{fmt, time::Duration},
};

/// The largest answer read, in bytes: a full `sync/maindata` of a few
/// thousand torrents is a few megabytes.
const LIMIT: u64 = 64 * 1024 * 1024;

/// Why a request gave nothing usable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    // keep-sorted start
    /// An answer that was too large or not what was expected.
    Body(String),
    /// The sign-in was refused, or a request needs one.
    Forbidden,
    /// No answer: the address is wrong, qBittorrent is not running, a
    /// timeout.
    Network(String),
    /// An action qBittorrent turned down, with its own short reason (a
    /// torrent it cannot read, a category that does not exist).
    Refused(u16, String),
    /// Any other status.
    Status(u16),
    // keep-sorted end
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Forbidden => write!(f, "qBittorrent refused the user name or password"),
            Self::Status(status) => write!(f, "qBittorrent answered {status}"),
            Self::Refused(status, reason) if reason.is_empty() => {
                write!(f, "qBittorrent refused it ({status})")
            },
            Self::Refused(_, reason) => write!(f, "qBittorrent refused it: {reason}"),
            Self::Network(problem) => write!(f, "cannot reach qBittorrent: {problem}"),
            Self::Body(problem) => write!(f, "unexpected answer from qBittorrent: {problem}"),
        }
    }
}

/// Where qBittorrent's Web UI is and who to sign in as.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Account {
    /// `http://host:port`, without a trailing slash.
    pub url: String,
    pub username: String,
    pub password: String,
}

/// A signed-in (or not yet) connection to one qBittorrent.
pub(crate) struct Remote {
    agent: ureq::Agent,
    account: Account,
    /// The session cookie from the last sign-in, as `name=value`
    /// (`SID` before qBittorrent 5, `QBT_SID_<port>` since).
    sid: Option<String>,
}

impl Remote {
    pub(crate) fn new(account: Account) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(3)))
            .timeout_global(Some(Duration::from_secs(10)))
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent(concat!("Riptide/", env!("CARGO_PKG_VERSION")))
            .build()
            .new_agent();
        Self {
            agent,
            account,
            sid: None,
        }
    }

    pub(crate) fn url(&self) -> &str {
        &self.account.url
    }

    /// No user name: ask without signing in.
    pub(crate) fn is_open(&self) -> bool {
        self.account.username.is_empty()
    }

    /// Sign in with the account's user name and password. A qBittorrent
    /// that lets this address in without one (its subnet whitelist, or
    /// localhost) answers without a cookie, which is fine too.
    pub(crate) fn login(&mut self) -> Result<(), Failure> {
        let url = format!("{}/api/v2/auth/login", self.account.url);
        let response = self
            .agent
            .post(&url)
            // qBittorrent checks these against its own address to stop
            // cross-site requests; ours is the same origin.
            .header("Referer", &self.account.url)
            .header("Origin", &self.account.url)
            .send_form([
                ("username", self.account.username.as_str()),
                ("password", self.account.password.as_str()),
            ])
            .map_err(|error| Failure::Network(error.to_string()))?;
        let status = response.status().as_u16();
        let sid = response
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find_map(sid_from_cookie);
        let body = read_text(response)?;
        // qBittorrent 4 answers 200 "Ok." (or "Fails."); 5.2 answers 204.
        match status {
            200 | 204 if body.trim() == "Ok." || sid.is_some() => {
                self.sid = sid;
                Ok(())
            },
            200 | 204 | 401 | 403 => Err(Failure::Forbidden),
            other => Err(Failure::Status(other)),
        }
    }

    /// GET `path` (from `/api/v2/`) as JSON, signing in again once when the
    /// session ran out.
    pub(crate) fn get_json(&mut self, path: &str) -> Result<Value, Failure> {
        let text = self.get_text(path)?;
        serde_json::from_str(&text).map_err(|error| Failure::Body(error.to_string()))
    }

    /// GET `path` (from `/api/v2/`) as text, signing in again once when the
    /// session ran out.
    pub(crate) fn get_text(&mut self, path: &str) -> Result<String, Failure> {
        match self.get_once(path) {
            Err(Failure::Forbidden) => {
                self.login()?;
                self.get_once(path)
            },
            other => other,
        }
    }

    /// POST a form to `path` (from `/api/v2/`), signing in again once when
    /// the session ran out. Returns the answer's text.
    pub(crate) fn post_form(
        &mut self,
        path: &str,
        form: &[(&str, &str)],
    ) -> Result<String, Failure> {
        match self.post_once(path, Body::Form(form)) {
            Err(Failure::Forbidden) => {
                self.login()?;
                self.post_once(path, Body::Form(form))
            },
            other => other,
        }
    }

    /// POST `multipart/form-data` to `path`: fields, then files as
    /// `(field, file name, bytes)`. For adding .torrent files.
    pub(crate) fn post_multipart(
        &mut self,
        path: &str,
        fields: &[(&str, &str)],
        files: &[(&str, &str, &[u8])],
    ) -> Result<String, Failure> {
        let (boundary, body) = multipart(fields, files);
        match self.post_once(path, Body::Multipart(&boundary, &body)) {
            Err(Failure::Forbidden) => {
                self.login()?;
                self.post_once(path, Body::Multipart(&boundary, &body))
            },
            other => other,
        }
    }

    fn post_once(&self, path: &str, body: Body<'_>) -> Result<String, Failure> {
        let url = format!("{}/api/v2/{path}", self.account.url);
        let mut request = self
            .agent
            .post(&url)
            .header("Referer", &self.account.url)
            .header("Origin", &self.account.url);
        if let Some(sid) = &self.sid {
            request = request.header("Cookie", sid);
        }
        let response = match body {
            Body::Form(form) => request.send_form(form.iter().copied()),
            Body::Multipart(boundary, bytes) => request
                .header(
                    "Content-Type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .send(bytes),
        }
        .map_err(|error| Failure::Network(error.to_string()))?;
        match response.status().as_u16() {
            200 | 202 | 204 => read_text(response),
            401 | 403 => Err(Failure::Forbidden),
            other => {
                let text = read_text(response).unwrap_or_default();
                Err(Failure::Refused(other, short(&text)))
            },
        }
    }

    /// GET `path` as bytes (a .torrent from `torrents/export`).
    #[cfg(feature = "native")]
    pub(crate) fn get_bytes(&mut self, path: &str) -> Result<Vec<u8>, Failure> {
        let fetch = |remote: &Self| -> Result<Vec<u8>, Failure> {
            let url = format!("{}/api/v2/{path}", remote.account.url);
            let mut request = remote
                .agent
                .get(&url)
                .header("Referer", &remote.account.url);
            if let Some(sid) = &remote.sid {
                request = request.header("Cookie", sid);
            }
            let response = request
                .call()
                .map_err(|error| Failure::Network(error.to_string()))?;
            match response.status().as_u16() {
                200 => response
                    .into_body()
                    .with_config()
                    .limit(LIMIT)
                    .read_to_vec()
                    .map_err(|error| Failure::Body(error.to_string())),
                401 | 403 => Err(Failure::Forbidden),
                other => Err(Failure::Status(other)),
            }
        };
        match fetch(self) {
            Err(Failure::Forbidden) => {
                self.login()?;
                fetch(self)
            },
            other => other,
        }
    }

    fn get_once(&self, path: &str) -> Result<String, Failure> {
        let url = format!("{}/api/v2/{path}", self.account.url);
        let mut request = self.agent.get(&url).header("Referer", &self.account.url);
        if let Some(sid) = &self.sid {
            request = request.header("Cookie", sid);
        }
        let response = request
            .call()
            .map_err(|error| Failure::Network(error.to_string()))?;
        match response.status().as_u16() {
            200 => read_text(response),
            401 | 403 => Err(Failure::Forbidden),
            other => Err(Failure::Status(other)),
        }
    }
}

fn read_text(response: ureq::http::Response<ureq::Body>) -> Result<String, Failure> {
    response
        .into_body()
        .with_config()
        .limit(LIMIT)
        .read_to_string()
        .map_err(|error| Failure::Body(error.to_string()))
}

/// The session cookie in a `Set-Cookie` header, as `name=value`: `SID`
/// before qBittorrent 5, `QBT_SID_<port>` since.
pub(crate) fn sid_from_cookie(header: &str) -> Option<String> {
    let pair = header.split(';').next()?.trim();
    let (name, value) = pair.split_once('=')?;
    let session = name == "SID" || name.starts_with("QBT_SID");
    (session && !value.is_empty()).then(|| pair.to_owned())
}

enum Body<'a> {
    Form(&'a [(&'a str, &'a str)]),
    Multipart(&'a str, &'a [u8]),
}

/// A `multipart/form-data` body and its boundary.
fn multipart(fields: &[(&str, &str)], files: &[(&str, &str, &[u8])]) -> (String, Vec<u8>) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let boundary = format!("riptide{nanos:x}");
    let mut body = Vec::new();
    for (name, value) in fields {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n")
                .as_bytes(),
        );
        body.extend_from_slice(value.as_bytes());
        body.extend_from_slice(b"\r\n");
    }
    for (name, file, bytes) in files {
        let file = file.replace(['"', '\r', '\n'], "_");
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{file}\"\r\nContent-Type: application/x-bittorrent\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    (boundary, body)
}

/// The first line of an answer, cut short: qBittorrent's reasons are one
/// line, and an HTML page is not worth showing.
fn short(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.starts_with('<') {
        return String::new();
    }
    line.chars().take(120).collect()
}

/// Where Riptide's torrents live: a qBittorrent over its Web API, or (with
/// the `native` feature) Riptide's own libtorrent engine, which answers the
/// same API in process, so everything above works with either.
pub(crate) enum Client {
    Remote(Remote),
    #[cfg(feature = "native")]
    Native(Box<crate::native::Native>),
}

impl Client {
    pub(crate) fn new(account: Account) -> Self {
        Self::Remote(Remote::new(account))
    }

    pub(crate) fn url(&self) -> &str {
        match self {
            Self::Remote(remote) => remote.url(),
            #[cfg(feature = "native")]
            Self::Native(_) => "native",
        }
    }

    /// The engine's name, for the window: qBittorrent, or Riptide's own.
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Remote(_) => "qBittorrent",
            #[cfg(feature = "native")]
            Self::Native(_) => "Riptide",
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        match self {
            Self::Remote(remote) => remote.is_open(),
            #[cfg(feature = "native")]
            Self::Native(_) => true,
        }
    }

    pub(crate) fn login(&mut self) -> Result<(), Failure> {
        match self {
            Self::Remote(remote) => remote.login(),
            #[cfg(feature = "native")]
            Self::Native(_) => Ok(()),
        }
    }

    pub(crate) fn get_json(&mut self, path: &str) -> Result<Value, Failure> {
        match self {
            Self::Remote(remote) => remote.get_json(path),
            #[cfg(feature = "native")]
            Self::Native(native) => native.get_json(path),
        }
    }

    pub(crate) fn get_text(&mut self, path: &str) -> Result<String, Failure> {
        match self {
            Self::Remote(remote) => remote.get_text(path),
            #[cfg(feature = "native")]
            Self::Native(native) => native.get_text(path),
        }
    }

    pub(crate) fn post_form(
        &mut self,
        path: &str,
        form: &[(&str, &str)],
    ) -> Result<String, Failure> {
        match self {
            Self::Remote(remote) => remote.post_form(path, form),
            #[cfg(feature = "native")]
            Self::Native(native) => native.post_form(path, form),
        }
    }

    pub(crate) fn post_multipart(
        &mut self,
        path: &str,
        fields: &[(&str, &str)],
        files: &[(&str, &str, &[u8])],
    ) -> Result<String, Failure> {
        match self {
            Self::Remote(remote) => remote.post_multipart(path, fields, files),
            #[cfg(feature = "native")]
            Self::Native(native) => native.post_multipart(path, fields, files),
        }
    }
}
