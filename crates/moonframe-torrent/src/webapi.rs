//! qBittorrent's Web API, served by Riptide's own engine, so Sonarr,
//! Radarr, Prowlarr, autobrr and cross-seed talk to Riptide as they talk to
//! qBittorrent. It listens on loopback only (`api_port` in provider.toml) and
//! needs a sign-in with `api_password`; it does not start without one.
//!
//! A web page in a browser can reach a loopback port too, so a request whose
//! `Host` is not this loopback address and port is refused (DNS rebinding),
//! as is one whose `Origin` or `Referer` names another site (cross-site
//! requests). Session IDs are 256 random bits from the system, and the
//! password and IDs are compared in constant time. The API may change less
//! than the app: no network settings (the VPN guard owns them) and no save
//! paths (torrents go to their category's folder).
//!
//! Each request is handed to the provider's thread, which owns the engine,
//! and answered from there.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

/// The largest request read: a .torrent or a few.
const BODY: usize = 32 * 1024 * 1024;

/// One request, for the provider to answer.
pub(crate) struct Call {
    pub method: String,
    /// From `/api/v2/`, with its query.
    pub path: String,
    pub form: Vec<(String, String)>,
    /// `(field, file name, bytes)` of a multipart upload.
    pub files: Vec<(String, String, Vec<u8>)>,
    pub cookie: Option<String>,
    /// `Host`, and `Origin` or `Referer` when sent.
    pub host: String,
    pub origin: Option<String>,
    pub reply: Sender<Answer>,
}

pub(crate) struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
    pub json: bool,
    /// A session cookie to set (after a sign-in).
    pub cookie: Option<String>,
}

impl Answer {
    pub(crate) fn text(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into().into_bytes(),
            json: false,
            cookie: None,
        }
    }
}

/// Listen on `127.0.0.1:port`; calls come out of the receiver. Returns the
/// port bound (useful with 0) too.
pub(crate) fn serve(port: u16) -> Result<(Receiver<Call>, u16), String> {
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
        .map_err(|e| format!("cannot listen on port {port}: {e}"))?;
    let bound = listener.local_addr().map_err(|e| e.to_string())?.port();
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("riptide-webapi".to_owned())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let sender = sender.clone();
                let _ = thread::Builder::new()
                    .name("riptide-webapi-call".to_owned())
                    .spawn(move || handle(stream, &sender));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok((receiver, bound))
}

fn handle(stream: TcpStream, calls: &Sender<Call>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let mut writer = match stream.try_clone() {
        Ok(writer) => writer,
        Err(_) => return,
    };
    let answer = match read(stream) {
        Ok(Some((call, reply))) => {
            if calls.send(call).is_err() {
                Answer::text(503, "Riptide is stopping")
            } else {
                reply
                    .recv_timeout(Duration::from_secs(30))
                    .unwrap_or_else(|_| Answer::text(504, "Riptide did not answer"))
            }
        },
        Ok(None) => return,
        Err(problem) => Answer::text(400, problem),
    };
    let reason = match answer.status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        415 => "Unsupported Media Type",
        _ => "Error",
    };
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Length: {}\r\nContent-Type: {}\r\nConnection: close\r\n",
        answer.status,
        answer.body.len(),
        if answer.json {
            "application/json"
        } else {
            "text/plain; charset=UTF-8"
        }
    );
    if let Some(cookie) = answer.cookie {
        head.push_str(&format!(
            "Set-Cookie: SID={cookie}; HttpOnly; SameSite=Strict; path=/\r\n"
        ));
    }
    head.push_str("\r\n");
    let _ = writer.write_all(head.as_bytes());
    let _ = writer.write_all(&answer.body);
}

type Request = (Call, Receiver<Answer>);

fn read(stream: TcpStream) -> Result<Option<Request>, String> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
        return Ok(None);
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let target = parts.next().unwrap_or("").to_owned();
    let mut length = 0usize;
    let mut content_type = String::new();
    let mut cookie = None;
    let mut host = String::new();
    let mut origin = None;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).map_err(|e| e.to_string())?;
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse().map_err(|_| "a bad Content-Length")?,
            "content-type" => content_type = value.to_owned(),
            "host" => host = value.to_ascii_lowercase(),
            "origin" | "referer" => {
                // The scheme and authority, without the path.
                let site = value.splitn(4, '/').take(3).collect::<Vec<_>>().join("/");
                origin = Some(site.to_ascii_lowercase());
            },
            "cookie" => {
                cookie = value
                    .split(';')
                    .filter_map(|pair| pair.trim().split_once('='))
                    .find(|(key, _)| *key == "SID" || key.starts_with("QBT_SID"))
                    .map(|(_, sid)| sid.to_owned());
            },
            _ => {},
        }
    }
    if length > BODY {
        return Err("too large".to_owned());
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).map_err(|e| e.to_string())?;
    let Some(path) = target.strip_prefix("/api/v2/") else {
        return Err("Riptide serves only /api/v2/".to_owned());
    };
    let (form, files) = if content_type.starts_with("multipart/form-data") {
        let boundary = content_type
            .split(';')
            .find_map(|part| part.trim().strip_prefix("boundary="))
            .map(|b| b.trim_matches('"').to_owned())
            .ok_or("a multipart body with no boundary")?;
        multipart(&body, &boundary)
    } else {
        (urlencoded(&String::from_utf8_lossy(&body)), Vec::new())
    };
    let (reply, answer) = mpsc::channel();
    Ok(Some((
        Call {
            method,
            path: path.to_owned(),
            form,
            files,
            cookie,
            host,
            origin,
            reply,
        },
        answer,
    )))
}

