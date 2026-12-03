//! The engine on its own, for trying it without an app:
//!
//! - `probe PATH...`: what the files hold, with their thumbnails and peaks.
//! - `export DOCUMENT.json OUT.mp4 [hevc]`: a movie, with its progress.
//! - `play DOCUMENT.json [SECONDS]`: plays it, sound and ring, saying where
//!   it is each half second.

use {
    crate::{
        export::{Export, Options},
        files::Files,
        player::Player,
    },
    moonframe_edit::Document,
    serde_json::json,
    std::{
        thread,
        time::{Duration, Instant},
    },
};

pub fn run(arguments: &[String]) -> i32 {
    let result = match arguments.split_first() {
        Some((command, rest)) if command == "probe" && !rest.is_empty() => probe(rest),
        Some((command, [document, out, more @ ..])) if command == "export" => {
            export(document, out, more.first().is_some_and(|codec| codec == "hevc"))
        },
        Some((command, [path])) if command == "scrub" => scrub(path),
        Some((command, [document, more @ ..])) if command == "play" => {
            play(document, more.first().and_then(|seconds| seconds.parse().ok()))
        },
        _ => Err("usage: moonframe-media-engine probe PATH... | export DOCUMENT.json OUT.mp4 [hevc] | play DOCUMENT.json [SECONDS]".into()),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            1
        },
    }
}

fn probe(paths: &[String]) -> Result<(), String> {
    let mut files = Files::new();
    for path in paths {
        files.want(path);
    }
    loop {
        thread::sleep(Duration::from_millis(50));
        let table = files.table();
        if paths
            .iter()
            .all(|path| table[path]["pending"] == json!(false))
        {
            println!("{table:#}");
            return Ok(());
        }
    }
}

fn document(path: &str) -> Result<Document, String> {
    let text = std::fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))?;
    Document::from_json(&text)
}

fn export(document_path: &str, out: &str, hevc: bool) -> Result<(), String> {
    let document = document(document_path)?;
    let options = Options {
        path: out.into(),
        hevc,
        size: None,
        bitrate: None,
    };
    let began = Instant::now();
    let export = Export::start(document, options);
    while export.running() {
        thread::sleep(Duration::from_millis(250));
        eprintln!("{}", export.state());
    }
    let state = export.state();
    println!("{state}");
    if state["state"] != json!("done") {
        return Err(format!("export {}", state["state"]));
    }
    eprintln!("exported in {:.1} s", began.elapsed().as_secs_f64());
    Ok(())
}

fn play(document_path: &str, seconds: Option<f64>) -> Result<(), String> {
    let document = document(document_path)?;
    let length = document.duration();
    let player = Player::new(&format!("{}-cli", moonframe_media::RING));
    player.set_document(document);
    player.play();
    let began = Instant::now();
    let limit = seconds.unwrap_or(length + 0.5);
    while began.elapsed().as_secs_f64() < limit {
        thread::sleep(Duration::from_millis(500));
        player.tick();
        let shared = &player.shared;
        eprintln!(
            "{:.2} s playing={} written={} skipped={}",
            player.position(),
            player.playing(),
            shared.written.load(std::sync::atomic::Ordering::Relaxed),
            shared.skipped.load(std::sync::atomic::Ordering::Relaxed),
        );
        if !player.playing() {
            break;
        }
    }
    Ok(())
}

/// Times frames found at scattered times, as scrubbing asks for them.
fn scrub(path: &str) -> Result<(), String> {
    let mut source = crate::video::VideoSource::open(path)?;
    let mut times = Vec::new();
    for at in [3.3, 17.1, 9.7, 1.2, 12.5, 12.7, 12.9, 13.1, 5.5, 15.0] {
        let began = Instant::now();
        source.rgba_at(at, 1280, 720)?;
        times.push(began.elapsed().as_secs_f64() * 1000.);
    }
    let began = Instant::now();
    for frame in 0..50 {
        source.rgba_at(5.0 + f64::from(frame) / 25., 1280, 720)?;
    }
    let playing = began.elapsed().as_secs_f64() * 1000. / 50.;
    println!("scrub ms: {times:.0?}; playing: {playing:.1} ms a frame");
    Ok(())
}
