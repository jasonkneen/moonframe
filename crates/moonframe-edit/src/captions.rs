//! Captions from a transcript: the words a media clip shows, as text clips
//! for a caption track.
//!
//! Words come in their media file's seconds (as the `words` provider and
//! whisper give them) and are placed through the clip: the clip shows its
//! media from `in` for `duration`, at `start` on its track, so a word said
//! at `t` in the file is at `start + (t - in)` in the sequence. Only words
//! the clip shows are kept.
//!
//! A caption ends at the end of a sentence, before a pause longer than
//! [`Layout::pause`], at a change of speaker, or where one more word would
//! not fit in [`Layout::lines`] lines of [`Layout::line`] characters. Its
//! lines are balanced and joined with `\n`. Within speech a caption stays up
//! until the next one; across a pause it goes. Every time is on a whole
//! frame of the document, no caption is shorter than a frame, and none
//! overlaps the next.

use {
    crate::model::{Clip, Document},
    serde::{Deserialize, Serialize},
};

/// A word and when it is said, in seconds of its media file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Word {
    /// With the punctuation that follows it.
    pub text: String,
    pub start: f64,
    pub end: f64,
    /// Who says it, when known: a new speaker starts a new caption.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    /// Another speaker talks after this word.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub turn: bool,
}

impl Word {
    pub fn new(text: impl Into<String>, start: f64, end: f64) -> Self {
        Self {
            text: text.into(),
            start,
            end,
            ..Self::default()
        }
    }
}

/// How captions are cut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// The most characters a line holds.
    pub line: usize,
    /// The most lines a caption holds.
    pub lines: usize,
    /// A silence longer than this, in seconds, ends a caption, which then
    /// leaves the screen until the next word.
    pub pause: f64,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            line: 42,
            lines: 2,
            pause: 0.6,
        }
    }
}

/// Captions for the words `clip` shows of its media, with ids `document`
/// does not use yet (`c1`, `c2`…), ready to put on a caption track. Words
/// may come in any order.
pub fn captions(document: &Document, clip: &Clip, words: &[Word], layout: &Layout) -> Vec<Clip> {
    let shown = shown(clip, words);
    let groups = group(&shown, layout);
    let fps = if document.fps > 0.0 {
        document.fps
    } else {
        1000.0
    };
    let frame = |seconds: f64| (seconds * fps).round() as i64;
    let last = frame(clip.end());
    let mut spans: Vec<(i64, i64, String)> = Vec::new();
    for (index, words) in groups.iter().enumerate() {
        let (Some(first), Some(end)) = (words.first(), words.last()) else {
            continue;
        };
        let mut to = end.end;
        // Within speech, up until the next caption.
        if let Some(next) = groups.get(index + 1).and_then(|next| next.first())
            && next.start - to <= layout.pause
        {
            to = next.start;
        }
        let mut from = frame(first.start);
        if let Some((_, before, _)) = spans.last() {
            from = from.max(*before);
        }
        let to = frame(to).max(from + 1).min(last);
        if to > from {
            spans.push((from, to, lines(words, layout).join("\n")));
        }
    }
    let mut ids = Ids::new(document);
    spans
        .into_iter()
        .map(|(from, to, text)| {
            let start = from as f64 / fps;
            Clip::text(ids.next(), text, start, to as f64 / fps - start)
        })
        .collect()
}

/// The words the clip shows, in sequence time and order, clamped to it.
fn shown(clip: &Clip, words: &[Word]) -> Vec<Word> {
    let from = clip.source_in();
    let to = from + clip.duration;
    let place = |t: f64| (clip.start + (t - from)).clamp(clip.start, clip.end());
    let mut shown: Vec<Word> = words
        .iter()
        .filter(|word| {
            let middle = (word.start + word.end.max(word.start)) / 2.0;
            !word.text.trim().is_empty() && (from..to).contains(&middle)
        })
        .map(|word| Word {
            text: word.text.trim().to_owned(),
            start: place(word.start),
            end: place(word.end.max(word.start)),
            ..word.clone()
        })
        .collect();
    shown.sort_by(|a, b| a.start.total_cmp(&b.start));
    shown
}

/// Whether `text` ends a sentence: `.`, `?`, `!` or `…`, before any
/// closing quote or bracket.
fn ends_sentence(text: &str) -> bool {
    text.trim_end_matches(['"', '\'', '”', '’', ')', ']', '»'])
        .ends_with(['.', '?', '!', '…'])
}

/// The words cut into captions.
fn group<'a>(words: &'a [Word], layout: &Layout) -> Vec<&'a [Word]> {
    let mut groups = Vec::new();
    let mut first = 0;
    for index in 1..=words.len() {
        let Some(word) = words.get(index) else {
            break;
        };
        let before = &words[index - 1];
        let ends = ends_sentence(&before.text)
            || before.turn
            || (word.speaker.is_some() && word.speaker != before.speaker)
            || word.start - before.end > layout.pause
            || !fits(&words[first..=index], layout);
        if ends {
            groups.push(&words[first..index]);
            first = index;
        }
    }
    if first < words.len() {
        groups.push(&words[first..]);
    }
    groups
}

fn width(words: &[Word]) -> usize {
    words
        .iter()
        .map(|word| word.text.chars().count())
        .sum::<usize>()
        + words.len().saturating_sub(1)
}

/// Lines filled one after another, each as full as it goes.
fn greedy(words: &[Word], line: usize) -> Vec<&[Word]> {
    let mut lines = Vec::new();
    let mut first = 0;
    for index in 1..words.len() {
        if width(&words[first..=index]) > line {
            lines.push(&words[first..index]);
            first = index;
        }
    }
    if first < words.len() {
        lines.push(&words[first..]);
    }
    lines
}

/// Whether the words fit the layout's lines. One word too long for a line
/// still makes a caption of its own.
fn fits(words: &[Word], layout: &Layout) -> bool {
    words.len() <= 1 || greedy(words, layout.line).len() <= layout.lines.max(1)
}

/// The caption's lines: two of as even a length as fit, else filled in turn.
fn lines(words: &[Word], layout: &Layout) -> Vec<String> {
    let join = |words: &[Word]| {
        words
            .iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let filled = greedy(words, layout.line);
    if filled.len() != 2 {
        return filled.into_iter().map(join).collect();
    }
    // Of the ways to cut in two that fit, the most even, the top line the
    // shorter on a tie.
    let best = (1..words.len())
        .filter(|cut| width(&words[..*cut]) <= layout.line && width(&words[*cut..]) <= layout.line)
        .min_by_key(|cut| {
            let (top, bottom) = (width(&words[..*cut]), width(&words[*cut..]));
            (top.max(bottom), top > bottom)
        });
    match best {
        Some(cut) => vec![join(&words[..cut]), join(&words[cut..])],
        None => filled.into_iter().map(join).collect(),
    }
}

/// Ids `c1`, `c2`… that `document` does not use.
struct Ids<'a> {
    document: &'a Document,
    next: usize,
}

impl<'a> Ids<'a> {
    fn new(document: &'a Document) -> Self {
        Self { document, next: 1 }
    }

    fn next(&mut self) -> String {
        loop {
            let id = format!("c{}", self.next);
            self.next += 1;
            let taken = self.document.track(&id).is_some()
                || self.document.clip(&id).is_some()
                || self.document.markers.iter().any(|marker| marker.id == id);
            if !taken {
                return id;
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
