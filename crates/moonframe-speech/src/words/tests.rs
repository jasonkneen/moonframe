// The stub engine needs a Unix shell.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use {
    super::{audio::cuts, *},
    moonframe_providers::Event,
    std::{
        path::Path,
        time::{Duration, Instant},
    },
};

/// whisper.cpp's `-ojf`, cut down: specials, a word in two tokens,
/// punctuation, and a tinydiarize turn.
const WHISPER: &str = r#"{
  "result": { "language": "en" },
  "transcription": [
    { "offsets": { "from": 0, "to": 2000 }, "text": " So the sourdough, um.",
      "speaker_turn_next": true,
      "tokens": [
        { "text": "[_BEG_]", "offsets": { "from": 0, "to": 0 }, "p": 0.99 },
        { "text": " So", "offsets": { "from": 110, "to": 300 }, "p": 0.9 },
        { "text": " the", "offsets": { "from": 300, "to": 500 }, "p": 0.95 },
        { "text": " sour", "offsets": { "from": 520, "to": 800 }, "p": 0.8 },
        { "text": "dough", "offsets": { "from": 800, "to": 1100 }, "p": 0.6 },
        { "text": ",", "offsets": { "from": 1100, "to": 1120 }, "p": 0.99 },
        { "text": " um", "offsets": { "from": 1400, "to": 1600 }, "p": 0.5 },
        { "text": ".", "offsets": { "from": 1600, "to": 1610 }, "p": 0.99 },
        { "text": "[_TT_100]", "offsets": { "from": 2000, "to": 2000 }, "p": 0.99 }
      ] },
    { "offsets": { "from": 2000, "to": 3000 }, "text": "Yes",
      "tokens": [ { "text": "Yes", "offsets": { "from": 2100, "to": 2400 }, "p": 0.9 } ] }
  ]
}"#;

#[test]
fn whisper_tokens_make_words_with_their_punctuation() {
    let words = parse(WHISPER).unwrap();
    let texts: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
    assert_eq!(texts, ["So", "the", "sourdough,", "um.", "Yes"]);
    let dough = &words[2];
    assert_eq!((dough.start, dough.end), (0.52, 1.12));
    // The least sure of its pieces.
    assert_eq!(dough.confidence, Some(0.6));
    assert!(
        words[3].turn,
        "tinydiarize's turn lands on the segment's last word"
    );
    assert!(!words[4].turn);
}

#[test]
fn plain_words_and_segments_are_read_with_their_speakers() {
    let words =
        parse(r#"{ "words": [ { "word": "Hi", "start": 0.1, "end": 0.4, "score": 0.7 } ] }"#)
            .unwrap();
    assert_eq!(words[0].text, "Hi");
    assert_eq!(words[0].confidence, Some(0.7));
    let words = parse(
        r#"{ "segments": [
            { "speaker": "SPEAKER_00", "words": [ { "text": "Hello.", "start": 0, "end": 0.5 } ] },
            { "speaker": "SPEAKER_01", "words": [
                { "text": "Hi", "start": 0.7, "end": 0.9 },
                { "text": "there", "start": 0.9, "end": 1.2, "speaker": "SPEAKER_02" },
                { "text": "no times" } ] } ] }"#,
    )
    .unwrap();
    let speakers: Vec<_> = words.iter().map(|word| word.speaker.as_deref()).collect();
    assert_eq!(speakers, [
        Some("SPEAKER_00"),
        Some("SPEAKER_01"),
        Some("SPEAKER_02")
    ]);
    assert!(parse("{}").is_err());
    assert!(parse("words").is_err());
}

fn word(text: &str, start: f64, end: f64) -> Word {
    Word {
        text: text.to_owned(),
        start,
        end,
        ..Word::default()
    }
}

#[test]
fn sentences_end_at_full_stops_long_pauses_and_turns() {
    let mut words = vec![
        word("So", 0.0, 0.2),
        word("this", 0.2, 0.4),
        word("is", 0.4, 0.5),
        word("it.", 0.5, 0.8),
        word("Then", 1.0, 1.2),
        word("nothing", 1.2, 1.5),
        word("for", 4.0, 4.2),
        word("ages", 4.2, 4.6),
        word("Yes?\"", 5.0, 5.3),
        word(" ", 5.3, 5.4),
    ];
    words[7].turn = true;
    let transcript = Transcript::new("test", Some("en"), 6.0, words);
    assert_eq!(transcript.words.len(), 9, "an empty word is dropped");
    let sentences: Vec<(&str, usize, usize, usize)> = transcript
        .sentences
        .iter()
        .map(|s| (s.text.as_str(), s.first, s.last, s.turn))
        .collect();
    assert_eq!(sentences, [
        ("So this is it.", 1, 4, 1),
        ("Then nothing", 5, 6, 1),
        ("for ages", 7, 8, 1),
        ("Yes?\"", 9, 9, 2),
    ]);
    assert_eq!(transcript.sentences[1].end, 1.5);
}

