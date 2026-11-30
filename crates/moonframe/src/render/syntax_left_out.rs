//! `syntax` on a `ui.text` in a build without highlighting: the text stays
//! plain, as for a language with no grammar.

use {
    gpui_kit::{HighlightStyle, component::Theme},
    std::ops::Range,
};

pub(super) fn highlights(
    _: Option<&str>,
    _: &str,
    _: &Theme,
) -> Vec<(Range<usize>, HighlightStyle)> {
    Vec::new()
}
