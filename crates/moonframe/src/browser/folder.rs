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
//! - Before any file from the folder is served, the view opens a host-owned
//!   probe document under the same headers ([`Gate`]) and refuses to serve
//!   the folder unless the web view proves `window.origin === "null"`.
//! - Its dialogs (`alert`, `confirm`) work; downloads require explicit user
//!   confirmation via the host's Save panel (and are refused where none is
//!   available).
//! - An opaque origin has no `localStorage`, so the host's script stands
//!   one in ([`storage`]). The host keeps what the page stores while it is
//!   open, and with `storage` under that key for the mod, across launches.
//! - It navigates within the folder only; links elsewhere go nowhere.

#![cfg_attr(
    not(all(feature = "browser", any(target_os = "macos", windows))),
    allow(dead_code, reason = "only the native web views serve folder apps")
)]

pub(crate) mod storage;

use std::{
    ffi::OsString,
    fs,
    io::Read as _,
    path::{Component, Path},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU8, Ordering},
    },
};

/// The scheme a folder app is served through.
pub(crate) const SCHEME: &str = "moonframe-app";

/// Where a folder app's pages are, as each platform names a custom scheme:
/// WebKit takes it as it is, WebView2 as an `http` host.
#[cfg(not(windows))]
pub(crate) const ORIGIN: &str = "moonframe-app://app";
#[cfg(windows)]
pub(crate) const ORIGIN: &str = "http://moonframe-app.app";

/// The host-owned probe path that verifies the web view applies our CSP
/// `sandbox` (giving the document an opaque `"null"` origin) before any file
/// from the folder is served.
const PROBE_PATH: &str = "/.moonframe-probe";
const PROBE_HTML: &[u8] = b"<!DOCTYPE html><title></title>";

/// The page a folder app opens on once its sandbox is verified.
pub(crate) fn start() -> String {
    format!("{ORIGIN}/index.html")
}

/// The probe page a folder app opens on first, before any file from the
/// folder is served.
pub(crate) fn probe_url() -> String {
    format!("{ORIGIN}{PROBE_PATH}")
}

/// Whether `url` is the internal sandbox probe page.
pub(crate) fn is_probe(url: &str) -> bool {
    url == probe_url()
}

/// The script the host runs on the probe page once it proves its origin is
/// opaque, replacing the probe entry with the folder's `index.html`.
#[cfg(not(windows))]
pub(crate) const ENTER_SCRIPT: &str = "location.replace('moonframe-app://app/index.html')";
#[cfg(windows)]
pub(crate) const ENTER_SCRIPT: &str = "location.replace('http://moonframe-app.app/index.html')";

const UNVERIFIED: u8 = 0;
const PROBE_SERVED: u8 = 1;
const VERIFIED: u8 = 2;
const REFUSED: u8 = 3;

/// Fail-closed gate for one folder app view: nothing from the folder is served
/// until the host-owned probe document has been served through the custom
/// protocol and confirmed `window.origin === "null"`.
#[derive(Default)]
pub(crate) struct Gate {
    state: AtomicU8,
    failure: Mutex<Option<String>>,
}

impl Gate {
    pub(crate) fn new() -> Self {
        Self {
            state: AtomicU8::new(UNVERIFIED),
            failure: Mutex::new(None),
        }
    }

    /// Whether the probe has confirmed an opaque origin and the folder may be
    /// served.
    pub(crate) fn verified(&self) -> bool {
        self.state.load(Ordering::Acquire) == VERIFIED
    }

