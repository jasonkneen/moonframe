//! The `edit` native provider: one edit document (moonframe-edit) kept
//! with its undo, changed only by operations, so a user's drag in
//! `ui.tracks`, a mod's button and an agent's tool call all go through the
//! same path and undo the same way. Shared as `app.edit`:
//!
//! - `document`: the edit, as `ui.tracks` takes it
//! - `revision`: bumped by every change, undo and redo
//! - `path`, `dirty` (changed since it was last saved or opened)
//! - `can_undo`, `can_redo`, `undo_label`, `redo_label`
//! - `history`: the last steps, `{ label, by }`, oldest first
//! - `duration`: where the last clip ends
//! - `error`: why the last request failed, and `error_seq`, bumped with
//!   each, so a mod shows each once
//! - `playhead`, `selected`: where the user is and the clips chosen, shared
//!   so every mod (and an agent) sees the same
//!
//! Messages:
//! - `{ apply = op or { ops }, label?, by? }` applies operations as one
//!   step, all or none (`by` defaults to "you")
//! - `{ undo = true }`, `{ redo = true }`
//! - `{ seek = t }`, `{ select = ids }`: not edits, so no undo
//! - `{ seek_edit = "previous" | "next" }`: to the clip edge or marker
//!   before or after the playhead
//! - `{ split_playhead = true }`: splits the chosen clips under the
//!   playhead, else every clip there
//! - `{ delete_selected = true, ripple? }`: removes the chosen clips
//! - `{ mark_playhead = label }`: a marker at the playhead
//! - `{ new = { name?, fps?, width?, height? } }` starts an empty edit with
//!   caption, title, two video and two audio tracks
//! - `{ load = document }` replaces the edit with a mod's own
//! - `{ open = path }` reads a `.json` edit; `{ save = true }` writes it
//!   back, `{ save = path }` to a new `.json` file. Once it has a path,
//!   every change is saved as it happens.
//!
//! Agents change the same edit through `moonframe mcp edit` ([`mcp`]),
//! which meets the provider in a folder ([`mailbox`]): the provider keeps
//! the edit there as `current.json` and answers the requests left in its
//! `inbox/` on each tick, with what a click could do and no more.

// keep-sorted start
mod file;
mod here;
pub mod mailbox;
pub mod mcp;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
// keep-sorted end

use {
    moonframe_core::Data,
    moonframe_edit::{Document, Editor, Track, TrackKind, ops},
    moonframe_providers::{Handle, Native},
    serde_json::{Value, json},
    std::path::PathBuf,
};

/// How many steps `history` lists.
const HISTORY: usize = 30;

#[derive(Default)]
pub struct Edits {
    editor: Editor,
    path: Option<PathBuf>,
    dirty: bool,
    error: Option<String>,
    error_seq: u64,
    playhead: f64,
    selected: Vec<String>,
    /// The folder agents' requests come through.
    mailbox: PathBuf,
    /// What `current.json` last held, so an unchanged edit is not written
    /// again.
    shared: Option<Value>,
}

pub fn native() -> Box<dyn Native> {
    Box::<Edits>::default()
}

/// Serves `moonframe mcp edit` on stdin and stdout until stdin ends,
/// reaching the app's edit through `dir` (else [`mailbox::default_dir`]),
/// on behalf of `agent`.
pub fn serve_stdio(dir: Option<PathBuf>, agent: Option<String>) -> std::io::Result<()> {
    let dir = dir.unwrap_or_else(mailbox::default_dir);
    let stdin = std::io::stdin();
    mcp::Server::new(&dir, agent).serve(stdin.lock(), std::io::stdout().lock())
}

/// An empty edit with the tracks most videos use.
pub fn blank(name: &str, fps: f64, width: u32, height: u32) -> Document {
    let tracks = [
        ("CC", TrackKind::Caption, "Captions"),
        ("T1", TrackKind::Title, "Titles"),
        ("V2", TrackKind::Video, "B-roll"),
        ("V1", TrackKind::Video, "Camera"),
        ("A1", TrackKind::Audio, "Voice"),
        ("A2", TrackKind::Audio, "Music"),
    ];
    Document {
        name: name.to_owned(),
        fps,
        width,
        height,
        tracks: tracks
            .iter()
            .map(|(id, kind, label)| Track::new(*id, *kind, *label))
            .collect(),
        ..Document::default()
    }
}

