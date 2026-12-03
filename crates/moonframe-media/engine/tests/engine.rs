//! The engine as an app drives it: real files (made by the `ffmpeg` command,
//! skipped without it), messages on stdin, state on stdout, and frames read
//! back from the ring.

#![allow(clippy::unwrap_used, clippy::expect_used, unsafe_code)]

use {
    moonframe_frames::Reader,
    serde_json::{Value, json},
    std::{
        io::{BufRead, BufReader, Write},
        path::{Path, PathBuf},
        process::{Child, ChildStdin, Command, Stdio},
        sync::mpsc::{self, Receiver},
        thread,
        time::{Duration, Instant},
    },
};

const ENGINE: &str = env!("CARGO_BIN_EXE_moonframe-media-engine");

/// A folder of test files: a test pattern with a 440 Hz tone, and a red
/// picture with an 880 Hz one. None without `ffmpeg`.
fn fixtures(name: &str) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join(format!("moonframe-media-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let make = |file: &str, video: &str, tone: u32, seconds: u32| {
        Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg(format!("{video}:duration={seconds}"))
            .args(["-f", "lavfi", "-i"])
            .arg(format!(
                "sine=frequency={tone}:duration={seconds}:sample_rate=48000"
            ))
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(dir.join(file))
            .status()
    };
    let made = make("pattern.mp4", "testsrc2=size=320x180:rate=25", 440, 6)
        .and_then(|_| make("red.mp4", "color=c=red:size=160x90:rate=25", 880, 4));
    match made {
        Ok(status) if status.success() => Some(dir),
        Ok(_) => {
            // No libx264: VideoToolbox's encoder then.
            let status = Command::new("sh")
                .arg("-c")
                .arg(format!(
                    "cd '{}' && ffmpeg -hide_banner -loglevel error -y -f lavfi -i testsrc2=size=320x180:rate=25:duration=6 -f lavfi -i sine=frequency=440:duration=6:sample_rate=48000 -c:v h264_videotoolbox -c:a aac -shortest pattern.mp4 && ffmpeg -hide_banner -loglevel error -y -f lavfi -i color=c=red:size=160x90:rate=25:duration=4 -f lavfi -i sine=frequency=880:duration=4:sample_rate=48000 -c:v h264_videotoolbox -c:a aac -shortest red.mp4",
                    dir.display()
                ))
                .status()
                .ok()?;
            status.success().then_some(dir)
        },
        Err(_) => {
            eprintln!("no ffmpeg command: skipped");
            None
        },
    }
}

fn document(dir: &Path) -> Value {
    json!({
        "fps": 25, "width": 320, "height": 180, "sample_rate": 48000,
        "media": {
            "m1": { "path": dir.join("pattern.mp4") },
            "m2": { "path": dir.join("red.mp4") },
        },
        "tracks": [
            { "id": "V2", "kind": "video", "clips": [
                { "id": "o1", "media": "m2", "start": 1.0, "in": 0.0, "duration": 1.0 } ] },
            { "id": "V1", "kind": "video", "clips": [
                { "id": "v1", "media": "m1", "start": 0.0, "in": 2.0, "duration": 3.0 } ] },
            { "id": "A1", "kind": "audio", "gain_db": -6, "clips": [
                { "id": "a1", "media": "m1", "start": 0.0, "in": 2.0, "duration": 3.0 } ] },
            { "id": "A2", "kind": "audio", "muted": true, "clips": [
                { "id": "a2", "media": "m2", "start": 0.0, "in": 0.0, "duration": 3.0 } ] },
        ],
    })
}

struct Engine {
    child: Child,
    input: ChildStdin,
    lines: Receiver<Value>,
    state: Value,
}

