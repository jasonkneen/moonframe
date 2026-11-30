//! A `ui.text`'s words, colored by `syntax` and its `marks` drawn in the
//! `text-mark` part's look over them: the marked spans' background, color
//! and weight, the warning color light enough to read through by default,
//! as `markdown-find`'s.

use {
    super::{Painter, Place},
    crate::color::ThemeColor as _,
    gpui_kit::{component::Theme, *},
    moonframe_core::{Case, Part, Style, Text, Weight},
    std::ops::Range,
};

/// A mark's background when the stylesheet sets none.
const MARK_ALPHA: f32 = 0.3;

/// The text as `case` shows it, as one element: plain, colored, marked.
pub(super) fn content<'w>(
    text: &'w Text,
    case: Option<Case>,
    painter: &Painter<'w, '_>,
    place: &Place<'w>,
    theme: &Theme,
) -> AnyElement {
    let (shown, marks) = text.shown(case);
    let colored = super::syntax::highlights(text.syntax.as_deref(), &shown, theme);
    if marks.is_empty() && colored.is_empty() {
        return shown.into_any_element();
    }
    let runs = if marks.is_empty() {
        colored
    } else {
        let look = painter.look(Part::TextMark, &Default::default(), false, place);
        merged(&colored, &marks, mark_style(&look.base, theme))
    };
    StyledText::new(shown)
        .with_highlights(runs)
        .into_any_element()
}

/// A mark's look: its background, and its color and weight when set.
fn mark_style(style: &Style, theme: &Theme) -> HighlightStyle {
    HighlightStyle {
        background_color: Some(
            style
                .background
                .map_or(theme.warning.opacity(MARK_ALPHA), |color| color.hsla(theme)),
        ),
        color: style.color.map(|color| color.hsla(theme)),
        font_weight: style.weight.map(|weight| match weight {
            Weight::Light => FontWeight::LIGHT,
            Weight::Normal => FontWeight::NORMAL,
            Weight::Medium => FontWeight::MEDIUM,
            Weight::Semibold => FontWeight::SEMIBOLD,
            Weight::Bold => FontWeight::BOLD,
        }),
        ..HighlightStyle::default()
    }
}

/// `colored`'s runs with `marks` laid over them in `mark`: one run per
/// piece between any two of their edges, in order and apart, as GPUI
/// takes them. A marked piece of colored code keeps its color unless the
/// mark sets one.
fn merged(
    colored: &[(Range<usize>, HighlightStyle)],
    marks: &[Range<usize>],
    mark: HighlightStyle,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut edges: Vec<usize> = colored
        .iter()
        .map(|(range, _)| range)
        .chain(marks)
        .flat_map(|range| [range.start, range.end])
        .collect();
    edges.sort_unstable();
    edges.dedup();
    let within = |range: &Range<usize>, piece: &Range<usize>| {
        range.start <= piece.start && piece.end <= range.end
    };
    let mut runs: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for pair in edges.windows(2) {
        let piece = pair[0]..pair[1];
        let color = colored
            .iter()
            .find(|(range, _)| within(range, &piece))
            .map(|(_, style)| *style);
        let marked = marks.iter().any(|range| within(range, &piece));
        let style = match (color, marked) {
            (Some(color), true) => color.highlight(mark),
            (Some(color), false) => color,
            (None, true) => mark,
            (None, false) => continue,
        };
        match runs.last_mut() {
            Some((last, kept)) if last.end == piece.start && *kept == style => last.end = piece.end,
            _ => runs.push((piece, style)),
        }
    }
    runs
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use {
        super::merged,
        gpui_kit::{HighlightStyle, hsla},
    };

    #[test]
    fn marks_lie_over_the_colors_in_runs_in_order_and_apart() {
        let red = HighlightStyle {
            color: Some(hsla(0., 1., 0.5, 1.)),
            ..HighlightStyle::default()
        };
        let mark = HighlightStyle {
            background_color: Some(hsla(0.1, 1., 0.5, 0.3)),
            ..HighlightStyle::default()
        };
        // "let acme = 1": `let` colored, "t ac" marked.
        let runs = merged(&[(0..3, red)], &[2..6], mark);
        let both = red.highlight(mark);
        assert_eq!(runs, [(0..2, red), (2..3, both), (3..6, mark)]);
        // Marks alone, and adjacent equal pieces kept as one run.
        assert_eq!(merged(&[], &[4..8], mark), [(4..8, mark)]);
        assert_eq!(merged(&[(0..3, red), (3..5, red)], &[], mark), [(
            0..5,
            red
        )]);
    }
}