impl Native for Edits {
    fn start(&mut self, host: &Handle) -> Result<(), String> {
        self.mailbox = match host.settings().get("folder").and_then(Data::as_str) {
            Some(dir) if !dir.is_empty() => file::expand(dir),
            _ => mailbox::default_dir(),
        };
        if let Some(path) = host
            .settings()
            .get("file")
            .and_then(Data::as_str)
            .filter(|p| !p.is_empty())
        {
            let path = file::expand(path);
            if path.exists() {
                self.open(&path);
            } else {
                self.editor.replace(blank("Untitled", 25.0, 1920, 1080));
                self.path = Some(path);
            }
        } else {
            self.editor.replace(blank("Untitled", 25.0, 1920, 1080));
        }
        self.publish(host);
        Ok(())
    }

    fn tick(&mut self, host: &Handle) {
        let waiting = mailbox::waiting(&self.mailbox);
        if waiting.is_empty() {
            return;
        }
        for (name, request) in waiting {
            let reply = match request {
                Some(Value::Object(map))
                    if map.keys().all(|k| mailbox::ALLOWED.contains(&k.as_str())) =>
                {
                    let seq = self.error_seq;
                    self.handle(&Value::Object(map), "agent");
                    let failed = (self.error_seq != seq)
                        .then(|| self.error.clone())
                        .flatten();
                    json!({
                        "error": failed,
                        "revision": self.editor.revision,
                        "duration": self.editor.document.duration(),
                    })
                },
                Some(_) => {
                    json!({ "error": format!("an agent may ask only {}", mailbox::ALLOWED.join(", ")) })
                },
                None => json!({ "error": "not a request" }),
            };
            mailbox::answer(&self.mailbox, &name, &reply);
        }
        self.publish(host);
    }

    fn receive(&mut self, host: &Handle, from: &str, message: Data) {
        let json = moonframe_providers::to_json(&message);
        self.handle(&json, from);
        self.publish(host);
    }
}

impl Edits {
    fn fail(&mut self, why: impl Into<String>) {
        self.error = Some(why.into());
        self.error_seq += 1;
    }

