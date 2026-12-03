//! A heard file as `app.words` shows it: its words and sentences as lists
//! Luau reads in place (`Data::VirtualList`), so a long file is neither
//! copied nor held to a publish's bounds, and republishing it is free.

use {
    super::{Stamp, Transcript},
    moonframe_core::{Data, ListSource, SharedList},
    std::{path::PathBuf, sync::Arc},
};

/// A transcript and the lists made of it once, kept while it is shown.
pub(super) struct Published {
    pub(super) transcript: Arc<Transcript>,
    pub(super) stamp: Stamp,
    file: Option<PathBuf>,
    words: SharedList,
    sentences: SharedList,
}

impl Published {
    pub(super) fn new(transcript: Transcript, stamp: Stamp, file: Option<PathBuf>) -> Self {
        let transcript = Arc::new(transcript);
        let words: Arc<dyn ListSource> = Arc::new(Words(Arc::clone(&transcript)));
        let sentences: Arc<dyn ListSource> = Arc::new(Sentences(Arc::clone(&transcript)));
        Self {
            transcript,
            stamp,
            file,
            words: SharedList::new(words),
            sentences: SharedList::new(sentences),
        }
    }

    /// Its fields in `app.words.media[path]`.
    pub(super) fn fields(&self) -> Vec<(&'static str, Data)> {
        let transcript = &self.transcript;
        let mut fields = vec![
            ("state", Data::from("done")),
            ("engine", Data::from(transcript.engine.as_str())),
            ("duration", Data::from(transcript.duration)),
            ("text", Data::from(transcript.text())),
            ("words", Data::VirtualList(self.words.clone())),
            ("sentences", Data::VirtualList(self.sentences.clone())),
        ];
        if let Some(language) = &transcript.language {
            fields.push(("language", Data::from(language.as_str())));
        }
        if let Some(file) = &self.file {
            fields.push(("file", Data::from(file.to_string_lossy().into_owned())));
        }
        fields
    }
}

/// A count as Luau holds it.
fn count(value: usize) -> Data {
    Data::Integer(i64::try_from(value).unwrap_or(i64::MAX))
}

#[derive(Debug)]
struct Words(Arc<Transcript>);

impl ListSource for Words {
    fn len(&self) -> usize {
        self.0.words.len()
    }

    /// Never changes: a new transcript is a new list.
    fn revision(&self) -> u64 {
        0
    }

    fn get(&self, index: usize) -> Option<Data> {
        let word = self.0.words.get(index)?;
        let mut fields = vec![
            ("text", Data::from(word.text.as_str())),
            ("start", Data::from(word.start)),
            ("end", Data::from(word.end)),
        ];
        if let Some(confidence) = word.confidence {
            let rounded = (f64::from(confidence) * 100.0).round() / 100.0;
            fields.push(("confidence", Data::from(rounded)));
        }
        if let Some(speaker) = &word.speaker {
            fields.push(("speaker", Data::from(speaker.as_str())));
        }
        if word.turn {
            fields.push(("turn", Data::from(true)));
        }
        Some(Data::map(fields))
    }
}

#[derive(Debug)]
struct Sentences(Arc<Transcript>);

impl ListSource for Sentences {
    fn len(&self) -> usize {
        self.0.sentences.len()
    }

    fn revision(&self) -> u64 {
        0
    }

    fn get(&self, index: usize) -> Option<Data> {
        let sentence = self.0.sentences.get(index)?;
        let mut fields = vec![
            ("text", Data::from(sentence.text.as_str())),
            ("start", Data::from(sentence.start)),
            ("end", Data::from(sentence.end)),
            ("first", count(sentence.first)),
            ("last", count(sentence.last)),
            ("turn", count(sentence.turn)),
        ];
        if let Some(speaker) = &sentence.speaker {
            fields.push(("speaker", Data::from(speaker.as_str())));
        }
        Some(Data::map(fields))
    }
}
