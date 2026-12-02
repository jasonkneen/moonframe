//! Keyed rows of a `ui.list` that go: a row with a `key` and a `transition`
//! in its rules keeps its last drawing where it was when it goes, shrinking
//! away while the rows under it move up into its room, as keyed children of
//! a row or column do.
//!
//! Only the rows built are known, so a row is taken to have gone, rather than
//! scrolled out of what is built, when the rows that were around it are both
//! still there and now next to each other: at the top, the first row closed
//! up to the top; at the bottom, the last one is the list's last.

use {
    super::super::{Cx, Draw, Painter, Place},
    crate::motion::{ListRow, ListRows, Shown},
    gpui_kit::*,
    moonframe_core::{Direction, List, Node, RowHeights, TransitionKind},
    std::{collections::HashMap, rc::Rc},
};

/// A row leaving: what it was, where it is now, and how much of it shows.
pub(super) struct Gone<'w> {
    row: &'w ListRow,
    place: Place<'w>,
    /// The row it sits above, in the list as it is now.
    at: usize,
    shown: Shown,
}

impl Gone<'_> {
    /// How tall it is this frame.
    fn height(&self) -> f32 {
        self.row.height * self.shown.moving().unwrap_or(1.0)
    }
}

/// This frame's leaving rows, in the order they sit.
pub(super) struct Leaving<'w> {
    gone: Vec<Gone<'w>>,
}

impl<'w> Leaving<'w> {
    /// Compares the rows built now with those the list drew before, and
    /// records the new ones (with those still leaving) for the next frame.
    pub(super) fn plan(painter: &mut Painter<'w, '_>, place: &Place<'w>, list: &'w List) -> Self {
        let before = painter
            .last_keyed
            .and_then(|last| last.lists.get(&place.path));
        let mut now: HashMap<&str, usize> = HashMap::new();
        let mut rows = Vec::new();
        for (offset, node) in list.rows.iter().enumerate() {
            let Node::Stack(stack) = node else {
                continue;
            };
            let Some(key) = stack.key.as_deref() else {
                continue;
            };
            let index = list.start + offset;
            now.insert(key, index);
            let keyed = place.keyed(key, Direction::Column);
            let transition = painter.keyed_transition(stack, &keyed);
            if let Some(transition) = &transition {
                // Tracked while it shows, so going eases from shown.
                painter.shown(&keyed, true, Some(transition));
            }
            // The last frame's copy while the row is unchanged: compared,
            // not copied, each frame.
            let same = before
                .and_then(|before| {
                    before
                        .rows
                        .iter()
                        .find(|row| row.key == key && !row.leaving)
                })
                .filter(|row| *row.node == *node)
                .map(|row| row.node.clone());
            rows.push(ListRow {
                key: key.to_owned(),
                index,
                node: same.unwrap_or_else(|| Rc::new(node.clone())),
                transition,
                height: list.row_height.height(index),
                leaving: false,
            });
        }
        let mut gone = Vec::new();
        if let Some(before) = before {
            for (row, at) in closed_gaps(&before.rows, &now, list.count) {
                let Some(transition) = &row.transition else {
                    continue;
                };
                let keyed = place.keyed(&row.key, Direction::Column);
                let shown = painter.shown(&keyed, false, Some(transition));
                if shown.hidden() {
                    painter.motion.forget(&keyed.path);
                    continue;
                }
                rows.push(ListRow {
                    index: at,
                    leaving: true,
                    ..row.clone()
                });
                gone.push(Gone {
                    row,
                    place: keyed,
                    at,
                    shown,
                });
            }
        }
        tracing::trace!(
            target: "moonframe::list",
            path = %place.path,
            before = before.map(|before| before.rows.len()),
            keyed = rows.len(),
            animated = rows.iter().filter(|row| row.transition.is_some()).count(),
            leaving = gone.len(),
            "list rows"
        );
        painter.motion.drew_list(place.path.clone(), ListRows {
            rows,
            seen: painter.now,
        });
        Self { gone }
    }

    /// How far down leaving rows above it push row `index`.
    pub(super) fn offset(&self, index: usize) -> f32 {
        self.gone
            .iter()
            .filter(|gone| gone.at <= index)
            .map(Gone::height)
            .sum()
    }

    /// The room leaving rows take, added to the list's height.
    pub(super) fn extra(&self) -> f32 {
        self.gone.iter().map(Gone::height).sum()
    }