    /// Acts on one message; `from` is the mod that sent it.
    pub(crate) fn handle(&mut self, message: &Value, _from: &str) {
        let before = self.editor.revision;
        if let Some(t) = message.get("seek").and_then(Value::as_f64) {
            self.playhead = if t.is_finite() {
                self.editor.document.snap(t.max(0.0))
            } else {
                0.0
            };
            return;
        }
        if let Some(ids) = message.get("select") {
            self.selected = ids
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            return;
        }
        if let Some(way) = message.get("seek_edit").and_then(Value::as_str) {
            self.playhead = here::edge(&self.editor.document, self.playhead, way == "next");
            return;
        }
        let at_hand = if message.get("split_playhead").is_some() {
            Some((
                here::split(&self.editor.document, self.playhead, &self.selected),
                "Split at playhead",
            ))
        } else if message.get("delete_selected").is_some() {
            let ripple = message
                .get("ripple")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let label = if ripple {
                "Ripple delete"
            } else {
                "Delete"
            };
            Some((
                here::remove(&self.editor.document, &self.selected, ripple),
                label,
            ))
        } else if let Some(label) = message.get("mark_playhead") {
            Some((
                vec![here::mark(self.playhead, label.as_str().unwrap_or(""))],
                "Add marker",
            ))
        } else {
            None
        };
        if let Some((ops, label)) = at_hand {
            if let Err(why) = self.editor.apply(&ops, Some(label), "you") {
                self.fail(why);
            }
        } else if let Some(apply) = message.get("apply") {
            let ops = match apply.get("ops") {
                Some(list) => ops::from_value(list.clone()),
                None => ops::from_value(apply.clone()),
            };
            let label = message
                .get("label")
                .or_else(|| apply.get("label"))
                .and_then(Value::as_str);
            let by = message.get("by").and_then(Value::as_str).unwrap_or("you");
            match ops.and_then(|ops| self.editor.apply(&ops, label, by)) {
                Ok(()) => self.error = None,
                Err(why) => self.fail(why),
            }
        } else if message.get("undo").is_some() {
            self.editor.undo();
        } else if message.get("redo").is_some() {
            self.editor.redo();
        } else if let Some(new) = message.get("new") {
            let name = new
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Untitled");
            let fps = new
                .get("fps")
                .and_then(Value::as_f64)
                .filter(|f| *f > 0.0 && *f <= 240.0)
                .unwrap_or(25.0);
            let dim = |key: &str, default: u32| {
                new.get(key)
                    .and_then(Value::as_u64)
                    .map_or(default, |n| n.clamp(16, 16384) as u32)
            };
            self.editor
                .replace(blank(name, fps, dim("width", 1920), dim("height", 1080)));
            self.path = None;
            self.dirty = false;
            self.error = None;
            return;
        } else if let Some(doc) = message.get("load") {
            match Document::from_value(doc.clone()) {
                Ok(doc) => {
                    self.editor.replace(doc);
                    self.dirty = true;
                    self.error = None;
                },
                Err(why) => self.fail(why),
            }
        } else if let Some(path) = message.get("open").and_then(Value::as_str) {
            self.open(&file::expand(path));
            return;
        } else if let Some(save) = message.get("save") {
            if let Some(path) = save.as_str() {
                match file::checked(&file::expand(path)) {
                    Ok(path) => self.path = Some(path),
                    Err(why) => return self.fail(why),
                }
            }
            self.save();
            return;
        } else {
            return self
                .fail("the edit provider takes apply, undo, redo, new, load, open and save");
        }
        if self.editor.revision != before {
            self.dirty = true;
            if self.path.is_some() {
                self.save();
            }
        }
    }

    fn open(&mut self, path: &std::path::Path) {
        match file::checked(path).and_then(|path| file::read(&path).map(|doc| (path, doc))) {
            Ok((path, doc)) => {
                self.editor.replace(doc);
                self.path = Some(path);
                self.dirty = false;
                self.error = None;
            },
            Err(why) => self.fail(why),
        }
    }

    fn save(&mut self) {
        let Some(path) = self.path.clone() else {
            return self.fail("no file to save to yet: send { save = path }");
        };
        match file::write(&path, &self.editor.document) {
            Ok(()) => self.dirty = false,
            Err(why) => self.fail(why),
        }
    }

    pub(crate) fn published(&self) -> Value {
        let editor = &self.editor;
        let history: Vec<Value> = editor
            .history()
            .iter()
            .rev()
            .take(HISTORY)
            .rev()
            .map(|step| json!({ "label": step.label, "by": step.by }))
            .collect();
        json!({
            "document": editor.document.to_value(),
            "revision": editor.revision,
            "path": self.path.as_ref().map(|p| p.display().to_string()),
            "dirty": self.dirty,
            "can_undo": editor.can_undo(),
            "can_redo": editor.can_redo(),
            "undo_label": editor.undo_label(),
            "redo_label": editor.redo_label(),
            "history": history,
            "duration": editor.document.duration(),
            "error": self.error,
            "error_seq": self.error_seq,
            "playhead": self.playhead,
            "selected": self.selected.iter().filter(|id| editor.document.clip(id).is_some()).collect::<Vec<_>>(),
        })
    }

    fn publish(&mut self, host: &Handle) {
        let published = self.published();
        if self.shared.as_ref() != Some(&published) && !self.mailbox.as_os_str().is_empty() {
            let _ = mailbox::write(&self.mailbox.join("current.json"), &published);
            self.shared = Some(published.clone());
        }
        host.publish_json(&published);
    }
}
