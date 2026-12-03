//! A room's events, as JSON, folded into the messages Chorus shows: edits
//! replace bodies, reactions gather on their message, redactions remove,
//! and thread replies sit under their root.

use std::collections::{HashMap, HashSet};

use {serde::Serialize, serde_json::Value};

/// How many events a room keeps; older ones fall off the front.
const KEEP: usize = 800;

/// The events of one room, oldest first.
#[derive(Default)]
pub struct RoomLog {
    events: Vec<Value>,
    ids: HashSet<String>,
    /// Where to paginate back from, when older events remain.
    pub prev_token: Option<String>,
    /// Whether `/messages` has filled it (sync alone gives a short tail).
    pub backfilled: bool,
    /// Who may redact other people's events, from the room's power levels.
    pub redactors: Redactors,
}

/// Who may redact events they did not send. Anyone may redact their own.
#[derive(Debug, Default)]
pub struct Redactors {
    pub everyone: bool,
    pub users: HashSet<String>,
}

impl Redactors {
    fn allow(&self, user: &str) -> bool {
        self.everyone || self.users.contains(user)
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Attachment {
    pub name: String,
    pub kind: &'static str,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Reaction {
    pub emoji: String,
    pub count: usize,
    pub mine: bool,
    pub senders: Vec<String>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Message {
    pub id: String,
    pub author_id: String,
    /// Milliseconds since the epoch, as the server stamped it.
    pub ts_ms: i64,
    pub body: String,
    pub kind: String,
    pub edited: bool,
    /// Encrypted, and its keys have not arrived.
    pub locked: bool,
    pub attachments: Vec<Attachment>,
    pub reactions: Vec<Reaction>,
    pub replies: Vec<Message>,
}

impl RoomLog {
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// Adds an event at the end, unless it is already there. A decrypted
    /// copy of an event replaces the encrypted one it was.
    pub fn push(&mut self, event: Value) -> bool {
        let Some(id) = event_id(&event) else {
            return false;
        };
        if self.ids.contains(&id) {
            return self.replace(&id, event);
        }
        self.ids.insert(id);
        self.events.push(event);
        if self.events.len() > KEEP {
            let gone = self.events.remove(0);
            if let Some(id) = event_id(&gone) {
                self.ids.remove(&id);
            }
        }
        true
    }

    /// Puts older events (oldest first) before those it has.
    pub fn prepend(&mut self, older: Vec<Value>) -> bool {
        // The server sets a page's size: take at most what the log keeps,
        // the newest of them, whatever it sends.
        let skip = older.len().saturating_sub(KEEP);
        let mut fresh = Vec::new();
        for event in older.into_iter().skip(skip) {
            if let Some(id) = event_id(&event)
                && self.ids.insert(id)
            {
                fresh.push(event);
            }
        }
        if fresh.is_empty() {
            return false;
        }
        fresh.append(&mut self.events);
        self.events = fresh;
        // Over KEEP, the oldest go, as they do when `push` adds.
        let extra = self.events.len().saturating_sub(KEEP);
        for gone in self.events.drain(..extra) {
            if let Some(id) = event_id(&gone) {
                self.ids.remove(&id);
            }
        }
        true
    }

    /// The newest event's id, for a read receipt.
    pub fn latest_id(&self) -> Option<String> {
        self.events.last().and_then(event_id)
    }

    /// The ids of the events still encrypted, oldest first.
    pub fn locked_ids(&self) -> Vec<String> {
        self.events
            .iter()
            .filter(|e| kind(e) == "m.room.encrypted")
            .filter_map(event_id)
            .collect()
    }

    /// Forgets every event: a sync that skipped some leaves a gap.
    pub fn clear(&mut self) {
        self.events.clear();
        self.ids.clear();
        self.backfilled = false;
    }

    fn replace(&mut self, id: &str, event: Value) -> bool {
        let Some(slot) = self
            .events
            .iter_mut()
            .find(|e| event_id(e).as_deref() == Some(id))
        else {
            return false;
        };
        let was_locked = kind(slot) == "m.room.encrypted";
        let now_locked = kind(&event) == "m.room.encrypted";
        if was_locked && !now_locked {
            *slot = event;
            return true;
        }
        false
    }

    /// The event id of `user`'s reaction `key` to `target`, still standing.
    pub fn reaction_of(&self, user: &str, target: &str, key: &str) -> Option<String> {
        let redacted = self.redacted();
        self.events.iter().find_map(|event| {
            let id = event_id(event)?;
            let relation = relation(event)?;
            (kind(event) == "m.reaction"
                && sender(event) == user
                && !redacted.contains(&id)
                && relation.get("rel_type").and_then(Value::as_str) == Some("m.annotation")
                && relation.get("event_id").and_then(Value::as_str) == Some(target)
                && relation.get("key").and_then(Value::as_str) == Some(key))
            .then_some(id)
        })
    }

    /// The newest event of the thread rooted at `root`, for a reply's
    /// `m.in_reply_to`.
    pub fn thread_tail(&self, root: &str) -> String {
        self.events
            .iter()
            .rev()
            .find(|event| thread_root(event).as_deref() == Some(root))
            .and_then(event_id)
            .unwrap_or_else(|| root.to_owned())
    }

    /// The events taken back. A redaction counts when its sender wrote the
    /// event or may redact others' (the server enforces neither for what it
    /// relays); one the server applied itself (`redacted_because`) always.
    fn redacted(&self) -> HashSet<String> {
        let authors: HashMap<String, &str> = self
            .events
            .iter()
            .filter_map(|e| Some((event_id(e)?, sender(e))))
            .collect();
        let mut out = HashSet::new();
        for event in &self.events {
            if kind(event) == "m.room.redaction" {
                let target = event
                    .get("redacts")
                    .or_else(|| event.pointer("/content/redacts"))
                    .and_then(Value::as_str);
                let by = sender(event);
                if let Some(target) = target
                    && let Some(author) = authors.get(target)
                    && (*author == by || self.redactors.allow(by))
                {
                    out.insert(target.to_owned());
                }
            }
            if event.pointer("/unsigned/redacted_because").is_some()
                && let Some(id) = event_id(event)
            {
                out.insert(id);
            }
        }
        out
    }

    /// The messages to show, oldest first, with `self_id`'s reactions marked.
    pub fn project(&self, self_id: &str) -> Vec<Message> {
        let redacted = self.redacted();
        let live = |event: &&Value| event_id(event).is_some_and(|id| !redacted.contains(&id));

        // Each message's edits: when, the new content, and who sent it.
        let mut edits: HashMap<String, Vec<(i64, &Value, &str)>> = HashMap::new();
        // Each message's reactions: key, in order of arrival, and senders.
        let mut reactions: HashMap<String, Vec<(String, Vec<String>)>> = HashMap::new();
        for event in self.events.iter().filter(live) {
            let Some(relation) = relation(event) else {
                continue;
            };
            let rel = relation.get("rel_type").and_then(Value::as_str);
            let Some(target) = relation.get("event_id").and_then(Value::as_str) else {
                continue;
            };
            match (kind(event), rel) {
                ("m.room.message", Some("m.replace")) => {
                    let Some(new) = event.pointer("/content/m.new_content") else {
                        continue;
                    };
                    edits.entry(target.to_owned()).or_default().push((
                        timestamp(event),
                        new,
                        sender(event),
                    ));
                },
                ("m.reaction", Some("m.annotation")) => {
                    let Some(key) = relation.get("key").and_then(Value::as_str) else {
                        continue;
                    };
                    let list = reactions.entry(target.to_owned()).or_default();
                    let who = sender(event).to_owned();
                    match list.iter_mut().find(|(k, _)| k == key) {
                        Some((_, senders)) if !senders.contains(&who) => senders.push(who),
                        Some(_) => {},
                        None => list.push((key.to_owned(), vec![who])),
                    }
                },
                _ => {},
            }
        }
        let build = |event: &Value| -> Option<Message> {
            let id = event_id(event)?;
            let author = sender(event).to_owned();
            let locked = kind(event) == "m.room.encrypted";
            // Only the author may edit a message; the newest edit wins.
            let newest = edits.get(&id).and_then(|list| {
                list.iter()
                    .filter(|(_, _, by)| *by == author)
                    .max_by_key(|(ts, ..)| *ts)
            });
            let (content, edited) = match newest {
                Some((_, new, _)) if !locked => (*new, true),
                _ => (event.get("content").unwrap_or(&Value::Null), false),
            };
            let (body, kind_name, attachments) = if locked {
                (
                    "Waiting for the keys to decrypt this message.".to_owned(),
                    "locked".to_owned(),
                    Vec::new(),
                )
            } else if kind(event) == "m.sticker" {
                (String::new(), "sticker".to_owned(), vec![attachment(
                    content, "image",
                )])
            } else {
                render(content, has_reply(event))
            };
            let reactions = reactions
                .get(&id)
                .map(|list| {
                    list.iter()
                        .map(|(emoji, senders)| Reaction {
                            emoji: emoji.clone(),
                            count: senders.len(),
                            mine: senders.iter().any(|s| s == self_id),
                            senders: senders.clone(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(Message {
                id,
                author_id: author,
                ts_ms: timestamp(event),
                body,
                kind: kind_name,
                edited,
                locked,
                attachments,
                reactions,
                replies: Vec::new(),
            })
        };

        let mut top: Vec<Message> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut orphans: Vec<(String, Message)> = Vec::new();
        for event in self.events.iter().filter(live) {
            let shown = matches!(
                kind(event),
                "m.room.message" | "m.room.encrypted" | "m.sticker"
            );
            if !shown || is_edit(event) {
                continue;
            }
            let Some(message) = build(event) else {
                continue;
            };
            match thread_root(event) {
                Some(root) => match index.get(&root) {
                    Some(&at) => top[at].replies.push(message),
                    None => orphans.push((root, message)),
                },
                None => {
                    index.insert(message.id.clone(), top.len());
                    top.push(message);
                },
            }
        }
        // A reply whose root came later (or was never loaded) shows on its own.
        for (root, message) in orphans {
            match index.get(&root) {
                Some(&at) => top[at].replies.push(message),
                None => top.push(message),
            }
        }
        top.sort_by_key(|m| m.ts_ms);
        top
    }
}

fn render(content: &Value, reply: bool) -> (String, String, Vec<Attachment>) {
    let msgtype = content
        .get("msgtype")
        .and_then(Value::as_str)
        .unwrap_or("m.text");
    let body = content
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let kind = msgtype.trim_start_matches("m.").to_owned();
    match msgtype {
        "m.image" => (String::new(), kind, vec![attachment(content, "image")]),
        "m.video" => (String::new(), kind, vec![attachment(content, "video")]),
        "m.audio" => (String::new(), kind, vec![attachment(content, "audio")]),
        "m.file" => (String::new(), kind, vec![attachment(content, "doc")]),
        _ => {
            let text = if reply {
                strip_fallback(body)
            } else {
                body.to_owned()
            };
            (text, kind, Vec::new())
        },
    }
}

fn attachment(content: &Value, kind: &'static str) -> Attachment {
    let name = content
        .get("filename")
        .or_else(|| content.get("body"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("attachment");
    Attachment {
        name: name.to_owned(),
        kind,
    }
}

/// Drops the `> quoted` lines older clients put before a reply.
fn strip_fallback(body: &str) -> String {
    if !body.starts_with("> ") {
        return body.to_owned();
    }
    let rest: Vec<&str> = body
        .lines()
        .skip_while(|l| l.starts_with('>'))
        .skip_while(|l| l.is_empty())
        .collect();
    rest.join("\n")
}

pub fn event_id(event: &Value) -> Option<String> {
    event
        .get("event_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn kind(event: &Value) -> &str {
    event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn sender(event: &Value) -> &str {
    event
        .get("sender")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn timestamp(event: &Value) -> i64 {
    event
        .get("origin_server_ts")
        .and_then(Value::as_i64)
        .unwrap_or_default()
}

fn relation(event: &Value) -> Option<&Value> {
    event.pointer("/content/m.relates_to")
}

fn is_edit(event: &Value) -> bool {
    relation(event)
        .and_then(|r| r.get("rel_type"))
        .and_then(Value::as_str)
        == Some("m.replace")
}

fn has_reply(event: &Value) -> bool {
    relation(event).is_some_and(|r| r.get("m.in_reply_to").is_some())
}

fn thread_root(event: &Value) -> Option<String> {
    let relation = relation(event)?;
    (relation.get("rel_type").and_then(Value::as_str) == Some("m.thread")).then(|| {
        relation
            .get("event_id")
            .and_then(Value::as_str)
            .map(str::to_owned)
    })?
}

#[cfg(test)]
#[path = "timeline_tests.rs"]
mod tests;
