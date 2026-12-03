//! Moonframe's media engine. The `media` provider (crates/moonframe-media,
//! the `native` feature) starts it and relays: messages come on stdin as
//! `{"from": MOD, "message": ...}` lines; it answers on stdout with
//! `{"publish": STATE}` lines (`app.media`) and `{"send": {"to": MOD,
//! "msg": ...}}` lines (a reply to one mod).
//!
//! Messages (`docs/media.md` has the whole of it):
//! `{ open = DOCUMENT }`, `"close"`, `"play"`, `"pause"`, `"toggle"`,
//! `{ seek = SECONDS }`, `{ scrub = SECONDS }`, `{ loop = { from, to } }`
//! or `{ loop = false }`, `{ volume = 0-1 }`, `{ preview = PIXELS }`,
//! `{ probe = PATH or { PATH, ... } }`, `{ peaks = { path, rate, from, to } }`,
//! `{ export = { path, codec, width, height, bitrate } }` and
//! `{ export = false }` to cancel.
//!
//! On its own, for trying without an app: `moonframe-media-engine probe
//! PATH`, `export DOCUMENT.json OUT.mp4 [hevc]`, `play DOCUMENT.json
//! [SECONDS]`.

// keep-sorted start
mod audio;
mod cache;
mod cli;
mod engine;
mod export;
mod files;
mod output;
mod player;
mod probe;
mod render;
mod thumbs;
mod video;
mod waveform;
// keep-sorted end

use {
    serde_json::Value,
    std::{
        io::BufRead,
        sync::mpsc::{self, RecvTimeoutError},
        thread,
        time::Duration,
    },
};

/// How often state goes out while something changes.
const TICK: Duration = Duration::from_millis(50);

fn main() {
    if let Err(error) = ffmpeg_next::init() {
        eprintln!("FFmpeg: {error}");
        std::process::exit(1);
    }
    ffmpeg_next::util::log::set_level(ffmpeg_next::util::log::Level::Error);
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if !arguments.is_empty() {
        std::process::exit(cli::run(&arguments));
    }
    let mut engine = engine::Engine::new();
    let (sender, messages) = mpsc::channel::<Option<(String, Value)>>();
    thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else {
                break;
            };
            match serde_json::from_str::<Value>(&line) {
                Ok(value) => {
                    let from = value
                        .get("from")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let message = value.get("message").cloned().unwrap_or(value);
                    if sender.send(Some((from, message))).is_err() {
                        return;
                    }
                },
                Err(_) => eprintln!("not a message: {line}"),
            }
        }
        let _ = sender.send(None);
    });
    engine.publish();
    loop {
        let first = match messages.recv_timeout(TICK) {
            Ok(Some(message)) => Some(message),
            Ok(None) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => None,
        };
        // Everything waiting at once: of several seeks, the last is enough.
        let mut batch: Vec<(String, Value)> = first.into_iter().collect();
        let mut closed = false;
        for message in messages.try_iter() {
            match message {
                Some(message) => batch.push(message),
                None => closed = true,
            }
        }
        let seeks = |message: &Value| message.get("seek").or(message.get("scrub")).is_some();
        let last_seek = batch.iter().rposition(|(_, message)| seeks(message));
        for (index, (from, message)) in batch.iter().enumerate() {
            if seeks(message) && Some(index) != last_seek {
                continue;
            }
            engine.obey(from, message);
        }
        engine.tick();
        engine.publish();
        if closed {
            break;
        }
    }
}