/// `a=1&b=x%20y`, as pairs.
pub(crate) fn urlencoded(text: &str) -> Vec<(String, String)> {
    text.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(key), decode(value))
        })
        .collect()
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => match u8::from_str_radix(&text[i + 1..i + 3], 16) {
                Ok(byte) => {
                    out.push(byte);
                    i += 2;
                },
                Err(_) => out.push(b'%'),
            },
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A multipart body's fields and files.
pub(crate) fn multipart(
    body: &[u8],
    boundary: &str,
) -> (Vec<(String, String)>, Vec<(String, String, Vec<u8>)>) {
    let delimiter = format!("--{boundary}").into_bytes();
    let mut form = Vec::new();
    let mut files = Vec::new();
    let mut rest = body;
    while let Some(start) = find(rest, &delimiter) {
        rest = &rest[start + delimiter.len()..];
        if rest.starts_with(b"--") {
            break;
        }
        let rest_part = rest.strip_prefix(b"\r\n").unwrap_or(rest);
        let Some(end) = find(rest_part, &delimiter) else {
            break;
        };
        let part = &rest_part[..end];
        let part = part.strip_suffix(b"\r\n").unwrap_or(part);
        if let Some(split) = find(part, b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&part[..split]);
            let content = &part[split + 4..];
            let disposition = headers
                .lines()
                .find(|line| line.to_ascii_lowercase().starts_with("content-disposition"))
                .unwrap_or("");
            let attribute = |key: &str| {
                disposition
                    .split(';')
                    .filter_map(|piece| piece.trim().strip_prefix(&format!("{key}=")))
                    .map(|value| value.trim_matches('"').to_owned())
                    .next()
            };
            let name = attribute("name").unwrap_or_default();
            match attribute("filename") {
                Some(file) => files.push((name, file, content.to_vec())),
                None => form.push((name, String::from_utf8_lossy(content).into_owned())),
            }
        }
        rest = &rest_part[end..];
    }
    (form, files)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Signed-in sessions and the password that opens one.
pub(crate) struct Gate {
    pub password: String,
    /// The port served, to know this server's own `Host`.
    pub port: u16,
    pub sessions: Vec<String>,
}

impl Gate {
    /// Whether `host` is this server: loopback at its port.
    fn ours(&self, host: &str) -> bool {
        let port = self.port;
        [
            format!("127.0.0.1:{port}"),
            format!("localhost:{port}"),
            format!("[::1]:{port}"),
        ]
        .iter()
        .any(|ours| ours == host)
    }
}

/// `a == b` without returning early at the first difference.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

/// 256 random bits from the system, as hex.
fn session_id() -> Option<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Fields the API may not set: where files go (torrents go to their
/// category's folder).
const FORBIDDEN_FIELDS: &[&str] = &[
    "savepath",
    "savePath",
    "save_path",
    "downloadPath",
    "download_path",
];

/// Answer one call with the engine: qBittorrent's own replies, 403 until
/// signed in, and 403 to other sites and other names for this server.
pub(crate) fn answer(client: &mut crate::qbit::Client, gate: &mut Gate, call: &Call) -> Answer {
    use crate::qbit::Failure;
    if !gate.ours(&call.host) {
        return Answer::text(403, "Forbidden: not this server's address");
    }
    if let Some(origin) = &call.origin
        && !origin
            .strip_prefix("http://")
            .is_some_and(|host| gate.ours(host))
    {
        return Answer::text(403, "Forbidden: another site");
    }
    let route = call.path.split('?').next().unwrap_or("");
    if route == "auth/login" {
        let given = call
            .form
            .iter()
            .find(|(k, _)| k == "password")
            .map_or("", |(_, v)| v.as_str());
        if !same(&gate.password, given) {
            return Answer::text(200, "Fails.");
        }
        let Some(sid) = session_id() else {
            return Answer::text(500, "no randomness");
        };
        gate.sessions.push(sid.clone());
        let excess = gate.sessions.len().saturating_sub(64);
        gate.sessions.drain(..excess);
        return Answer {
            status: 200,
            body: b"Ok.".to_vec(),
            json: false,
            cookie: Some(sid),
        };
    }
    let signed_in = call
        .cookie
        .as_ref()
        .is_some_and(|sid| gate.sessions.iter().any(|ours| same(ours, sid)));
    if !signed_in {
        return Answer::text(403, "Forbidden");
    }
    // Network settings are the VPN guard's and the user's.
    if route == "app/setPreferences" {
        return Answer::text(403, "Riptide's settings are changed in Riptide");
    }
    let form: Vec<(&str, &str)> = call
        .form
        .iter()
        .filter(|(k, _)| !FORBIDDEN_FIELDS.contains(&k.as_str()))
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let result = if call.method == "POST" && route == "torrents/add" {
        let files: Vec<(&str, &str, &[u8])> = call
            .files
            .iter()
            .map(|(n, f, b)| (n.as_str(), f.as_str(), b.as_slice()))
            .collect();
        client
            .post_multipart(route, &form, &files)
            .map(|text| (text, false))
    } else if call.method == "POST" {
        client.post_form(route, &form).map(|text| (text, false))
    } else if matches!(route, "app/version" | "app/webapiVersion") {
        client.get_text(route).map(|text| (text, false))
    } else {
        client
            .get_json(&call.path)
            .map(|value| (value.to_string(), true))
    };
    match result {
        Ok((body, json)) => Answer {
            status: 200,
            body: body.into_bytes(),
            json,
            cookie: None,
        },
        Err(Failure::Status(status)) => Answer::text(status, "Not Found"),
        Err(Failure::Refused(status, reason)) => Answer::text(status, reason),
        Err(failure) => Answer::text(400, failure.to_string()),
    }
}
