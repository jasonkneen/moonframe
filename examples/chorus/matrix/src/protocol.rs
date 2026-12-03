//! Chorus's backend protocol (examples/chorus/BACKENDS.md): one JSON value
//! per line, commands in on stdin and events out on stdout. Run as the
//! `chorus-matrix` provider, each command comes wrapped by Moonframe as
//! `{"from": "<mod>", "message": {...}}`, and only the `backends` mod may
//! give them.

use {
    serde::Deserialize,
    serde_json::{Value, json},
    std::collections::HashMap,
    tokio::sync::mpsc::UnboundedSender,
};

/// The mod that relays Chorus's commands; nobody else drives this backend.
const RELAY: &str = "backends";

/// What `hello` says about this backend: its name, sign-in fields and
/// actions, as the sign-in dialog draws them.
pub const HELLO: &str = include_str!("../../providers/chorus-matrix/hello.json");

/// The sign-in dialog's fields.
#[derive(Debug, Default, Deserialize)]
pub struct LoginFields {
    #[serde(default)]
    pub homeserver: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub recovery_key: Option<String>,
}

/// What the provider asks for.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Command {
    // keep-sorted start
    /// One of the actions `hello` lists: `recover` unlocks message history
    /// with the account's recovery key.
    Action {
        action: String,
        #[serde(default)]
        fields: HashMap<String, String>,
    },
    /// Starts a direct chat; `request` comes back on its `opened`.
    CreateDm {
        user_ids: Vec<String>,
        #[serde(default)]
        request: Option<String>,
    },
    CreateRoom {
        name: String,
        #[serde(default)]
        private: bool,
    },
    Edit {
        room_id: String,
        event_id: String,
        text: String,
    },
    /// Says what this backend is (`hello`) and where it stands.
    Hello,
    Join {
        room_id: String,
    },
    Leave {
        room_id: String,
    },
    /// Signs in with a password, replacing any saved session.
    Login {
        fields: LoginFields,
    },
    /// Stops syncing; `forget` also signs the device out and drops its keys.
    Logout {
        #[serde(default)]
        forget: bool,
    },
    /// Loads a page of older messages for a room.
    Older {
        room_id: String,
    },
    /// Shows a room: its history, its members, and marks it read.
    Open {
        room_id: String,
    },
    /// Adds `key` to a message, or takes it back when it is already there.
    React {
        room_id: String,
        event_id: String,
        key: String,
    },
    Redact {
        room_id: String,
        event_id: String,
    },
    /// Signs in again with the saved session, if there is one.
    Restore,
    Send {
        room_id: String,
        text: String,
        #[serde(default)]
        thread_root: Option<String>,
    },
    SetTopic {
        room_id: String,
        topic: String,
    },
    Typing {
        room_id: String,
        typing: bool,
    },
    // keep-sorted end
}

/// Reads one input line: a bare command, or one Moonframe wraps. `None`
/// for what is not for this backend (another mod, the app's own news).
pub fn read_line(line: &str) -> Option<Result<Command, String>> {
    let value: Value = serde_json::from_str(line).map_err(|e| e.to_string()).ok()?;
    let command = match value.get("message") {
        Some(message) if value.get("from").is_some() => {
            if value.get("from").and_then(Value::as_str) != Some(RELAY) {
                return None;
            }
            message.clone()
        },
        _ => value,
    };
    command.get("op")?;
    Some(serde_json::from_value(command).map_err(|e| e.to_string()))
}

/// Where events go: the writer prints each as a line.
#[derive(Clone)]
pub struct Out(pub UnboundedSender<Value>);

impl Out {
    pub fn emit(&self, event: &str, mut fields: Value) {
        if let Value::Object(map) = &mut fields {
            map.insert("ev".to_owned(), Value::String(event.to_owned()));
        }
        let _ = self.0.send(fields);
    }

    /// A short note for the user (a failed send, a joined room).
    pub fn notice(&self, text: impl Into<String>, tone: &str) {
        self.emit("notice", json!({ "text": text.into(), "tone": tone }));
    }
}

#[cfg(test)]
mod tests {
    use super::Command;

    #[test]
    fn commands_read_from_their_op() {
        let send: Command =
            serde_json::from_str(r#"{"op":"send","room_id":"!r:x","text":"hi"}"#).unwrap();
        assert!(matches!(send, Command::Send {
            thread_root: None,
            ..
        }));
        let login: Command = serde_json::from_str(
            r#"{"op":"login","fields":{"homeserver":"x","user":"a","password":"p"}}"#,
        )
        .unwrap();
        assert!(matches!(login, Command::Login { fields } if fields.recovery_key.is_none()));
        let logout: Command = serde_json::from_str(r#"{"op":"logout"}"#).unwrap();
        assert!(matches!(logout, Command::Logout { forget: false }));
        let dm: Command =
            serde_json::from_str(r#"{"op":"create_dm","user_ids":["@b:x"]}"#).unwrap();
        assert!(matches!(dm, Command::CreateDm { .. }));
    }

    #[test]
    fn only_the_relay_mod_is_heard() {
        let wrapped = |from: &str| {
            format!(r#"{{"from":"{from}","message":{{"op":"open","room_id":"!r:x"}}}}"#)
        };
        assert!(matches!(
            super::read_line(&wrapped("backends")),
            Some(Ok(Command::Open { .. }))
        ));
        assert!(super::read_line(&wrapped("feed")).is_none());
        assert!(super::read_line(r#"{"from":"","message":{"project":"/x"}}"#).is_none());
        assert!(matches!(
            super::read_line(r#"{"op":"hello"}"#),
            Some(Ok(Command::Hello))
        ));
        assert!(matches!(super::read_line(r#"{"op":"nope"}"#), Some(Err(_))));
    }

    #[test]
    fn hello_names_the_backend() {
        let hello: serde_json::Value = serde_json::from_str(super::HELLO).unwrap();
        assert_eq!(hello["id"], "matrix");
        assert!(hello["fields"].as_array().is_some_and(|f| !f.is_empty()));
    }
}
