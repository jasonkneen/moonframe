//! `moonframe mcp edit`: a Model Context Protocol server over stdio
//! (JSON-RPC 2.0, one message a line) whose tools let an agent read and
//! change the edit open in the app: `edit_get`, `edit_apply`, `edit_undo`,
//! `edit_seek`. Each change goes through the app's `edit` provider (by the
//! folder in [`crate::mailbox`]) as one undoable step, as a drag does.

use {
    crate::mailbox,
    serde_json::{Value, json},
    std::{
        io::{BufRead, Write},
        path::{Path, PathBuf},
        time::{Duration, Instant},
    },
};

const PROTOCOL: &str = "2025-06-18";
const MOST_LINE: usize = 4 << 20;
/// How long a change waits for the app to answer.
const WAIT: Duration = Duration::from_secs(10);

const OPS: &str = "Operations, applied in order as one undoable step, all or none. Times are seconds, snapped to frames. Each is an object with `op`: \
insert {track, clip: {id (\"\" for a fresh one), start, duration, media?, in?, text?, name?, link?}, ripple?}; \
remove {clip, ripple?} (linked clips go too); move {clip, start, track?}; \
trim {clip, edge: start|end, to, ripple?}; split {clip, at}; \
cut_range {from, to, tracks?} (takes the time out of the sequence: what lies in it goes, what follows moves up; the way to remove pauses or a false start); \
set {clip, props} (text, name, gain_db, gain: [{at, db}], fade_in, fade_out, color: {temperature, tint, exposure, contrast, saturation, shadows, highlights}; null removes); \
set_track {track, props} (name, muted, hidden, locked, gain_db); add_track {track: {id, kind: video|audio|title|caption, name}, index?}; remove_track {track}; \
mark {marker: {id, at, label, tone?}}; unmark {id}; add_media {id, media: {path, name, duration}}; remove_media {id}.";

fn tools() -> Value {
    json!([
        {
            "name": "edit_get",
            "description": "Read the edit open in the app: its tracks and clips (ids, start, duration, media, in, text), markers, media, the playhead and the clips the user chose. `summary` gives one line per clip instead of JSON.",
            "inputSchema": { "type": "object", "properties": { "summary": { "type": "boolean" } } },
        },
        {
            "name": "edit_apply",
            "description": format!("Change the edit open in the app, shown to the user at once and undoable in one step. {OPS}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "ops": { "type": "array", "items": { "type": "object" } },
                    "label": { "type": "string", "description": "What the step does, for the undo menu: \"Cut the false start\"." },
                },
                "required": ["ops", "label"],
            },
        },
        {
            "name": "edit_undo",
            "description": "Undo the last step (yours or the user's); `redo: true` redoes instead.",
            "inputSchema": { "type": "object", "properties": { "redo": { "type": "boolean" } } },
        },
        {
            "name": "edit_seek",
            "description": "Move the playhead to `t` seconds, to show the user a moment, and optionally choose clips.",
            "inputSchema": {
                "type": "object",
                "properties": { "t": { "type": "number" }, "select": { "type": "array", "items": { "type": "string" } } },
                "required": ["t"],
            },
        },
    ])
}

pub struct Server {
    dir: PathBuf,
    agent: String,
}

impl Server {
    pub fn new(dir: &Path, agent: Option<String>) -> Self {
        Self {
            dir: dir.to_owned(),
            agent: agent
                .filter(|a| !a.is_empty())
                .unwrap_or_else(|| "agent".to_owned()),
        }
    }

    pub fn serve(
        &mut self,
        mut input: impl BufRead,
        mut output: impl Write,
    ) -> std::io::Result<()> {
        let mut line = String::new();
        loop {
            line.clear();
            if input.read_line(&mut line)? == 0 {
                break;
            }
            let text = line.trim_end_matches(['\r', '\n']);
            if text.trim().is_empty() {
                continue;
            }
            if let Some(answer) = self.answer(text) {
                writeln!(output, "{answer}")?;
                output.flush()?;
            }
        }
        Ok(())
    }

