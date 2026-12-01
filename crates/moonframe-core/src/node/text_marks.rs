//! `marks` on a `ui.text`: spans of it drawn marked (the `text-mark`
//! part), such as what a search matched in a row's title. They are given
//! as character positions, 1-based and inclusive as `string.sub` takes
//! them, and kept as byte ranges into the text, in order and apart.

use {super::Text, crate::Case, std::ops::Range};

/// The most marks one text holds.
pub(crate) const MOST_MARKS: usize = 256;

/// `{ start, end }` pairs of character positions (1-based, inclusive) as
/// byte ranges into `text`: sorted, overlapping or touching ones joined,
/// and cut at its end (one past it is dropped). `Err` says what is wrong
/// with a pair.
pub(crate) fn byte_ranges(text: &str, pairs: &[Vec<i64>]) -> Result<Vec<Range<usize>>, String> {
    if pairs.len() > MOST_MARKS {
        return Err(format!("at most {MOST_MARKS} marks"));
    }
    // The byte where each character starts, and the text's end.
    let starts: Vec<usize> = text
        .char_indices()
        .map(|(at, _)| at)
        .chain(std::iter::once(text.len()))
        .collect();
    let chars = starts.len() - 1;
    let mut ranges = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let &[start, end] = pair.as_slice() else {
            return Err("each mark is { start, end }".into());
        };
        if start < 1 || end < start {
            return Err(format!(
                "a mark {{ {start}, {end} }} needs 1 <= start <= end (characters, 1-based, inclusive)"
            ));
        }
        let (Ok(start), Ok(end)) = (usize::try_from(start - 1), usize::try_from(end)) else {
            continue;
        };
        if start >= chars {
            continue;
        }
        ranges.push(starts[start]..starts[end.min(chars)]);
    }
    ranges.sort_by_key(|range| range.start);
    let mut joined: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match joined.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => joined.push(range),
        }
    }
    Ok(joined)
}

impl Text {
    /// Its words as `case` shows them, and its marks' byte ranges in those
    /// words. The whole text changes case at once, so a letter that depends
    /// on its word (a final `Σ` lower-cased is `ς`) is as it is unmarked;
    /// the ranges follow each letter's own change of length (`ß`
    /// upper-cased is `SS`).
    pub fn shown(&self, case: Option<Case>) -> (String, Vec<Range<usize>>) {
        let shown = match case {
            Some(Case::Upper) => self.text.to_uppercase(),
            Some(Case::Lower) => self.text.to_lowercase(),
            Some(Case::None) | None => return (self.text.clone(), self.marks.clone()),
        };
        if self.marks.is_empty() {
            return (shown, Vec::new());
        }
        // Where each byte of the text that starts a letter lands in `shown`.
        let length = |letter: char| -> usize {
            match case {
                Some(Case::Upper) => letter.to_uppercase().map(char::len_utf8).sum(),
                _ => letter.to_lowercase().map(char::len_utf8).sum(),
            }
        };
        let mut lands = std::collections::BTreeMap::new();
        let mut at = 0;
        for (from, letter) in self.text.char_indices() {
            lands.insert(from, at);
            at += length(letter);
        }
        lands.insert(self.text.len(), at);
        // A word-bound change of length a letter alone does not have: none
        // is known, but then each piece changes apart, the marks kept.
        if at != shown.len() {
            return self.shown_piecewise(case);
        }
        let marks = self
            .marks
            .iter()
            .filter_map(|mark| Some(*lands.get(&mark.start)?..*lands.get(&mark.end)?))
            .collect();
        (shown, marks)
    }

    /// [`Text::shown`] with each marked and unmarked piece changing case
    /// apart: the marks always land on their words.
    fn shown_piecewise(&self, case: Option<Case>) -> (String, Vec<Range<usize>>) {
        let change = |piece: &str| match case {
            Some(Case::Upper) => piece.to_uppercase(),
            Some(Case::Lower) => piece.to_lowercase(),
            Some(Case::None) | None => piece.to_owned(),
        };
        let mut shown = String::with_capacity(self.text.len());
        let mut marks = Vec::with_capacity(self.marks.len());
        let mut at = 0;
        for mark in &self.marks {
            shown.push_str(&change(&self.text[at..mark.start]));
            let start = shown.len();
            shown.push_str(&change(&self.text[mark.clone()]));
            marks.push(start..shown.len());
            at = mark.end;
        }
        shown.push_str(&change(&self.text[at..]));
        (shown, marks)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    #[test]
    fn character_positions_become_byte_ranges_sorted_and_joined() {
        // "é" is two bytes: positions count characters.
        let text = "café acme";
        assert_eq!(byte_ranges(text, &[vec![1, 4]]), Ok(vec![0..5]));
        assert_eq!(
            byte_ranges(text, &[vec![6, 9], vec![4, 4]]),
            Ok(vec![3..5, 6..10])
        );
        // Overlapping and touching marks join; one past the end is cut.
        assert_eq!(
            byte_ranges(text, &[vec![1, 2], vec![2, 3], vec![4, 40]]),
            Ok(vec![0..10])
        );
        assert_eq!(byte_ranges(text, &[vec![10, 12]]), Ok(vec![]));
        assert_eq!(byte_ranges("", &[vec![1, 1]]), Ok(vec![]));
        for bad in [vec![0, 2], vec![3, 2], vec![1], vec![1, 2, 3]] {
            assert!(byte_ranges(text, &[bad]).is_err());
        }
        let many: Vec<Vec<i64>> = (1..=257).map(|at| vec![at, at]).collect();
        assert!(byte_ranges(text, &many).is_err());
    }

    #[test]
    fn a_case_change_keeps_the_marks_on_their_words() {
        let mut text = Text::plain("straße acme".into());
        text.marks = byte_ranges(&text.text, &[vec![8, 11]]).unwrap();
        let (shown, marks) = text.shown(Some(Case::Upper));
        assert_eq!(shown, "STRASSE ACME");
        assert_eq!(&shown[marks[0].clone()], "ACME");
        let (shown, marks) = text.shown(None);
        assert_eq!(&shown[marks[0].clone()], "acme");
        // Piece by piece, the same.
        let (shown, marks) = text.shown_piecewise(Some(Case::Upper));
        assert_eq!(&shown[marks[0].clone()], "ACME");
    }

    #[test]
    fn a_mark_changes_no_letter_its_word_decides() {
        // A final sigma lower-cased is ς, marked or not.
        let mut text = Text::plain("ΟΣ ΑΣΤΡΑ".into());
        text.marks = byte_ranges(&text.text, &[vec![2, 2]]).unwrap();
        let (shown, marks) = text.shown(Some(Case::Lower));
        assert_eq!(shown, "ος αστρα");
        assert_eq!(&shown[marks[0].clone()], "ς");
    }
}