#[test]
fn words_come_out_in_time_order_and_never_end_before_they_start() {
    let transcript = Transcript::new("test", None, 2.0, vec![
        word("b", 1.0, 0.5),
        word("a", -0.2, 0.3),
    ]);
    let times: Vec<(f64, f64)> = transcript.words.iter().map(|w| (w.start, w.end)).collect();
    assert_eq!(times, [(0.0, 0.3), (1.0, 1.0)]);
    assert_eq!(transcript.text(), "a b");
}

#[test]
fn pieces_end_at_the_quietest_moment_near_their_longest() {
    let mut levels = vec![1.0; 250];
    levels[90] = 0.0;
    levels[180] = 0.0;
    // No piece longer than 100; each cut follows a quiet level.
    assert_eq!(cuts(&levels, 100), [0, 91, 181, 250]);
    assert_eq!(cuts(&levels[..50], 100), [0, 50]);
    // Loud throughout: cut at the longest.
    let cut = cuts(&[1.0; 30], 10);
    assert!(
        cut.windows(2).all(|pair| pair[1] - pair[0] <= 10),
        "{cut:?}"
    );
}

/// A WAV of `seconds` of tone at 16 kHz, with a silent stretch from
/// `quiet` for half a second.
fn tone(seconds: f64, quiet: f64) -> Vec<u8> {
    let rate = f64::from(crate::audio::RATE);
    let samples: Vec<f32> = (0..(seconds * rate) as usize)
        .map(|i| {
            let t = i as f64 / rate;
            if (quiet..quiet + 0.5).contains(&t) {
                0.0
            } else {
                ((t * 440.0 * std::f64::consts::TAU).sin() * 0.3) as f32
            }
        })
        .collect();
    crate::audio::wav(&samples, crate::audio::RATE)
}

#[test]
fn a_wav_is_read_past_other_chunks_and_cut_into_pieces() {
    let dir = tempfile::tempdir().unwrap();
    let mut bytes = tone(3.0, 1.6);
    // afconvert puts a `FLLR` chunk before the data.
    let filler = [b"FLLR".as_slice(), &4u32.to_le_bytes(), &[0; 4]].concat();
    bytes.splice(36..36, filler);
    let path = dir.path().join("a.wav");
    std::fs::write(&path, &bytes).unwrap();
    let wav = Wav::open(&path).unwrap();
    assert!((wav.seconds() - 3.0).abs() < 1e-9);
    let pieces = wav.pieces(2.0).unwrap();
    assert_eq!(pieces.len(), 2);
    let cut = wav.seconds_at(pieces[0].end);
    assert!(
        (1.6..2.0).contains(&cut),
        "cut in the quiet stretch, at {cut}"
    );
    let out = dir.path().join("piece.wav");
    wav.write_piece(&pieces[1], &out).unwrap();
    let piece = Wav::open(&out).unwrap();
    assert!((piece.seconds() - (3.0 - cut)).abs() < 1e-9);
    assert!(Wav::open(dir.path()).is_err());
}

struct Rig {
    words: Words,
    host: Handle,
    sent: Shared<Vec<(String, Value)>>,
    published: Shared<Vec<Value>>,
    _cache: tempfile::TempDir,
}

impl Rig {
    fn new(settings: Value) -> Self {
        let sent: Shared<Vec<(String, Value)>> = Arc::default();
        let published: Shared<Vec<Value>> = Arc::default();
        let (to_sent, to_published) = (Arc::clone(&sent), Arc::clone(&published));
        let host = Handle::new(
            "words",
            Path::new("."),
            from_json(&settings).unwrap(),
            Arc::new(move |event| match event {
                Event::Sent { to, msg, .. } => lock(&to_sent).push((to, to_json(&msg))),
                Event::Published { data, .. } => lock(&to_published).push(to_json(&data)),
                _ => {},
            }),
        );
        let cache = tempfile::tempdir().unwrap();
        let mut words = Words::new(Some(cache.path().to_owned()));
        words.start(&host).unwrap();
        Self {
            words,
            host,
            sent,
            published,
            _cache: cache,
        }
    }

