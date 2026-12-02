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

use {
    sha2::{Digest as _, Sha256},
    std::{
        collections::{BTreeMap, HashMap},
        fmt::Write as _,
        fs,
        io::Write as _,
        path::{Path, PathBuf},
        sync::{Arc, Condvar, LazyLock, Mutex, PoisonError, Weak},
        time::{Duration, Instant},
    },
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

/// Handle to wait for a [`Keeper`]'s worker to flush, without keeping the
/// [`Keeper`] alive.
#[derive(Clone)]
pub(crate) struct FlushHandle {
    inner: Arc<Inner>,
}

impl FlushHandle {
    /// Whether the save thread has exited (or there was none).
    pub(crate) fn exited(&self) -> bool {
        self.inner.lock().exited
    }

    /// Saves any pending changes now and waits for the write to finish.
    pub(crate) fn flush(&self) {
        self.inner.flush();
    }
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
    /// Incremented on every accepted report.
    report_gen: u64,
    /// Incremented whenever `current` changes.
    data_gen: u64,
    /// Highest `report_gen` whose resulting state has been saved (or verified
    /// unchanged) by the worker.
    done_report_gen: u64,
    /// Highest `data_gen` saved to disk by the worker.
    done_data_gen: u64,
    /// Highest `report_gen` a caller asked to flush immediately.
    flush_gen: u64,
    /// The page is gone: save what is left and stop.
    closed: bool,
    /// The save thread has finished (or none was started).
    exited: bool,
}

impl Keeper {
    /// Storage holding what `file` kept, saved back there as it changes; in
    /// memory alone without a file.
    pub(crate) fn new(file: Option<PathBuf>) -> Arc<Self> {
        let current = file.as_deref().map(load).unwrap_or_default();
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                current,
                exited: file.is_none(),
                ..State::default()
            }),
            woken: Condvar::new(),
        });
        if let Some(file) = file {
            let worker = inner.clone();
            let spawned = std::thread::Builder::new()
                .name("folder-app-storage".to_owned())
                .spawn(move || worker.keep(&file));
            if let Err(error) = spawned {
                tracing::warn!("folder app storage: {error}");
                inner.lock().exited = true;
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
        state.report_gen = state.report_gen.saturating_add(1);
        self.inner.woken.notify_all();
    }

    /// What the storage holds now.
    pub(crate) fn current(&self) -> Stored {
        let mut state = self.inner.lock();
        state.read();
        state.current.clone()
    }

    /// Saves any pending changes immediately and waits for them to reach disk.
    pub(crate) fn flush(&self) {
        self.inner.flush();
    }

    /// A handle that can wait for this keeper's worker without keeping it open.
    pub(crate) fn flush_handle(&self) -> FlushHandle {
        FlushHandle {
            inner: self.inner.clone(),
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.inner.lock().closed = true;
        self.inner.woken.notify_all();
    }
}

impl Inner {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn flush(&self) {
        let mut state = self.lock();
        if state.exited {
            return;
        }
        let target = state.report_gen;
        if state.done_report_gen >= target && state.done_data_gen == state.data_gen {
            return;
        }
        state.flush_gen = state.flush_gen.max(target);
        self.woken.notify_all();
        while !state.exited && state.done_report_gen < target {
            state = self
                .woken
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Saves to `file` what the page reports, a while after it changes,
    /// immediately on [`flush`], and once more as it goes.
    fn keep(&self, file: &Path) {
        loop {
            let wait_settle = {
                let mut state = self.lock();
                while state.done_report_gen == state.report_gen
                    && state.done_data_gen == state.data_gen
                    && !state.closed
                {
                    state = self
                        .woken
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                !state.closed && state.flush_gen <= state.done_report_gen
            };
            if wait_settle {
                let until = Instant::now() + SETTLE;
                let mut state = self.lock();
                while !state.closed && state.flush_gen <= state.done_report_gen {
                    let Some(left) = until.checked_duration_since(Instant::now()) else {
                        break;
                    };
                    let (next, _) = self
                        .woken
                        .wait_timeout(state, left)
                        .unwrap_or_else(PoisonError::into_inner);
                    state = next;
                }
            }
            let (snap_report_gen, snap_data_gen, snapshot) = {
                let mut state = self.lock();
                state.read();
                let snap = (state.data_gen > state.done_data_gen).then(|| state.current.clone());
                (state.report_gen, state.data_gen, snap)
            };
            if let Some(current) = snapshot
                && let Err(error) = save(file, &current)
            {
                tracing::warn!("folder app storage {}: {error}", file.display());
            }
            let mut state = self.lock();
            state.done_report_gen = snap_report_gen;
            state.done_data_gen = snap_data_gen;
            let done = state.closed
                && state.done_report_gen == state.report_gen
                && state.done_data_gen == state.data_gen;
            if done {
                state.exited = true;
            }
            self.woken.notify_all();
            if done {
                return;
            }
        }
    }
}

impl State {
    /// Reads the latest report, if any, marking `data_gen` when the stored
    /// values change.
    fn read(&mut self) {
        if let Some(stored) = self.pending.take().and_then(|body| reported(&body))
            && self.current != stored
        {
            self.current = stored;
            self.data_gen = self.data_gen.saturating_add(1);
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
/// mark, blank space, and any leading HTML comments).
fn doctype_end(html: &[u8]) -> Option<usize> {
    let mut at = html.strip_prefix(b"\xEF\xBB\xBF").map_or(0, |_| 3);
    loop {
        while html.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        if html.get(at..at + 4) == Some(b"<!--") {
            let body = at + 4;
            if html.get(body) == Some(&b'>') {
                at = body + 1;
            } else if html.get(body..body + 2) == Some(b"->") {
                at = body + 2;
            } else {
                let close = html[body..]
                    .windows(3)
                    .position(|window| window == b"-->")?;
                at = body + close + 3;
            }
            continue;
        }
        break;
    }
    let head = html.get(at..at + 9)?;
    if !head.eq_ignore_ascii_case(b"<!doctype") {
        return None;
    }
    let end = html[at..].iter().position(|byte| *byte == b'>')?;
    Some(at + end + 1)
}

/// A sandbox-probe message from the host's initialization script.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Probe {
    /// The document ran in an opaque origin (`window.origin === "null"`).
    Opaque,
    /// The document did not run in an opaque origin; carries the origin string.
    Unboxed(String),
}

/// Reads a sandbox-probe message from the initialization script, if `body` is
/// one. Short-circuits on length and prefix so storage reports (up to 5 MiB)
/// are never parsed on the window's turn.
pub(crate) fn probe(body: &str) -> Option<Probe> {
    if body.len() > 1024 {
        return None;
    }
    if body == r#"{"opaque":true}"# {
        return Some(Probe::Opaque);
    }
    if !body.starts_with(r#"{"unboxed":"#) {
        return None;
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Unboxed {
        unboxed: String,
    }
    serde_json::from_str::<Unboxed>(body)
        .ok()
        .map(|report| Probe::Unboxed(report.unboxed))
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

/// Longest direct encoded path component; longer ones switch to a fixed-length
/// SHA-256 digest (`_<64 hex>`) so long mod/instance names never exceed
/// filesystem component limits (255 bytes on APFS, ext4 and NTFS).
const MAX_COMPONENT: usize = 128;

/// Encodes `text` into a single path component that is bounded, reversible for
/// short names, and collision-resistant even on case-insensitive filesystems
/// (APFS, NTFS): lowercase ASCII letters, digits and `-` stay as-is; uppercase
/// ASCII letters and every other byte are percent-encoded (`%XX`). Components
/// exceeding [`MAX_COMPONENT`] bytes hash to `_<sha256-hex>`, which cannot
/// collide with any direct encoding because `_` is always percent-encoded.
fn encode_name(text: &str) -> String {
    let mut name = String::with_capacity(text.len().min(MAX_COMPONENT));
    for byte in text.bytes() {
        if byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' {
            name.push(char::from(byte));
        } else {
            let _ = write!(name, "%{byte:02X}");
        }
        if name.len() > MAX_COMPONENT {
            let mut hashed = String::with_capacity(65);
            hashed.push('_');
            for byte in Sha256::digest(text.as_bytes()) {
                let _ = write!(hashed, "{byte:02x}");
            }
            return hashed;
        }
    }
    name
}

/// Where the mod `owner` keeps the storage `key`, under `folder`: each mod
/// its own folder, both names written so no two distinct names collide even
/// on case-insensitive filesystems.
pub(crate) fn storage_file(folder: &Path, owner: &str, key: &str) -> PathBuf {
    folder
        .join(encode_name(owner))
        .join(format!("{}.json", encode_name(key)))
}

/// Coordinates concurrent readers and writers that name the same storage file.
fn file_lock(file: &Path) -> Arc<Mutex<()>> {
    static LOCKS: LazyLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut locks = LOCKS.lock().unwrap_or_else(PoisonError::into_inner);
    locks.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = locks.get(file).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(Mutex::new(()));
    locks.insert(file.to_path_buf(), Arc::downgrade(&lock));
    lock
}

/// What was kept in `file`; nothing when there is none yet.
pub(crate) fn load(file: &Path) -> Stored {
    let lock = file_lock(file);
    let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
    fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Keeps `stored` in `file`, whole, replacing what was there at once through a
/// unique temporary file in the same folder.
pub(crate) fn save(file: &Path, stored: &Stored) -> Result<(), String> {
    let folder = file.parent().ok_or("no folder")?;
    fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let json = serde_json::to_vec(stored).map_err(|error| error.to_string())?;
    let lock = file_lock(file);
    let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
    let mut temporary =
        tempfile::NamedTempFile::new_in(folder).map_err(|error| error.to_string())?;
    temporary
        .write_all(&json)
        .map_err(|error| error.to_string())?;
    temporary.persist(file).map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "storage_tests.rs"]
mod tests;
