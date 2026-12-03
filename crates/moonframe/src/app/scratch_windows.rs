//! `app:window` with a folder and `state = "scratch"`: a mod from a folder
//! outside the app's, read and never written, in a window of its own,
//! whose state is thrown away as it closes (see `ScratchWindow`). It runs as
//! the entry `scratch:<id>`, which core never saves; a provider the folder
//! ships never runs.

use {
    super::*,
    moonframe_core::{
        ScratchWindow,
        entries::{SCRATCH, is_scratch},
    },
};

/// Longest id a scratch window's mod takes from its folder's name.
const LONGEST_ID: usize = 40;
/// Most scratch windows one mod may have open at once.
const PER_MOD: usize = 4;
/// Most scratch windows the whole app may have open at once.
const TOTAL: usize = 8;
/// Least time between opening two new scratch windows, shared with `reload`.
const OPEN_COOLDOWN: Duration = Duration::from_secs(1);

/// A scratch window open, by its mod's name.
pub(crate) struct Scratch {
    /// The folder, as the system names it: another path to it is the same.
    folder: PathBuf,
    /// The mod that opened it, and what it hears as it closes.
    asker: String,
    closed: Option<Data>,
}

impl MoonframeApp {
    /// Clears the reload/scratch-open cooldown, for end-to-end tests that
    /// exercise the open-window caps without waiting a second per window.
    #[cfg(all(test, unix, feature = "markdown"))]
    pub(crate) fn clear_reload_cooldown(&mut self) {
        self.requested_reload = None;
    }

    /// Starts the cooldown now, as an open just did: what a test means by
    /// "at once", however slowly the machine running it settles.
    #[cfg(all(test, unix, feature = "markdown"))]
    pub(crate) fn start_reload_cooldown(&mut self) {
        self.requested_reload = Some(std::time::Instant::now());
    }

    /// Opens the mod in `request.folder` in a scratch window for `from`,
    /// or raises the one open on that folder.
    pub(super) fn scratch_window(
        &mut self,
        from: &str,
        request: ScratchWindow,
        cx: &mut Context<Self>,
    ) {
        let refuse = |app: &mut Self, problem: String| {
            app.workspace
                .refuse(from, Error::new(format!("`app:window`: {problem}")));
        };
        if is_scratch(from) {
            refuse(
                self,
                "a scratch window cannot open another scratch window".to_owned(),
            );
            return;
        }
        let folder = match request.folder.canonicalize() {
            Ok(folder) if folder.join("main.luau").is_file() => folder,
            _ => {
                refuse(
                    self,
                    format!("no main.luau in {}", request.folder.display()),
                );
                return;
            },
        };
        let existing = self.hub.read(cx).scratch_owner(&folder);
        if let Some((name, owner)) = existing {
            if owner != cx.entity() {
                let from = from.to_owned();
                cx.defer(move |cx| {
                    owner.update(cx, |app, cx| {
                        if !app.scratch.contains_key(&name) {
                            return;
                        }
                        if let Some(send) = request.send {
                            app.workspace.send(&from, &name, send);
                            app.flush(&name, cx);
                        }
                        app.show_mod_window(&name, request.place, request.size, request.title, cx);
                    });
                });
                return;
            }
            if let Some(send) = request.send {
                self.workspace.send(from, &name, send);
                self.flush(&name, cx);
            }
            self.show_mod_window(&name, request.place, request.size, request.title, cx);
            return;
        }
        let asker = mod_of(from);
        let theirs = self
            .scratch
            .values()
            .filter(|scratch| mod_of(&scratch.asker) == asker)
            .count();
        if theirs >= PER_MOD {
            refuse(
                self,
                format!("`{asker}` already has {PER_MOD} scratch windows open"),
            );
            return;
        }
        let entries = self.hub.read(cx).entries().clone();
        let snapshot = entries.snapshot();
        let total = snapshot
            .values()
            .filter(|entry| entry.namespace == SCRATCH)
            .count();
        if total >= TOTAL {
            refuse(
                self,
                format!("at most {TOTAL} scratch windows may be open at once"),
            );
            return;
        }
        let now = std::time::Instant::now();
        if self
            .requested_reload
            .is_some_and(|at| now.duration_since(at) < OPEN_COOLDOWN)
        {
            refuse(
                self,
                "scratch windows may open at most once a second".to_owned(),
            );
            return;
        }
        let id = self.scratch_id(&folder, &snapshot);
        let name = match entries.add_scratch(&id, &folder) {
            Ok(name) => name,
            Err(problem) => {
                refuse(self, problem);
                return;
            },
        };
        self.requested_reload = Some(now);
        let this = cx.entity().downgrade();
        self.hub.update(cx, |hub, _| {
            hub.register_scratch(folder.clone(), name.clone(), this)
        });
        self.scratch.insert(name.clone(), Scratch {
            folder,
            asker: from.to_owned(),
            closed: request.closed,
        });
        // Loaded now, for the window to show it at once; the other
        // windows load it as the registry tells them.
        self.reload_packages(cx);
        if let Some(send) = request.send {
            self.workspace.send(from, &name, send);
            self.flush(&name, cx);
        }
        self.show_mod_window(&name, request.place, request.size, request.title, cx);
    }

    /// A mod's window closed: a scratch one's mod goes, with all it kept,
    /// and the mod that opened it hears so.
    pub(super) fn scratch_closed(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(scratch) = self.scratch.remove(name) else {
            return;
        };
        self.hub
            .update(cx, |hub, _| hub.unregister_scratch(&scratch.folder, name));
        if let Some(id) = name
            .strip_prefix(SCRATCH)
            .and_then(|id| id.strip_prefix(':'))
        {
            self.hub.read(cx).entries().remove_entry(SCRATCH, id);
        }
        if let Some(closed) = scratch.closed {
            self.deliver(&scratch.asker, closed, cx);
        }
    }

    /// An id for the mod in `folder`: its folder's name, as an entry id
    /// takes it, and a number after it when that is taken.
    fn scratch_id(
        &self,
        folder: &Path,
        entries: &std::collections::BTreeMap<String, moonframe_core::entries::Entry>,
    ) -> String {
        let named: String = folder
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default()
            .chars()
            .map(|c| {
                if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .take(LONGEST_ID)
            .collect();
        let named = if named.is_empty() {
            "mod".to_owned()
        } else {
            named
        };
        let taken = |id: &str| {
            let name = format!("{SCRATCH}:{id}");
            self.scratch.contains_key(&name)
                || self.workspace.slot(&name).is_some()
                || entries.contains_key(&name)
        };
        (1..)
            .map(|number| {
                if number == 1 {
                    named.clone()
                } else {
                    format!("{named}-{number}")
                }
            })
            .find(|id| !taken(id))
            .unwrap_or(named)
    }
}

/// The mod `from` is, or an instance of: `notes` for `notes`, `notes#2` or
/// `shell/notes#2`.
fn mod_of(from: &str) -> &str {
    let name = from.rsplit('/').next().unwrap_or(from);
    name.split('#').next().unwrap_or(name)
}