    fn tell(&mut self, from: &str, message: Value) {
        self.words
            .receive(&self.host, from, from_json(&message).unwrap());
    }

    fn state(&self) -> Value {
        lock(&self.published).last().cloned().unwrap_or_default()
    }

    fn until(&mut self, done: impl Fn(&Self) -> bool) {
        let started = Instant::now();
        while !done(self) {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "timed out: {:?}",
                lock(&self.sent)
            );
            self.words.tick(&self.host);
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// The answers sent to `to` for `id`, once there are `count`.
    fn answers(&mut self, to: &str, id: &str, count: usize) -> Vec<Value> {
        let found = |rig: &Self| -> Vec<Value> {
            lock(&rig.sent)
                .iter()
                .filter(|(who, value)| who == to && value["reply"] == id)
                .map(|(_, value)| value.clone())
                .collect()
        };
        self.until(|rig| found(rig).len() >= count);
        found(self)
    }
}

/// An engine that writes `{out}.json`, counting its runs in `runs`, after
/// `wait` seconds.
#[cfg(unix)]
fn engine(wait: &str) -> (tempfile::TempDir, Value) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hear");
    let words = r#"{"words":[{"text":"Hello","start":0.1,"end":0.4},{"text":"there.","start":0.5,"end":0.9}]}"#;
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\necho run >> \"$(dirname \"$0\")/runs\"\n\
             echo \"language $3\" >&2\necho 'progress = 50%' >&2\nsleep {wait}\n\
             test -f \"$1\" || exit 9\necho '{words}' > \"$2.json\"\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let program = path.to_string_lossy().into_owned();
    let settings = json!({
        "askers": ["editor"],
        "cache": "",
        "prefer": ["local"],
        "engines": {
            "local": { "kind": "command", "command": [program, "{file}"],
                       "words": [program, "{file}", "{out}", "{language}"] },
            "talk": { "kind": "command", "command": [program, "{file}"] },
            "cloud": { "kind": "remote", "url": "https://example.com/v1", "model": "m" },
        },
    });
    (dir, settings)
}

fn runs(dir: &tempfile::TempDir) -> usize {
    std::fs::read_to_string(dir.path().join("runs"))
        .unwrap_or_default()
        .lines()
        .count()
}

#[cfg(unix)]
#[test]
fn a_file_is_heard_published_and_kept_for_next_time() {
    let (dir, settings) = engine("0");
    let media = dir.path().join("take.wav");
    std::fs::write(&media, tone(1.0, 0.5)).unwrap();
    let path = media.to_string_lossy().into_owned();
    let mut rig = Rig::new(settings);
    let state = rig.state();
    assert_eq!(state["engine"], "local");
    let ready: Vec<(&str, bool)> = state["engines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["name"].as_str().unwrap(), e["ready"].as_bool().unwrap()))
        .collect();
    assert!(ready.contains(&("local", true)));
    assert!(ready.contains(&("talk", false)), "no `words`: text only");
    assert!(
        ready.contains(&("cloud", false)),
        "a file never leaves the machine"
    );

    rig.tell(
        "editor",
        json!({ "transcribe": { "id": "a", "path": path } }),
    );
    let answer = rig.answers("editor", "a", 1).remove(0);
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["count"], 2);
    assert_eq!(answer["path"], path.as_str());
    assert_eq!(answer["text"], "Hello there.");
    assert_eq!(answer["words"][1]["start"], 0.5);
    assert_eq!(answer["sentences"][0]["last"], 2);
    assert!(Path::new(answer["file"].as_str().unwrap()).is_file());
    // Every mod sees how the file stands, never what it says.
    rig.words.tick(&rig.host);
    let media_state = rig.state()["media"][&path].clone();
    assert_eq!(media_state["state"], "done");
    assert_eq!(media_state["count"], 2);
    for private in ["text", "words", "sentences", "file"] {
        assert_eq!(media_state.get(private), None, "{private} is published");
    }
    assert_eq!(runs(&dir), 1);

    // Again, from scratch: the cache answers.
    let mut again = Rig::new(engine("0").1);
    again.words.cache = rig.words.cache.clone();
    again.tell("editor", json!({ "transcribe": path }));
    let answer = again.answers("editor", &path, 1).remove(0);
    assert_eq!(answer["cached"], true);
    assert_eq!(answer["words"][0]["text"], "Hello");
    assert_eq!(again.state()["media"][&path]["state"], "done");
    assert_eq!(runs(&dir), 1);

    // `fresh`, or a changed file, is heard again.
    rig.tell(
        "editor",
        json!({ "transcribe": { "id": "b", "path": path, "fresh": true } }),
    );
    assert_eq!(rig.answers("editor", "b", 1)[0]["ok"], true);
    assert_eq!(runs(&dir), 2);
    std::fs::write(&media, tone(1.5, 0.5)).unwrap();
    rig.tell(
        "editor",
        json!({ "transcribe": { "id": "c", "path": path } }),
    );
    let answer = rig.answers("editor", "c", 1).remove(0);
    assert_eq!(answer.get("cached"), None);
    assert_eq!(runs(&dir), 3);
    rig.words.tick(&rig.host);
    assert_eq!(rig.state()["media"][&path]["duration"], 1.5);

    rig.tell("editor", json!({ "forget": path }));
    assert_eq!(rig.state()["media"].get(&path), None);
}

