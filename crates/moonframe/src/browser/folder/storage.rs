//! A folder app's `localStorage`. An opaque origin has none, so the host's
//! script ([`script`]) stands one in, and the host keeps what it holds
//! ([`Keeper`]): for as long as the page is open, across reloads and pages
//! of the folder, and with a `storage` key in a file for the mod, across
//! launches.
//!
//! Each HTML page the folder serves begins with what the storage holds now
//! ([`seeded`]), read by the script the first time the page uses it, so a
//! reload or another page of the folder finds the latest values. Each
//! change goes to the host whole; the host takes only the latest, and a
//! thread of the page's own reads and saves it at most every
//! [`SETTLE`], so a page writing in a loop costs the window nothing.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::Duration,
};

/// What a page keeps in its `localStorage`.
pub(crate) type Stored = BTreeMap<String, String>;

/// The most a page may keep in storage.
pub(crate) const MAX_STORAGE: usize = 5 * 1024 * 1024;
/// How long changes gather before they are read and saved.
const SETTLE: Duration = Duration::from_millis(200);
/// The `<meta>` a page's storage arrives in.
const SEED: &str = "moonframe-storage";

/// What a page's storage holds, kept by the host.
pub(crate) struct Keeper {
    inner: Arc<Inner>,
}

struct Inner {
    state: Mutex<State>,
    woken: Condvar,
}

#[derive(Default)]
struct State {
    current: Stored,
    /// The latest report not read yet.
    pending: Option<String>,
    /// The page is gone: save what is left and stop.
    closed: bool,
}

impl Keeper {
    /// Storage holding what `file` kept, saved back there as it changes; in
    /// memory alone without a file.
    pub(crate) fn new(file: Option<PathBuf>) -> Arc<Self> {
        let current = file.as_deref().map(load).unwrap_or_default();
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                current,
                ..State::default()
            }),
            woken: Condvar::new(),
        });
        if let Some(file) = file {
            let inner = inner.clone();
            let spawned = std::thread::Builder::new()
                .name("folder-app-storage".to_owned())
                .spawn(move || inner.keep(&file));
            if let Err(error) = spawned {
                tracing::warn!("folder app storage: {error}");
            }
        }
        Arc::new(Self { inner })
    }

    /// Takes the page's report of its whole storage, the latest winning:
    /// read when next needed, never on the window's turn.
    pub(crate) fn report(&self, body: String) {
        if body.len() > MAX_STORAGE + 1024 {
            return;
        }
        let mut state = self.inner.lock();
        state.pending = Some(body);
        self.inner.woken.notify_one();
    }

    /// What the storage holds now.
    pub(crate) fn current(&self) -> Stored {
        let mut state = self.inner.lock();
        state.read();
        state.current.clone()
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.inner.lock().closed = true;
        self.inner.woken.notify_one();
    }
}

impl Inner {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Saves to `file` what the page reports, a while after it changes,
    /// and once more as it goes.
    fn keep(&self, file: &Path) {
        // What the file holds already: only a change is written.
        let mut saved = self.lock().current.clone();
        loop {
            let closed = {
                let mut state = self.lock();
                while state.pending.is_none() && !state.closed {
                    state = self
                        .woken
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                state.closed
            };
            if !closed {
                std::thread::sleep(SETTLE);
            }
            let (current, closed) = {
                let mut state = self.lock();
                state.read();
                (state.current.clone(), state.closed)
            };
            if saved != current {
                if let Err(error) = save(file, &current) {
                    tracing::warn!("folder app storage {}: {error}", file.display());
                }
                saved = current;
            }
            if closed {
                return;
            }
        }
    }
}

impl State {
    /// Reads the latest report, if any.
    fn read(&mut self) {
        if let Some(stored) = self.pending.take().and_then(|body| reported(&body)) {
            self.current = stored;
        }
    }
}

/// The host's script for a folder app: a `localStorage` (and an empty
/// `sessionStorage`) standing in for the ones an opaque origin lacks,
/// holding what the page's [`SEED`] says from its first use, with each key
/// a property too, as a browser's are. Each change goes to the host whole.
pub(crate) const fn script() -> &'static str {
    include_str!("storage.js")
}

/// `html`, a page of the folder, beginning with what the storage holds:
/// before anything else in it but its doctype (which must come first, or
/// the page renders in quirks mode), so it is read before the page's own
/// scripts.
pub(crate) fn seeded(html: &[u8], stored: &Stored) -> Vec<u8> {
    let json = serde_json::to_string(stored).unwrap_or_else(|_| "{}".to_owned());
    let mut meta = format!("<meta name=\"{SEED}\" content=\"");
    for c in json.chars() {
        match c {
            '&' => meta.push_str("&amp;"),
            '"' => meta.push_str("&quot;"),
            '<' => meta.push_str("&lt;"),
            '>' => meta.push_str("&gt;"),
            '\'' => meta.push_str("&#39;"),
            c => meta.push(c),
        }
    }
    meta.push_str("\">");
    let at = doctype_end(html).unwrap_or(0);
    let mut out = Vec::with_capacity(html.len() + meta.len());
    out.extend_from_slice(&html[..at]);
    out.extend_from_slice(meta.as_bytes());
    out.extend_from_slice(&html[at..]);
    out
}

/// Where `html`'s doctype ends, if it starts with one (after a byte-order
/// mark and blank space).
fn doctype_end(html: &[u8]) -> Option<usize> {
    let start = html.strip_prefix(b"\xEF\xBB\xBF").map_or(0, |_| 3);
    let start = start
        + html[start..]
            .iter()
            .take_while(|byte| byte.is_ascii_whitespace())
            .count();
    let head = html.get(start..start + 9)?;
    if !head.eq_ignore_ascii_case(b"<!doctype") {
        return None;
    }
    let end = html[start..].iter().position(|byte| *byte == b'>')?;
    Some(start + end + 1)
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

/// Where the mod `owner` keeps the storage `key`, under `folder`: each mod
/// its own folder, its name written so no two names write the same one.
pub(crate) fn storage_file(folder: &Path, owner: &str, key: &str) -> PathBuf {
    let mut name = String::with_capacity(owner.len());
    for byte in owner.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'-' {
            name.push(char::from(byte));
        } else {
            let _ = write!(name, "%{byte:02X}");
        }
    }
    folder.join(name).join(format!("{key}.json"))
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
#[path = "storage_tests.rs"]
mod tests;
