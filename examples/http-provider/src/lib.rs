//! A provider that reads status pages over the `http` capability; see
//! docs/wasm-providers.md.
//!
//! - Every tick it `fetch`es GitHub's status, a host its provider.toml
//!   names, and publishes it as `github`.
//! - `{ watch = "https://status.example.org/api/v2/status.json" }` from a mod
//!   `send`s a request to that page, whose host the mod `status` first
//!   granted (provider.toml's `[http] grants`) with
//!   `{ to = "app:allow-http", msg = { provider = "http-example", host = ... } }`.
//!   The answer comes to `receive` as `{ http = { id, tag, status, body } }`,
//!   and is published as `watched`. The page is kept in `storage`, so the
//!   next launch watches it again.
use {
    moonframe_provider::{Provider, host_call},
    serde_json::{Value, json},
};

const GITHUB: &str = "https://www.githubstatus.com/api/v2/status.json";

#[derive(Default)]
pub struct Status {
    github: Value,
    watched: Value,
    /// The page kept from the last launch, sent for at the first tick.
    kept: Option<String>,
}

impl Status {
    fn published(&self) -> Value {
        json!({ "github": self.github, "watched": self.watched })
    }
}

/// A status page's `status.description`, or why there is none.
fn description(answer: &Value) -> Value {
    if let Some(error) = answer.get("error") {
        return json!({ "error": error });
    }
    let status = answer["status"].as_u64().unwrap_or(0);
    let page: Value = answer["body"]
        .as_str()
        .and_then(|body| serde_json::from_str(body).ok())
        .unwrap_or(Value::Null);
    match page["status"]["description"].as_str() {
        Some(text) if status == 200 => json!({ "description": text }),
        _ => json!({ "error": format!("status {status}") }),
    }
}

impl Provider for Status {
    fn start(_: Value) -> Result<Self, String> {
        let kept: Value = host_call("storage", "get", &json!({ "key": "watch" }))?;
        Ok(Self {
            kept: kept["value"].as_str().map(str::to_owned),
            ..Self::default()
        })
    }

    fn tick(&mut self) -> Option<Value> {
        if let Some(url) = self.kept.take() {
            self.watch(&url);
        }
        let answer = host_call("http", "fetch", &json!({ "url": GITHUB, "timeout": 10 }))
            .unwrap_or_else(|error: String| json!({ "error": error }));
        self.github = description(&answer);
        Some(self.published())
    }

    fn receive(&mut self, message: Value) -> Option<Value> {
        if let Some(answer) = message.get("http") {
            self.watched = description(answer);
            return Some(self.published());
        }
        let url = message.get("watch")?.as_str()?;
        let kept: Result<Value, String> =
            host_call("storage", "set", &json!({ "key": "watch", "value": url }));
        if let Err(error) = kept {
            self.watched = json!({ "error": error });
        }
        self.watch(url);
        Some(self.published())
    }
}

impl Status {
    /// Sends for `url`; its answer comes to `receive`.
    fn watch(&mut self, url: &str) {
        let sent: Result<Value, String> =
            host_call("http", "send", &json!({ "url": url, "tag": "watch" }));
        if let Err(error) = sent {
            self.watched = json!({ "error": error });
        }
    }
}

moonframe_provider::export!(Status);