    /// The answer to one line, `None` for a notification.
    pub fn answer(&mut self, line: &str) -> Option<Value> {
        if line.len() > MOST_LINE {
            return Some(error(Value::Null, -32600, "request too large"));
        }
        let request: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => return Some(error(Value::Null, -32700, &e.to_string())),
        };
        let id = request.get("id").cloned()?;
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        let result = match request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "initialize" => json!({
                "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "moonframe-edit", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Read the user's video edit with edit_get and change it with edit_apply: one call per request, with a short label, so the user undoes it in one step.",
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools() }),
            "tools/call" => {
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let args = params.get("arguments").cloned().unwrap_or(Value::Null);
                match self.call(name, &args) {
                    Ok(text) => json!({ "content": [{ "type": "text", "text": text }] }),
                    Err(text) => {
                        json!({ "content": [{ "type": "text", "text": text }], "isError": true })
                    },
                }
            },
            other => return Some(error(id, -32601, &format!("no method `{other}`"))),
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    fn call(&self, tool: &str, args: &Value) -> Result<String, String> {
        match tool {
            "edit_get" => {
                let current = mailbox::read(&self.dir.join("current.json"))
                    .ok_or("no edit is open: start the app with an edit")?;
                if args
                    .get("summary")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    Ok(summary(&current))
                } else {
                    Ok(current.to_string())
                }
            },
            "edit_apply" => {
                let ops = args.get("ops").cloned().ok_or("give `ops`")?;
                let label = args
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("Agent edit");
                let reply = self.ask(json!({ "apply": ops, "label": label, "by": self.agent }))?;
                Ok(format!(
                    "Done: \"{label}\". The edit is {:.2} s long now (revision {}).",
                    reply.get("duration").and_then(Value::as_f64).unwrap_or(0.0),
                    reply.get("revision").and_then(Value::as_u64).unwrap_or(0)
                ))
            },
            "edit_undo" => {
                let redo = args.get("redo").and_then(Value::as_bool).unwrap_or(false);
                let request = if redo {
                    json!({ "redo": true })
                } else {
                    json!({ "undo": true })
                };
                let reply = self.ask(request)?;
                Ok(format!(
                    "{} (revision {}).",
                    if redo {
                        "Redone"
                    } else {
                        "Undone"
                    },
                    reply.get("revision").and_then(Value::as_u64).unwrap_or(0)
                ))
            },
            "edit_seek" => {
                let t = args.get("t").and_then(Value::as_f64).ok_or("give `t`")?;
                self.ask(json!({ "seek": t }))?;
                if let Some(ids) = args.get("select") {
                    self.ask(json!({ "select": ids }))?;
                }
                Ok(format!("The playhead is at {t:.2} s."))
            },
            other => Err(format!("no tool `{other}`")),
        }
    }

    /// Leaves `request` in the inbox and waits for the app's answer.
    fn ask(&self, request: Value) -> Result<Value, String> {
        let name = format!("{}.json", mailbox::fresh_name());
        let inbox = mailbox::inbox(&self.dir);
        mailbox::write(&inbox.join(&name), &request)
            .map_err(|e| format!("cannot reach the app: {e}"))?;
        let reply_path = inbox.join(name.replace(".json", ".reply.json"));
        let start = Instant::now();
        while start.elapsed() < WAIT {
            if let Some(reply) = mailbox::read(&reply_path) {
                let _ = std::fs::remove_file(&reply_path);
                return match reply.get("error").and_then(Value::as_str) {
                    Some(why) => Err(why.to_owned()),
                    None => Ok(reply),
                };
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        let _ = std::fs::remove_file(inbox.join(&name));
        Err(
            "the app did not answer: is Cutaway (or another app with the edit provider) open?"
                .to_owned(),
        )
    }
}

/// One line per track and clip.
fn summary(current: &Value) -> String {
    let doc = &current["document"];
    let mut lines = vec![format!(
        "\"{}\", {:.2} s, playhead {:.2} s, selected {}",
        doc["name"].as_str().unwrap_or(""),
        current["duration"].as_f64().unwrap_or(0.0),
        current["playhead"].as_f64().unwrap_or(0.0),
        current["selected"]
    )];
    for track in doc["tracks"].as_array().into_iter().flatten() {
        lines.push(format!(
            "{} ({}, {})",
            track["id"].as_str().unwrap_or(""),
            track["kind"].as_str().unwrap_or(""),
            track["name"].as_str().unwrap_or("")
        ));
        for clip in track["clips"].as_array().into_iter().flatten() {
            let start = clip["start"].as_f64().unwrap_or(0.0);
            let end = start + clip["duration"].as_f64().unwrap_or(0.0);
            let what = clip["text"]
                .as_str()
                .map(|t| format!("\"{t}\""))
                .unwrap_or_else(|| {
                    format!(
                        "{} from {:.2}",
                        clip["media"].as_str().unwrap_or(""),
                        clip["in"].as_f64().unwrap_or(0.0)
                    )
                });
            lines.push(format!(
                "  {} {start:.2}-{end:.2} {what}",
                clip["id"].as_str().unwrap_or("")
            ));
        }
    }
    lines.join("\n")
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}