    /// The leaving rows, each drawn where it was, clipped to what still
    /// shows of it; they take no clicks.
    pub(super) fn draw(
        &self,
        painter: &mut Painter<'w, '_>,
        heights: &RowHeights,
        cx: Cx,
    ) -> Vec<AnyElement> {
        let mut elements = Vec::with_capacity(self.gone.len());
        let mut above = 0.0;
        for gone in &self.gone {
            // Below the row above its place, and any leaving before it there.
            let top = heights.top(gone.at) + above;
            above += gone.height();
            let element =
                painter.moving(true, |painter| gone.row.node.draw(painter, &gone.place, cx));
            let fades = gone.row.transition.is_some_and(|transition| {
                matches!(
                    transition.kind,
                    TransitionKind::Fade | TransitionKind::SlideFade
                )
            });
            let amount = gone.shown.moving().unwrap_or(1.0);
            let outer = div()
                .absolute()
                .top(px(top))
                .left_0()
                .right_0()
                .h(px(gone.height()))
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .h(px(gone.row.height))
                        .child(element),
                )
                .child(div().absolute().inset_0().occlude());
            elements.push(
                if fades {
                    outer.opacity(amount)
                } else {
                    outer
                }
                .into_any_element(),
            );
        }
        elements
    }
}

/// The rows of `before` that went, each with the row it now sits above:
/// runs of rows missing now whose neighbours are both still there and now
/// next to each other (or the run was at the top or the bottom of the list).
fn closed_gaps<'r>(
    before: &'r [ListRow],
    now: &HashMap<&str, usize>,
    count: usize,
) -> Vec<(&'r ListRow, usize)> {
    let mut order: Vec<&ListRow> = before.iter().collect();
    // A leaving row sits above the row at its index.
    order.sort_by_key(|row| (row.index, !row.leaving));
    let mut gone = Vec::new();
    let mut run: Vec<&ListRow> = Vec::new();
    let mut previous: Option<usize> = None;
    let mut at_top = true;
    for row in order {
        match now.get(row.key.as_str()) {
            Some(&index) if !row.leaving => {
                let closed = match previous {
                    Some(previous) => index == previous + 1,
                    None => at_top && index == 0,
                };
                if closed {
                    gone.extend(run.iter().map(|row| (*row, index)));
                }
                run.clear();
                previous = Some(index);
                at_top = false;
            },
            Some(_) => {},
            None => {
                if previous.is_none() && row.index != 0 {
                    at_top = false;
                }
                run.push(row);
            },
        }
    }
    // A run after the last row still there: gone if that row is the last.
    if !run.is_empty() && previous.map_or(count == 0, |previous| previous + 1 == count) {
        gone.extend(run.iter().map(|row| (*row, count)));
    }
    gone
}

#[cfg(test)]
mod tests {
    use {
        super::{ListRow, closed_gaps},
        moonframe_core::Node,
        std::{collections::HashMap, rc::Rc},
    };

    fn row(key: &str, index: usize, leaving: bool) -> ListRow {
        ListRow {
            key: key.to_owned(),
            index,
            node: Rc::new(Node::Spacer),
            transition: None,
            height: 20.0,
            leaving,
        }
    }

    fn gone(
        before: &[ListRow],
        now: &[(&'static str, usize)],
        count: usize,
    ) -> Vec<(String, usize)> {
        let now: HashMap<&str, usize> = now.iter().copied().collect();
        closed_gaps(before, &now, count)
            .into_iter()
            .map(|(row, at)| (row.key.clone(), at))
            .collect()
    }

    #[test]
    fn a_row_taken_out_from_between_two_leaves_above_the_next() {
        let before = [row("a", 0, false), row("b", 1, false), row("c", 2, false)];
        assert_eq!(gone(&before, &[("a", 0), ("c", 1)], 2), [(
            "b".to_owned(),
            1
        )]);
    }

    #[test]
    fn rows_scrolled_out_of_what_is_built_do_not_leave() {
        // Scrolled down: the first rows are no longer built, the rest keep
        // their numbers.
        let before = [row("a", 0, false), row("b", 1, false), row("c", 2, false)];
        assert!(gone(&before, &[("c", 2)], 10).is_empty());
        // Scrolled up: the last rows built are no longer built.
        let before = [row("x", 7, false), row("y", 8, false), row("z", 9, false)];
        assert!(gone(&before, &[("x", 7)], 10).is_empty());
    }

    #[test]
    fn the_first_and_last_rows_leave_too() {
        let before = [row("a", 0, false), row("b", 1, false), row("c", 2, false)];
        assert_eq!(gone(&before, &[("b", 0), ("c", 1)], 2), [(
            "a".to_owned(),
            0
        )]);
        assert_eq!(gone(&before, &[("a", 0), ("b", 1)], 2), [(
            "c".to_owned(),
            2
        )]);
        assert_eq!(gone(&before, &[], 0), [
            ("a".to_owned(), 0),
            ("b".to_owned(), 0),
            ("c".to_owned(), 0)
        ]);
    }

    #[test]
    fn a_leaving_row_keeps_leaving_above_its_row() {
        // Frame after: "b" is still leaving, above "c" now at 1.
        let before = [row("a", 0, false), row("b", 1, true), row("c", 1, false)];
        assert_eq!(gone(&before, &[("a", 0), ("c", 1)], 2), [(
            "b".to_owned(),
            1
        )]);
    }

    #[test]
    fn a_new_list_in_its_place_leaves_nothing() {
        let before = [row("a", 0, false), row("b", 1, false)];
        assert!(gone(&before, &[("x", 0), ("y", 1)], 2).is_empty());
    }
}