    /// Marks the gate verified when the probe has been served and the document
    /// reported an opaque origin. Returns `true` only on the single transition
    /// into [`VERIFIED`].
    pub(crate) fn verify(&self) -> bool {
        self.state
            .compare_exchange(PROBE_SERVED, VERIFIED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Permanently refuses further folder responses for this view and records
    /// why. Returns `true` only on the single transition into [`REFUSED`].
    pub(crate) fn refuse(&self, reason: &str) -> bool {
        let mut failure = self.failure.lock().unwrap_or_else(PoisonError::into_inner);
        if failure.is_none() {
            *failure = Some(reason.to_owned());
        }
        drop(failure);
        self.state.swap(REFUSED, Ordering::AcqRel) != REFUSED
    }

    /// Why this gate refused folder responses, if it did.
    pub(crate) fn failure(&self) -> Option<String> {
        self.failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Serves a request under this gate: while unverified, answers only the
    /// probe page and refuses everything else with 403; once refused, refuses
    /// every request with 403; once verified, serves from `root`.
    pub(crate) fn serve(
        &self,
        root: &Path,
        keeper: &storage::Keeper,
        method: &str,
        path: &str,
    ) -> Answer {
        let forbidden = || Answer {
            status: 403,
            mime: "text/plain",
            body: Vec::new(),
        };
        match self.state.load(Ordering::Acquire) {
            VERIFIED => serve(root, keeper, method, path),
            REFUSED => forbidden(),
            _ => {
                if (method == "GET" || method == "HEAD") && path == PROBE_PATH {
                    let _ = self.state.compare_exchange(
                        UNVERIFIED,
                        PROBE_SERVED,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                    Answer {
                        status: 200,
                        mime: "text/html; charset=utf-8",
                        body: if method == "HEAD" {
                            Vec::new()
                        } else {
                            PROBE_HTML.to_vec()
                        },
                    }
                } else {
                    forbidden()
                }
            },
        }
    }
}

/// The biggest file served.
const MAX_FILE: u64 = 64 * 1024 * 1024;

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
    let Some((file, mime)) = open_file(root, path) else {
        return missing();
    };
    if method == "HEAD" {
        return Answer {
            status: 200,
            mime,
            body: Vec::new(),
        };
    }
    let mut body = Vec::new();
    if file.take(MAX_FILE + 1).read_to_end(&mut body).is_err() || body.len() as u64 > MAX_FILE {
        return missing();
    }
    Answer {
        status: 200,
        mime,
        body,
    }
}

/// The answer to a request of a folder app's page: a file of `root`, and
/// a page of it beginning with what its storage holds.
pub(crate) fn serve(root: &Path, keeper: &storage::Keeper, method: &str, path: &str) -> Answer {
    let mut answer = respond(root, method, path);
    if method != "HEAD" && answer.status == 200 && answer.mime.starts_with("text/html") {
        answer.body = storage::seeded(&answer.body, &keeper.current());
    }
    answer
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

/// Normal path components decoded from `path`; none when it contains `..`,
/// backslashes, Windows prefixes, NUL bytes, or invalid `%xx` escapes.
fn components(path: &str) -> Option<Vec<OsString>> {
    let path = decode(path)?;
    if path.contains('\\') {
        return None;
    }
    let mut parts = Vec::new();
    for part in Path::new(&path).components() {
        match part {
            Component::Normal(part) => parts.push(part.to_os_string()),
            Component::RootDir | Component::CurDir => {},
            Component::ParentDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts)
}

/// Opens the file `path` names inside `root` without following any symlink
/// inside `root`, returning the opened handle and its MIME type. Walking
/// component-by-component with `openat(..., O_NOFOLLOW)` prevents a symlink
/// swapped in between check and read from escaping `root`.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn open_file(root: &Path, path: &str) -> Option<(fs::File, &'static str)> {
    use rustix::fs::{self as rfs, FileType, Mode, OFlags};

    let parts = components(path)?;
    let mut fd = rfs::open(
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let mut last_name: Option<OsString> = None;
    for (index, part) in parts.iter().enumerate() {
        let is_last = index + 1 == parts.len();
        let mut flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        if !is_last {
            flags |= OFlags::DIRECTORY;
        }
        fd = rfs::openat(&fd, part.as_os_str(), flags, Mode::empty()).ok()?;
        last_name = Some(part.clone());
    }
    let mut stat = rfs::fstat(&fd).ok()?;
    if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
        fd = rfs::openat(
            &fd,
            "index.html",
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .ok()?;
        stat = rfs::fstat(&fd).ok()?;
        last_name = Some(OsString::from("index.html"));
    }
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return None;
    }
    let size = u64::try_from(stat.st_size).ok()?;
    if size > MAX_FILE {
        return None;
    }
    let mime = mime(Path::new(last_name.as_deref()?));
    Some((fs::File::from(fd), mime))
}

/// Opens the file `path` names inside `root` once, then checks the opened
/// handle's canonical final path (`GetFinalPathNameByHandleW`) against `root`
/// and checks metadata on that same handle so no concurrent junction or
/// symlink swap can escape `root`.
#[cfg(windows)]
#[allow(
    unsafe_code,
    reason = "querying the canonical path of an opened file handle; see SAFETY"
)]
fn open_file(root: &Path, path: &str) -> Option<(fs::File, &'static str)> {
    use std::{
        ffi::c_void,
        os::windows::{ffi::OsStringExt as _, io::AsRawHandle as _},
        path::PathBuf,
        ptr,
    };

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            file: *mut c_void,
            path: *mut u16,
            path_len: u32,
            flags: u32,
        ) -> u32;
    }

    fn final_path(file: &fs::File) -> Option<PathBuf> {
        let handle = file.as_raw_handle();
        // SAFETY: `file` is a live handle; null/0 queries the required UTF-16
        // buffer length including the trailing NUL.
        let needed = unsafe { GetFinalPathNameByHandleW(handle, ptr::null_mut(), 0, 0) };
        if needed == 0 {
            return None;
        }
        let mut buf = vec![0u16; usize::try_from(needed).ok()?];
        // SAFETY: `buf` has `needed` writable UTF-16 code units.
        let written = unsafe { GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), needed, 0) };
        if written == 0 || written >= needed {
            return None;
        }
        let len = usize::try_from(written).ok()?;
        Some(PathBuf::from(OsString::from_wide(&buf[..len])))
    }

    let parts = components(path)?;
    let root = root.canonicalize().ok()?;
    let mut candidate = root.clone();
    for part in parts {
        candidate.push(part);
    }
    let opened = fs::File::open(&candidate)
        .or_else(|_| fs::File::open(candidate.join("index.html")))
        .ok()?;
    let resolved = final_path(&opened)?;
    if !resolved.starts_with(&root) {
        return None;
    }
    let meta = opened.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    Some((opened, mime(&resolved)))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn open_file(_: &Path, _: &str) -> Option<(fs::File, &'static str)> {
    None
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "folder_tests.rs"]
mod tests;
