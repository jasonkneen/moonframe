use {
    super::*,
    crate::model::{Track, TrackKind},
};

/// Words said one after another, `gap` apart, each lasting `length`.
fn said(texts: &str, from: f64, length: f64, gap: f64) -> Vec<Word> {
    texts
        .split(' ')
        .enumerate()
        .map(|(index, text)| {
            let start = from + index as f64 * (length + gap);
            Word::new(text, start, start + length)
        })
        .collect()
}

fn texts(captions: &[Clip]) -> Vec<&str> {
    captions
        .iter()
        .map(|clip| clip.text.as_deref().unwrap_or_default())
        .collect()
}

/// A whole clip of `m1` from its start, at the start of the sequence.
fn whole(duration: f64) -> Clip {
    Clip::media("v1", "m1", 0.0, 0.0, duration)
}

fn on_frames(document: &Document, captions: &[Clip]) {
    for clip in captions {
        for t in [clip.start, clip.end()] {
            let frames = t * document.fps;
            assert!(
                (frames - frames.round()).abs() < 1e-6,
                "{} is off a frame at {t}",
                clip.id
            );
        }
        assert!(
            clip.duration >= document.frame() - 1e-9,
            "{} is shorter than a frame",
            clip.id
        );
    }
    for pair in captions.windows(2) {
        assert!(
            pair[0].end() <= pair[1].start + 1e-9,
            "{} overlaps {}",
            pair[0].id,
            pair[1].id
        );
    }
}

#[test]
fn a_caption_ends_at_a_full_stop_and_at_a_pause() {
    let document = Document::default();
    let mut words = said("So this is it. Then we wait", 0.0, 0.2, 0.05);
    // A long pause before "wait".
    let last = words.len() - 1;
    words[last].start += 2.0;
    words[last].end += 2.0;
    let captions = captions(&document, &whole(10.0), &words, &Layout::default());
    assert_eq!(texts(&captions), ["So this is it.", "Then we", "wait"]);
    on_frames(&document, &captions);
    // Within speech one caption stays up until the next…
    assert_eq!(captions[0].end(), captions[1].start);
    // …and across a pause it goes when its last word ends.
    assert!((captions[1].end() - words[last - 1].end).abs() <= document.frame() / 2.0);
    assert!(captions[2].start > captions[1].end() + 1.5);
}

#[test]
fn a_long_sentence_fills_two_balanced_lines_then_goes_on() {
    let document = Document::default();
    let sentence = "the quick brown fox jumps over the lazy dog and then it runs all the way \
                    back home to sleep in the warm sun";
    let words = said(sentence, 0.0, 0.2, 0.05);
    let layout = Layout::default();
    let captions = captions(&document, &whole(30.0), &words, &layout);
    assert!(captions.len() >= 2);
    for text in texts(&captions) {
        let lines: Vec<&str> = text.split('\n').collect();
        assert!(lines.len() <= layout.lines, "{text:?}");
        assert!(
            lines.iter().all(|line| line.chars().count() <= layout.line),
            "{text:?}"
        );
    }
    let first: Vec<&str> = texts(&captions)[0].split('\n').collect();
    assert_eq!(first.len(), 2);
    let (top, bottom) = (first[0].len(), first[1].len());
    assert!(top.abs_diff(bottom) <= 8, "uneven lines: {first:?}");
    // Every word is in a caption, once, in order.
    let all = texts(&captions).join(" ").replace('\n', " ");
    assert_eq!(all, sentence);
    on_frames(&document, &captions);
}

#[test]
fn a_short_caption_is_one_line_and_a_huge_word_stands_alone() {
    let document = Document::default();
    let layout = Layout {
        line: 10,
        lines: 1,
        pause: 0.6,
    };
    let words = vec![
        Word::new("Hi", 0.0, 0.2),
        Word::new("there", 0.25, 0.5),
        Word::new("supercalifragilistic", 0.55, 1.5),
        Word::new("ok", 1.55, 1.8),
    ];
    let captions = captions(&document, &whole(5.0), &words, &layout);
    assert_eq!(texts(&captions), ["Hi there", "supercalifragilistic", "ok"]);
}

#[test]
fn file_times_become_sequence_times_through_the_clip() {
    let document = Document::default();
    // The clip shows the file from 10 s to 14 s, at 100 s in the sequence.
    let clip = Clip::media("v1", "m1", 100.0, 10.0, 4.0);
    let words = vec![
        Word::new("before.", 8.0, 9.5),
        // Half in: its middle is shown, so it is kept, cut at the clip.
        Word::new("Mostly", 9.8, 10.4),
        Word::new("in", 10.5, 10.7),
        Word::new("here.", 10.8, 11.2),
        Word::new("Last", 13.5, 13.9),
        Word::new("gone", 13.9, 14.6),
        Word::new("after.", 15.0, 15.5),
    ];
    let captions = captions(&document, &clip, &words, &Layout::default());
    assert_eq!(texts(&captions), ["Mostly in here.", "Last"]);
    assert_eq!(captions[0].start, 100.0);
    assert!(
        (captions[1].start - 103.52).abs() < 1e-9,
        "{}",
        captions[1].start
    );
    assert!(captions[1].end() <= clip.end() + 1e-9);
    on_frames(&document, &captions);
}

#[test]
fn words_closer_than_a_frame_still_get_a_frame_each() {
    let document = Document {
        fps: 25.0,
        ..Document::default()
    };
    let words = vec![
        Word::new("A.", 1.0, 1.001),
        Word::new("B.", 1.002, 1.003),
        Word::new("C.", 1.004, 1.005),
    ];
    let captions = captions(&document, &whole(2.0), &words, &Layout::default());
    assert_eq!(texts(&captions), ["A.", "B.", "C."]);
    on_frames(&document, &captions);
    // Past the clip's end there is no room: nothing is made there.
    let late = vec![Word::new("Late.", 1.99, 2.0)];
    assert!(super::captions(&document, &whole(2.0), &late, &Layout::default()).is_empty());
}

#[test]
fn a_new_speaker_starts_a_new_caption() {
    let document = Document::default();
    let mut words = said("are you ready yes I am", 0.0, 0.2, 0.05);
    words[2].turn = true;
    for word in &mut words[3..] {
        word.speaker = Some("B".into());
    }
    words[5].speaker = Some("C".into());
    let captions = captions(&document, &whole(5.0), &words, &Layout::default());
    assert_eq!(texts(&captions), ["are you ready", "yes I", "am"]);
}

#[test]
fn captions_get_fresh_ids_and_make_a_valid_track() {
    let mut document = Document::default();
    let mut track = Track::new("CC", TrackKind::Caption, "Captions");
    track.clips.push(Clip::text("c1", "kept", 20.0, 1.0));
    document.tracks.push(track);
    let words = said("One. Two. Three.", 0.0, 0.3, 0.1);
    let made = captions(&document, &whole(10.0), &words, &Layout::default());
    let ids: Vec<&str> = made.iter().map(|clip| clip.id.as_str()).collect();
    assert_eq!(ids, ["c2", "c3", "c4"]);
    document.tracks[0].clips.extend(made);
    assert!(document.problems().is_empty(), "{:?}", document.problems());
    // Words straight from the `words` provider's JSON, extra fields and all.
    let read: Vec<Word> =
        serde_json::from_str(r#"[{ "text": "Hi.", "start": 0.1, "end": 0.4, "confidence": 0.9 }]"#)
            .unwrap();
    assert_eq!(read, [Word::new("Hi.", 0.1, 0.4)]);
}