#[cfg(unix)]
#[test]
fn files_wait_their_turn_and_a_cancel_stops_one() {
    let (dir, settings) = engine("5");
    let (one, two) = (dir.path().join("one.wav"), dir.path().join("two.wav"));
    std::fs::write(&one, tone(1.0, 0.5)).unwrap();
    std::fs::write(&two, tone(1.0, 0.5)).unwrap();
    let (one, two) = (one.to_string_lossy(), two.to_string_lossy());
    let mut rig = Rig::new(settings);
    rig.tell("editor", json!({ "transcribe": { "id": 1, "path": one } }));
    rig.tell("editor", json!({ "transcribe": { "id": 2, "path": two } }));
    rig.until(|rig| rig.state()["media"][&*one]["state"] == "transcribing");
    rig.until(|rig| rig.state()["media"][&*one]["progress"] == 0.5);
    assert_eq!(rig.state()["media"][&*two]["state"], "queued");

    // Another mod's cancel of the same id is not this one's, and a mod
    // not among `askers` may not ask at all.
    rig.tell("other", json!({ "cancel": 1 }));
    rig.tell("other", json!({ "transcribe": { "id": "x", "path": two } }));
    let refused = rig.answers("other", "x", 1).remove(0);
    assert!(
        refused["error"].as_str().unwrap().contains("askers"),
        "{refused}"
    );
    assert_eq!(rig.state()["media"][&*one]["state"], "transcribing");
    let started = Instant::now();
    rig.tell("editor", json!({ "cancel": 1 }));
    let cancelled = lock(&rig.sent)
        .iter()
        .find(|(_, value)| value["reply"] == 1)
        .map(|(_, value)| value.clone())
        .unwrap();
    assert_eq!(cancelled["cancelled"], true);
    assert_eq!(rig.state()["media"].get(&*one), None);
    // The next file starts at once.
    rig.until(|rig| rig.state()["media"][&*two]["state"] == "transcribing");
    rig.tell("editor", json!({ "cancel": two }));
    rig.until(|rig| rig.state()["media"].as_object().unwrap().is_empty());
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "the engine was stopped"
    );
}

#[cfg(unix)]
#[test]
fn what_cannot_be_heard_is_answered_with_why() {
    let (dir, settings) = engine("0");
    let mut rig = Rig::new(settings);
    rig.tell(
        "editor",
        json!({ "transcribe": { "id": "rel", "path": "take.mov" } }),
    );
    assert!(
        rig.answers("editor", "rel", 1)[0]["error"]
            .as_str()
            .unwrap()
            .contains("full `path`")
    );
    let missing = dir.path().join("missing.mov");
    rig.tell(
        "editor",
        json!({ "transcribe": { "id": "gone", "path": missing } }),
    );
    assert_eq!(rig.answers("editor", "gone", 1)[0]["ok"], false);
    let media = dir.path().join("take.wav");
    std::fs::write(&media, tone(1.0, 0.5)).unwrap();
    rig.tell(
        "editor",
        json!({ "transcribe": { "id": "far", "path": media, "engine": "cloud" } }),
    );
    let answer = rig.answers("editor", "far", 1).remove(0);
    assert!(
        answer["error"].as_str().unwrap().contains("word"),
        "{answer}"
    );
    // Not a sound file at all.
    let text = dir.path().join("notes.txt");
    std::fs::write(&text, "hello").unwrap();
    rig.tell(
        "editor",
        json!({ "transcribe": { "id": "txt", "path": text } }),
    );
    let answer = rig.answers("editor", "txt", 1).remove(0);
    assert_eq!(answer["ok"], false);
    rig.words.tick(&rig.host);
    assert_eq!(
        rig.state()["media"][&*text.to_string_lossy()]["state"],
        "failed"
    );
}