impl Engine {
    fn start(cache: &Path) -> Self {
        let mut child = Command::new(ENGINE)
            .env("MOONFRAME_MEDIA_SILENT", "1")
            .env("MOONFRAME_MEDIA_CACHE", cache)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else {
                    return;
                };
                if sender.send(serde_json::from_str(&line).unwrap()).is_err() {
                    return;
                }
            }
        });
        Self {
            child,
            input,
            lines,
            state: Value::Null,
        }
    }

    fn send(&mut self, message: Value) {
        writeln!(
            self.input,
            "{}",
            json!({ "from": "test", "message": message })
        )
        .unwrap();
    }

    /// Waits for a line `found` accepts: a publish (the state) or a send.
    fn wait(&mut self, what: &str, found: impl Fn(&Value) -> bool) -> Value {
        let until = Instant::now() + Duration::from_secs(60);
        while Instant::now() < until {
            let Ok(line) = self.lines.recv_timeout(Duration::from_millis(100)) else {
                continue;
            };
            if let Some(state) = line.get("publish") {
                self.state = state.clone();
            }
            if found(&line) {
                return line;
            }
        }
        panic!("waited in vain for {what}; last state {:#}", self.state);
    }

    fn state(&mut self, what: &str, found: impl Fn(&Value) -> bool) -> Value {
        self.wait(what, |line| line.get("publish").is_some_and(&found))["publish"].clone()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The colour in the middle of the newest frame in `ring`.
fn middle(ring: &str) -> [u8; 3] {
    let reader = Reader::open(ring).unwrap();
    reader
        .read(reader.latest(), |info, pixels, bytes| {
            // SAFETY: `read` hands out `bytes` readable bytes.
            let pixels = unsafe { std::slice::from_raw_parts(pixels, bytes) };
            let at =
                (info.height as usize / 2) * info.stride as usize + (info.width as usize / 2) * 4;
            [pixels[at], pixels[at + 1], pixels[at + 2]]
        })
        .unwrap()
}

fn red(colour: [u8; 3]) -> bool {
    colour[0] > 200 && colour[1] < 60 && colour[2] < 60
}

/// The loudest peak of a file, through the engine's own probe.
fn loudest(file: &Path, cache: &Path) -> (Value, f64) {
    let output = Command::new(ENGINE)
        .args(["probe".as_ref(), file.as_os_str()])
        .env("MOONFRAME_MEDIA_CACHE", cache)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let table: Value = serde_json::from_slice(&output.stdout).unwrap();
    let found = table[file.to_str().unwrap()].clone();
    let peaks: Value = serde_json::from_str(
        &std::fs::read_to_string(found["peaks"]["file"].as_str().unwrap()).unwrap(),
    )
    .unwrap();
    let loudest = peaks["peaks"]
        .as_array()
        .unwrap()
        .iter()
        .skip(20)
        .map(|peak| peak.as_f64().unwrap())
        .fold(0., f64::max);
    (found, loudest)
}

#[test]
fn probes_make_thumbnails_and_peaks() {
    let Some(dir) = fixtures("probe") else {
        return;
    };
    let (found, loudest) = loudest(&dir.join("pattern.mp4"), &dir.join("cache"));
    assert_eq!(found["duration"], json!(6.0));
    assert_eq!(
        (found["width"].clone(), found["height"].clone()),
        (json!(320), json!(180))
    );
    assert_eq!(found["fps"], json!(25.0));
    assert_eq!(
        (found["video"].clone(), found["audio"].clone()),
        (json!(true), json!(true))
    );
    let files = found["thumbs"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 3, "one each 2 s");
    assert!(
        files
            .iter()
            .all(|file| Path::new(file.as_str().unwrap()).exists())
    );
    assert_eq!(found["peaks"]["count"], json!(600), "100 a second");
    // The tone's amplitude is 1/8.
    assert!((loudest - 0.125).abs() < 0.01, "{loudest}");
}

#[test]
fn plays_composites_and_exports_a_document() {
    let Some(dir) = fixtures("play") else {
        return;
    };
    let mut engine = Engine::start(&dir.join("cache"));
    let mut document = document(&dir);
    engine.send(json!({ "open": document }));
    let state = engine.state("probes", |state| {
        state["files"].as_object().is_some_and(|files| {
            files.len() == 2 && files.values().all(|file| file["pending"] == json!(false))
        })
    });
    assert_eq!(state["duration"], json!(3.0));
    let ring = state["ring"].as_str().unwrap().to_owned();

    // Paused, a seek draws its frame: V2's red over V1.
    engine.send(json!({ "seek": 1.5 }));
    let written = engine.state("the frame at 1.5", |state| state["playhead"] == json!(1.5))["preview"]["written"].clone();
    engine.state("a frame drawn", |state| {
        state["preview"]["written"] != written || state["preview"]["width"] == json!(320)
    });
    thread::sleep(Duration::from_millis(200));
    assert!(red(middle(&ring)), "{:?}", middle(&ring));
    engine.send(json!({ "seek": 0.5 }));
    engine.state("the frame at 0.5", |state| state["playhead"] == json!(0.5));
    thread::sleep(Duration::from_millis(200));
    assert!(!red(middle(&ring)), "V1 alone at 0.5");

    // A hidden track shows nothing.
    document["tracks"][0]["hidden"] = json!(true);
    engine.send(json!({ "open": document }));
    engine.send(json!({ "seek": 1.5 }));
    engine.state("the frame at 1.5", |state| state["playhead"] == json!(1.5));
    thread::sleep(Duration::from_millis(200));
    assert!(!red(middle(&ring)), "V2 hidden");
    document["tracks"][0]["hidden"] = json!(false);
    engine.send(json!({ "open": document }));

    // Playing runs the clock on, and stops at the end.
    engine.send(json!("play"));
    engine.state("playing", |state| {
        state["playing"] == json!(true) && state["playhead"].as_f64().unwrap() > 2.
    });
    engine.state("the end", |state| state["playing"] == json!(false));
    assert_eq!(engine.state["playhead"], json!(3.0));

    // A loop plays its range over and over.
    engine.send(json!({ "loop": { "from": 0.5, "to": 1.0 } }));
    engine.send(json!("play"));
    engine.state("looping", |state| state["playing"] == json!(true));
    thread::sleep(Duration::from_millis(1500));
    engine.send(json!("pause"));
    let at = engine.state("paused", |state| state["playing"] == json!(false))["playhead"]
        .as_f64()
        .unwrap();
    assert!((0.5..=1.0).contains(&at), "{at}");
    engine.send(json!({ "loop": false }));

    // Peaks go to the mod that asked.
    let path = dir.join("pattern.mp4");
    engine.send(json!({ "peaks": { "path": path, "rate": 2, "from": 1, "to": 3 } }));
    let reply = engine.wait("peaks", |line| line.get("send").is_some())["send"].clone();
    assert_eq!(reply["to"], json!("test"));
    assert_eq!(reply["msg"]["peaks"]["values"].as_array().unwrap().len(), 4);

    // The export: the movie, with A1 6 dB down and A2 muted.
    let movie = dir.join("out.mp4");
    engine.send(json!({ "export": { "path": movie } }));
    let done = engine.state("the export", |state| {
        state["export"]["state"]
            .as_str()
            .is_some_and(|state| state != "running")
    });
    assert_eq!(
        done["export"]["state"],
        json!("done"),
        "{:#}",
        done["export"]
    );
    let (found, loudest) = loudest(&movie, &dir.join("cache"));
    assert!(
        (found["duration"].as_f64().unwrap() - 3.0).abs() < 0.1,
        "{found:#}"
    );
    assert_eq!(found["video_codec"], json!("h264"));
    assert_eq!(found["audio_codec"], json!("aac"));
    assert!(
        (loudest - 0.0625).abs() < 0.012,
        "-6 dB of 1/8, the muted 880 Hz left out: {loudest}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
