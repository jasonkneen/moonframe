//! A file's words and sentences as the mod that asked gets them: plain
//! lists of tables, built as data rather than JSON, which no message bound
//! limits.

use {super::Transcript, moonframe_core::Data};

/// A count as Luau holds it.
pub(super) fn count(value: usize) -> Data {
    Data::Integer(i64::try_from(value).unwrap_or(i64::MAX))
}

/// Seconds to the millisecond, a share to the hundredth.
fn round(value: f64, places: f64) -> Data {
    Data::from((value * places).round() / places)
}

pub(super) fn words(transcript: &Transcript) -> Data {
    Data::List(
        transcript
            .words
            .iter()
            .map(|word| {
                let mut fields = vec![
                    ("text", Data::from(word.text.as_str())),
                    ("start", round(word.start, 1000.0)),
                    ("end", round(word.end, 1000.0)),
                ];
                if let Some(confidence) = word.confidence {
                    fields.push(("confidence", round(f64::from(confidence), 100.0)));
                }
                if let Some(speaker) = &word.speaker {
                    fields.push(("speaker", Data::from(speaker.as_str())));
                }
                if word.turn {
                    fields.push(("turn", Data::from(true)));
                }
                Data::map(fields)
            })
            .collect(),
    )
}

pub(super) fn sentences(transcript: &Transcript) -> Data {
    Data::List(
        transcript
            .sentences
            .iter()
            .map(|sentence| {
                let mut fields = vec![
                    ("text", Data::from(sentence.text.as_str())),
                    ("start", round(sentence.start, 1000.0)),
                    ("end", round(sentence.end, 1000.0)),
                    ("first", count(sentence.first)),
                    ("last", count(sentence.last)),
                    ("turn", count(sentence.turn)),
                ];
                if let Some(speaker) = &sentence.speaker {
                    fields.push(("speaker", Data::from(speaker.as_str())));
                }
                Data::map(fields)
            })
            .collect(),
    )
}
