//! A folder app, `ui.browser { folder = <path>, storage = <key>? }`: a local
//! folder's `index.html` in a web view under one strict policy, whatever
//! the folder holds:
//!
//! - It is served from the folder alone, through a scheme the host answers
//!   ([`SCHEME`]): no `file:` address, and nothing outside the folder
//!   (`..`, or a link leading out of it).
//! - Each response carries a Content-Security-Policy whose `sandbox` has no
//!   `allow-same-origin`, so the page runs in an opaque origin: it reaches
//!   neither the app, nor its storage, nor any other page. Scripts and
//!   stylesheets come from the folder only, inline style is allowed, and
//!   nothing connects anywhere (`connect-src 'none'`, `form-action 'none'`,
//!   no fonts). Requests the page makes in CORS mode (module scripts,
//!   `fetch`) are refused, as nothing answers them for an opaque origin.
//! - Its dialogs (`alert`, `confirm`) and downloads work.
//! - An opaque origin has no `localStorage`, so the host's script stands
//!   one in ([`storage_script`]). With `storage`, the host keeps what the
//!   page stores under that key for the mod, and gives it back next load.
//! - It navigates within the folder only; links elsewhere go nowhere.

#![cfg_attr(
    not(all(feature = "browser", any(target_os = "macos", windows))),
    allow(dead_code, reason = "only the native web views serve folder apps")
)]

use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};

/// The scheme a folder app is served through.
pub(crate) const SCHEME: &str = "moonframe-app";

/// Where a folder app's pages are, as each platform names a custom scheme:
/// WebKit takes it as it is, WebView2 as an `http` host.
#[cfg(not(windows))]
pub(crate) const ORIGIN: &str = "moonframe-app://app";
#[cfg(windows)]
pub(crate) const ORIGIN: &str = "http://moonframe-app.app";

/// The page a folder app opens on.
pub(crate) fn start() -> String {
    format!("{ORIGIN}/index.html")
}

/// The biggest file served, and the most a page may keep in storage.
const MAX_FILE: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_STORAGE: usize = 5 * 1024 * 1024;

/// The policy every response carries.
pub(crate) fn policy() -> String {
    format!(
        "sandbox allow-scripts allow-modals allow-downloads; \
         default-src 'none'; script-src {ORIGIN}; style-src {ORIGIN} 'unsafe-inline'; \
         img-src {ORIGIN} data: blob:; media-src {ORIGIN} data: blob:; font-src 'none'; \
         connect-src 'none'; form-action 'none'; frame-src 'none'; worker-src 'none'; \
         object-src 'none'; manifest-src 'none'; base-uri 'none'"
    )
}

/// Whether a folder app may go to `url`: a page of its folder, or a blank
/// page or a `blob:` it made (a download).
pub(crate) fn navigable(url: &str) -> bool {
    url == "about:blank"
        || url.starts_with("blob:")
        || url
            .strip_prefix(ORIGIN)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
}

/// What the host answers a folder app's request: a status, the content's
/// type, the body, and [`headers`] beside them.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) mime: &'static str,
    pub(crate) body: Vec<u8>,
}

/// The answer to a `method` request for `path` from the folder `root`.
pub(crate) fn respond(root: &Path, method: &str, path: &str) -> Answer {
    let missing = || Answer {
        status: 404,
        mime: "text/plain",
        body: Vec::new(),
    };
    if method != "GET" && method != "HEAD" {
        return Answer {
            status: 405,
            ..missing()
        };
    }
    let Some(file) = file(root, path) else {
        return missing();
    };
    match fs::read(&file) {
        Ok(body) => Answer {
            status: 200,
            mime: mime(&file),
            body,
        },
        Err(_) => missing(),
    }
}