#[cfg(unix)]
#[test]
fn an_empty_cache_setting_keeps_the_default_folder() {
    let (_dir, settings) = engine("0");
    assert_eq!(settings["cache"], "");
    let host = Handle::new(
        "words",
        Path::new("."),
        from_json(&settings).unwrap(),
        Arc::new(|_| {}),
    );
    let mut words = Words::new(None);
    words.start(&host).unwrap();
    assert_eq!(
        words.cache.file("/a.mov").parent(),
        Some(Cache::default_dir().as_path())
    );
}

#[cfg(unix)]
#[test]
fn a_file_being_heard_otherwise_is_not_shared_and_the_queue_is_bounded() {
    let (dir, settings) = engine("5");
    let files: Vec<String> = (0..=MAX_WAITING + 1)
        .map(|index| {
            let path = dir.path().join(format!("{index}.wav"));
            std::fs::write(&path, tone(1.0, 0.5)).unwrap();
            path.to_string_lossy().into_owned()
        })
        .collect();
    let mut rig = Rig::new(settings);
    rig.tell(
        "editor",
        json!({ "transcribe": { "id": "first", "path": files[0] } }),
    );
    // The same file in another language waits for nothing it didn't ask.
    rig.tell(
        "editor",
        json!({ "transcribe": { "id": "fr", "path": files[0], "language": "fr" } }),
    );
    let answer = rig.answers("editor", "fr", 1).remove(0);
    assert!(
        answer["error"].as_str().unwrap().contains("already"),
        "{answer}"
    );
    // As it was asked, it waits with the first.
    rig.tell(
        "editor",
        json!({ "transcribe": { "id": "same", "path": files[0] } }),
    );
    for (index, path) in files.iter().enumerate().skip(1) {
        rig.tell(
            "editor",
            json!({ "transcribe": { "id": index, "path": path } }),
        );
    }
    assert_eq!(rig.words.queue.len(), MAX_WAITING);
    let last = files.len() - 1;
    let refused = lock(&rig.sent)
        .iter()
        .find(|(_, value)| value["reply"] == last)
        .map(|(_, value)| value.clone())
        .expect("refused at once");
    assert!(
        refused["error"].as_str().unwrap().contains("waiting"),
        "{refused}"
    );
    for index in 1..last {
        rig.tell("editor", json!({ "cancel": index }));
    }
    rig.tell("editor", json!({ "cancel": "first" }));
    assert!(rig.words.running.is_some(), "`same` still waits for it");
    rig.tell("editor", json!({ "cancel": "same" }));
    assert!(rig.words.running.is_none() && rig.words.queue.is_empty());
}

#[test]
fn only_the_last_files_done_are_listed() {
    let mut words = Words::new(Some(std::env::temp_dir()));
    for index in 0..MAX_KEPT + 5 {
        let entry = Entry::Failed {
            engine: "e".into(),
            error: "no".into(),
        };
        words.keep(format!("/{index}.mov"), entry);
    }
    assert_eq!(words.media.len(), MAX_KEPT);
    assert!(!words.media.contains_key("/0.mov"));
    assert!(words.media.contains_key(&format!("/{}.mov", MAX_KEPT + 4)));
}

#[cfg(unix)]
#[test]
fn a_file_past_max_hours_is_refused() {
    let (dir, mut settings) = engine("0");
    settings["max_hours"] = json!(0.0001);
    let media = dir.path().join("long.wav");
    std::fs::write(&media, tone(1.0, 0.5)).unwrap();
    let mut rig = Rig::new(settings);
    rig.tell(
        "editor",
        json!({ "transcribe": { "id": "long", "path": media } }),
    );
    let answer = rig.answers("editor", "long", 1).remove(0);
    assert!(
        answer["error"].as_str().unwrap().contains("max_hours"),
        "{answer}"
    );
    assert_eq!(runs(&dir), 0);
}
