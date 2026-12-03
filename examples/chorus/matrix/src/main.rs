//! `chorus-matrix`: Chorus's Matrix backend, on matrix-rust-sdk.
//!
//! Chorus's provider runs it and trades JSON lines with it: commands on
//! stdin (`{"op":"login",...}`, see `protocol.rs`) and events on stdout
//! (`{"ev":"timeline",...}`). It keeps its session and the device's keys
//! in the folder given with `--data`, and leaves when stdin closes.

// matrix-sdk's futures nest deeper than the default limit lets a spawn check.
#![recursion_limit = "256"]

// keep-sorted start
mod engine;
mod live;
mod protocol;
mod rooms;
mod session;
mod timeline;
// keep-sorted end

use std::path::PathBuf;

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::mpsc,
};

use crate::{
    engine::Engine,
    protocol::{Out, read_line},
    session::Paths,
};

fn data_dir() -> PathBuf {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--data"
            && let Some(dir) = args.next()
        {
            return PathBuf::from(dir);
        }
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".local/share/moonframe/chorus/matrix")
}

#[tokio::main]
async fn main() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(value) = rx.recv().await {
            let mut line = serde_json::to_vec(&value).unwrap_or_default();
            line.push(b'\n');
            if stdout.write_all(&line).await.is_err() || stdout.flush().await.is_err() {
                break;
            }
        }
    });

    let out = Out(tx);
    let mut engine = Engine::new(out.clone(), Paths::new(&data_dir()));
    engine.hello();

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        match read_line(&line) {
            Some(Ok(command)) => engine.handle(command).await,
            Some(Err(error)) => out.notice(format!("unknown command: {error}"), "danger"),
            None => {},
        }
    }
    // The sync task holds a sender too: stop it, so the writer can finish
    // what is queued and the program leave.
    engine.shutdown();
    drop(engine);
    drop(out);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), writer).await;
}