/// The headers every answer carries: the policy, and no sniffing, referrer
/// or caching.
pub(crate) fn headers() -> [(&'static str, String); 4] {
    [
        ("Content-Security-Policy", policy()),
        ("X-Content-Type-Options", "nosniff".to_owned()),
        ("Referrer-Policy", "no-referrer".to_owned()),
        ("Cache-Control", "no-store".to_owned()),
    ]
}

/// The file `path` of an address names in `root`: none when it leads out
/// of the folder, even through a link, or is no file. A folder's own
/// address is its `index.html`.
pub(crate) fn file(root: &Path, path: &str) -> Option<PathBuf> {
    let path = decode(path)?;
    let mut inside = PathBuf::new();
    for part in Path::new(&path).components() {
        match part {
            Component::Normal(part) => inside.push(part),
            Component::RootDir | Component::CurDir => {},
            Component::ParentDir | Component::Prefix(_) => return None,
        }
    }
    if path.contains('\\') {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let mut found = root.join(&inside).canonicalize().ok()?;
    if found.is_dir() {
        found = found.join("index.html").canonicalize().ok()?;
    }
    let meta = found.metadata().ok()?;
    (found.starts_with(&root) && meta.is_file() && meta.len() <= MAX_FILE).then_some(found)
}

/// `path` with its `%xx` escapes undone; none for one that is not UTF-8 or
/// holds a NUL.
fn decode(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = path.get(index + 1..index + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    let text = String::from_utf8(out).ok()?;
    (!text.contains('\0')).then_some(text)
}

/// What a file is, by its extension.
fn mime(file: &Path) -> &'static str {
    let extension = file
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "txt" | "md" => "text/plain; charset=utf-8",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// What a page keeps in its `localStorage`.
pub(crate) type Stored = BTreeMap<String, String>;

/// The host's script for a folder app: a `localStorage` (and an empty
/// `sessionStorage`) standing in for the ones an opaque origin lacks,
/// holding `stored` to begin with. With `kept`, each change goes to the host
/// whole, to keep.
pub(crate) fn storage_script(stored: &Stored, kept: bool) -> String {
    let stored = serde_json::to_string(stored).unwrap_or_else(|_| "{}".to_owned());
    format!(
        "(() => {{\n\
         const make = (items, keep) => {{\n\
           const send = () => {{ if (keep && window.ipc) window.ipc.postMessage(JSON.stringify({{ storage: items }})); }};\n\
           const storage = {{\n\
             get length() {{ return Object.keys(items).length; }},\n\
             key(n) {{ return Object.keys(items)[n] ?? null; }},\n\
             getItem(key) {{ key = String(key); return Object.prototype.hasOwnProperty.call(items, key) ? items[key] : null; }},\n\
             setItem(key, value) {{ items[String(key)] = String(value); send(); }},\n\
             removeItem(key) {{ delete items[String(key)]; send(); }},\n\
             clear() {{ for (const key of Object.keys(items)) delete items[key]; send(); }},\n\
           }};\n\
           return storage;\n\
         }};\n\
         const local = make(Object.assign(Object.create(null), {stored}), {kept});\n\
         const session = make(Object.create(null), false);\n\
         try {{ Object.defineProperty(window, 'localStorage', {{ value: local, configurable: false }}); }} catch (_) {{}}\n\
         try {{ Object.defineProperty(window, 'sessionStorage', {{ value: session, configurable: false }}); }} catch (_) {{}}\n\
         }})();"
    )
}

/// What the page sent the host: its whole storage, if that is what it is
/// and it fits.
pub(crate) fn reported(body: &str) -> Option<Stored> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Report {
        storage: Stored,
    }
    if body.len() > MAX_STORAGE + 1024 {
        return None;
    }
    let report: Report = serde_json::from_str(body).ok()?;
    let size: usize = report
        .storage
        .iter()
        .map(|(key, value)| key.len() + value.len())
        .sum();
    (size <= MAX_STORAGE).then_some(report.storage)
}

/// Where the mod `owner` keeps the storage `key`, under `folder`.
pub(crate) fn storage_file(folder: &Path, owner: &str, key: &str) -> PathBuf {
    let owner: String = owner
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    folder.join(owner).join(format!("{key}.json"))
}

/// What was kept in `file`; nothing when there is none yet.
pub(crate) fn load(file: &Path) -> Stored {
    fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Keeps `stored` in `file`, whole, replacing what was there at once.
pub(crate) fn save(file: &Path, stored: &Stored) -> Result<(), String> {
    let folder = file.parent().ok_or("no folder")?;
    fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let json = serde_json::to_vec(stored).map_err(|error| error.to_string())?;
    let partial = file.with_extension("json.partial");
    fs::write(&partial, json).map_err(|error| error.to_string())?;
    fs::rename(&partial, file).map_err(|error| error.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "folder_tests.rs"]
mod tests;
