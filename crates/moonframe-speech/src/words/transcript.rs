//! A media file's words with their times, as engines give them, and the
//! sentences they make.
//!
//! A program's output is read as either
//! - whisper.cpp's full JSON (`-ojf`): segments of tokens with offsets in
//!   milliseconds, a word being the tokens from one that starts with a
//!   space to the next; with tinydiarize (`-tdrz`) a segment says when
//!   another speaker follows (`speaker_turn_next`); or
//! - words with times in seconds: `{ "words": [...] }`, or
//!   `{ "segments": [{ "words": [...], "speaker"? }] }` as WhisperX and
//!   faster-whisper write, each word `{ "text" | "word", "start", "end",
//!   "confidence" | "probability" | "score"?, "speaker"? }`.

use {
    serde::{Deserialize, Serialize},
    serde_json::Value,
};

/// A silence this long ends a sentence that has no full stop.
const SENTENCE_PAUSE: f64 = 1.5;

/// A word and when it is said, in seconds of the media file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Word {
    /// With the punctuation that follows it (`"morning,"`).
    pub text: String,
    pub start: f64,
    pub end: f64,
    /// How sure the engine is, from 0 to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f32>,
    /// Who says it, when the engine tells speakers apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    /// Another speaker talks after this word (whisper.cpp's tinydiarize,
    /// which knows turns but not who).
    #[serde(default, skip_serializing_if = "is_false")]
    pub turn: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Words that end at a full stop, a long pause or another speaker.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sentence {
    pub text: String,
    pub start: f64,
    pub end: f64,
    /// Its first and last words, counted from 1 as Luau does.
    pub first: usize,
    pub last: usize,
    /// Counts up from 1 at each change of speaker.
    pub turn: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
}

/// What the `words` provider keeps of a media file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    /// The engine that heard it.
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// How long its audio is, in seconds.
    pub duration: f64,
    pub words: Vec<Word>,
    pub sentences: Vec<Sentence>,
}

impl Transcript {
    /// `words` cleaned up (in time order, none empty, none ending before it
    /// starts) and their sentences.
    pub fn new(engine: &str, language: Option<&str>, duration: f64, words: Vec<Word>) -> Self {
        let words = tidy(words);
        let sentences = sentences(&words);
        Self {
            engine: engine.to_owned(),
            language: language.map(str::to_owned),
            duration,
            words,
            sentences,
        }
    }

    /// The words joined.
    pub fn text(&self) -> String {
        join(&self.words)
    }
}

fn join(words: &[Word]) -> String {
    words
        .iter()
        .map(|word| word.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn tidy(mut words: Vec<Word>) -> Vec<Word> {
    words.retain(|word| {
        !word.text.trim().is_empty() && word.start.is_finite() && word.end.is_finite()
    });
    for word in &mut words {
        word.text = word.text.trim().to_owned();
        word.start = word.start.max(0.0);
        word.end = word.end.max(word.start);
    }
    words.sort_by(|a, b| a.start.total_cmp(&b.start));
    words
}

/// Whether `text` ends a sentence: `.`, `?`, `!` or `…`, before any
/// closing quote or bracket.
pub fn ends_sentence(text: &str) -> bool {
    text.trim_end_matches(['"', '\'', '”', '’', ')', ']', '»'])
        .ends_with(['.', '?', '!', '…', '。', '？', '！'])
}

fn sentences(words: &[Word]) -> Vec<Sentence> {
    let mut sentences = Vec::new();
    let mut first = 0;
    let mut turn = 1;
    for (index, word) in words.iter().enumerate() {
        let next = words.get(index + 1);
        let speaker_changes =
            next.is_some_and(|next| next.speaker.is_some() && next.speaker != word.speaker);
        let ends = next.is_none()
            || ends_sentence(&word.text)
            || word.turn
            || speaker_changes
            || next.is_some_and(|next| next.start - word.end >= SENTENCE_PAUSE);
        if ends {
            let span = &words[first..=index];
            sentences.push(Sentence {
                text: join(span),
                start: span[0].start,
                end: word.end,
                first: first + 1,
                last: index + 1,
                turn,
                speaker: span[0].speaker.clone(),
            });
            first = index + 1;
            if word.turn || speaker_changes {
                turn += 1;
            }
        }
    }
    sentences
}

/// The words in a program's output.
pub fn parse(text: &str) -> Result<Vec<Word>, String> {
    let value: Value = serde_json::from_str(text.trim())
        .map_err(|error| format!("its output isn't JSON ({error})"))?;
    if let Some(segments) = value.get("transcription").and_then(Value::as_array) {
        return Ok(whisper(segments));
    }
    if let Some(words) = value.get("words").and_then(Value::as_array) {
        return Ok(words.iter().filter_map(|word| plain(word, None)).collect());
    }
    if let Some(segments) = value.get("segments").and_then(Value::as_array) {
        return Ok(segments
            .iter()
            .flat_map(|segment| {
                let speaker = segment.get("speaker").and_then(Value::as_str);
                segment
                    .get("words")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(move |word| plain(word, speaker))
            })
            .collect());
    }
    Err("it has neither `transcription`, `words` nor `segments`".into())
}

fn number(value: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_f64))
}

fn plain(word: &Value, speaker: Option<&str>) -> Option<Word> {
    let text = ["text", "word"]
        .iter()
        .find_map(|key| word.get(*key).and_then(Value::as_str))?;
    Some(Word {
        text: text.to_owned(),
        start: number(word, &["start"])?,
        end: number(word, &["end"])?,
        confidence: number(word, &["confidence", "probability", "score"]).map(|p| p as f32),
        speaker: word
            .get("speaker")
            .and_then(Value::as_str)
            .or(speaker)
            .map(str::to_owned),
        turn: false,
    })
}

/// whisper.cpp's `-ojf` segments as words.
fn whisper(segments: &[Value]) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    for segment in segments {
        let speaker = segment
            .get("speaker")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let tokens = segment.get("tokens").and_then(Value::as_array);
        // A segment starts a word even if its first token has no space.
        let mut open = false;
        for token in tokens.into_iter().flatten() {
            let Some(text) = token.get("text").and_then(Value::as_str) else {
                continue;
            };
            // Special tokens: `[_BEG_]`, `[_TT_150]`, `[_SOT_]`…
            if text.starts_with("[_") || text.is_empty() {
                continue;
            }
            let offsets = token.get("offsets");
            let from = offsets.and_then(|o| number(o, &["from"])).unwrap_or(0.0) / 1000.0;
            let to = offsets.and_then(|o| number(o, &["to"])).unwrap_or(0.0) / 1000.0;
            let p = number(token, &["p"]).map(|p| p as f32);
            let starts = text.starts_with(' ') && text.trim().chars().any(char::is_alphanumeric);
            match words.last_mut() {
                Some(word) if open && !starts => {
                    word.text.push_str(text.trim_end());
                    word.end = word.end.max(to);
                    word.confidence = match (word.confidence, p) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    };
                },
                _ => {
                    words.push(Word {
                        text: text.trim().to_owned(),
                        start: from,
                        end: to,
                        confidence: p,
                        speaker: speaker.clone(),
                        turn: false,
                    });
                    open = true;
                },
            }
        }
        if segment
            .get("speaker_turn_next")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            && let Some(last) = words.last_mut()
        {
            last.turn = true;
        }
    }
    words
}
