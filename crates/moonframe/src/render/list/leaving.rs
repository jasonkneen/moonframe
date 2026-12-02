//! Keyed rows of a `ui.list` that go: a row with a `key` and a `transition`
//! in its rules keeps its last drawing where it was when it goes, shrinking
//! away while the rows under it move up into its room, as keyed children of
//! a row or column do.
//!
//! Only the rows built are known, so a row is taken to have gone, rather than
//! scrolled out of what is built, when the rows that were around it are both
//! still there and now next to each other: at the top, the first row closed
//! up to the top; at the bottom, the last one is the list's last. A row
//! without a key counts as still there when one without a key is built
//! right after the row before it. A row already leaving keeps leaving
//! whatever arrives around it.
//!
//! A row that went from above what the box showed goes at once: the list
//! keeps the row read at its top in place, which a row shrinking above it
//! would push down.

use {
    super::super::{Cx, Draw, Painter, Place},
    crate::motion::{Leaves, ListRow, ListRows, Shown},
    gpui_kit::*,
    moonframe_core::{Direction, List, Node, RowHeights, TransitionKind},
    std::{collections::HashMap, rc::Rc},
};

/// Less than this is layout's rounding, not a row showing.
const SLACK: f32 = 0.5;
/// The most rows one list draws leaving at once: more go at once, so a mod
/// taking rows out every frame cannot pile them up.
const MAX_LEAVING: usize = 64;

/// Where row `index` of a list at `place` draws: a keyed row under its key,
/// as it is drawn while leaving, so its state stays its own; another under
/// its number.
pub(super) fn row_place<'w>(place: &Place<'w>, node: &Node, index: usize) -> Place<'w> {
    match node {
        Node::Stack(stack) => match stack.key.as_deref() {
            Some(key) => place.keyed(key, Direction::Column),
            None => place.child(index, Direction::Column),
        },
        _ => place.child(index, Direction::Column),
    }
}

/// A row leaving: what it was, where it is now, and how much of it shows.
pub(super) struct Gone<'w> {
    key: &'w str,
    leaves: &'w Leaves,
    /// Its height at rest.
    height: f32,
    place: Place<'w>,
    /// The row it sits above, in the list as it is now.
    at: usize,
    shown: Shown,
}

impl Gone<'_> {
    /// How tall it is this frame.
    fn height(&self) -> f32 {
        self.height * self.shown.moving().unwrap_or(1.0)
    }
}

/// This frame's leaving rows, in the order they sit.
pub(super) struct Leaving<'w> {
    gone: Vec<Gone<'w>>,
}

impl<'w> Leaving<'w> {
    /// Compares the rows built now with those the list drew before, and
    /// records the new ones (with those still leaving) for the next frame.
    /// `showed` is how far down its rows the box showed from as the frame
    /// began.
    pub(super) fn plan(
        painter: &mut Painter<'w, '_>,
        place: &Place<'w>,
        list: &'w List,
        showed: f32,
    ) -> Self {
        let before = painter
            .last_keyed
            .and_then(|last| last.lists.get(&place.path));
        // The last frame's drawings of rows that showed, by key.
        let drawn: HashMap<&str, &Leaves> = before
            .into_iter()
            .flat_map(|before| &before.rows)
            .filter(|row| !row.leaving)
            .filter_map(|row| Some((row.key.as_deref()?, row.leaves.as_ref()?)))
            .collect();
        let mut now = Now {
            keys: HashMap::new(),
            start: list.start,
            unkeyed: Vec::with_capacity(list.rows.len()),
        };
        let mut rows = Vec::with_capacity(list.rows.len());
        for (offset, node) in list.rows.iter().enumerate() {
            let index = list.start + offset;
            let stack = match node {
                Node::Stack(stack) if stack.key.is_some() => Some(stack),
                _ => None,
            };
            now.unkeyed.push(stack.is_none());
            let key = stack.and_then(|stack| stack.key.as_deref());
            let leaves = stack.zip(key).and_then(|(stack, key)| {
                now.keys.insert(key, index);
                let keyed = place.keyed(key, Direction::Column);
                let transition = painter.keyed_transition(stack, &keyed)?;
                // Tracked while it shows, so going eases from shown.
                painter.shown(&keyed, true, Some(&transition));
                // The last frame's copy while the row is unchanged:
                // compared, not copied, each frame.
                let node = drawn
                    .get(key)
                    .filter(|leaves| *leaves.node == *node)
                    .map_or_else(|| Rc::new(node.clone()), |leaves| leaves.node.clone());
                Some(Leaves { node, transition })
            });
            rows.push(ListRow {
                key: key.map(str::to_owned),
                index,
                top: 0.0,
                height: list.row_height.height(index),
                leaves,
                leaving: false,
            });
        }
        let mut gone = Vec::new();
        // Each with its place top to bottom, those already leaving first,
        // to finish before new ones start.
        let mut went: Vec<_> = before
            .map(|before| closed_gaps(&before.rows, &now, list.count))
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .collect();
        went.sort_by_key(|(_, (row, _))| !row.leaving);
        for (order, (row, at)) in went {
            let (Some(key), Some(leaves)) = (&row.key, &row.leaves) else {
                continue;
            };
            let keyed = place.keyed(key, Direction::Column);
            if gone.len() == MAX_LEAVING {
                painter.motion.forget(&keyed.path);
                continue;
            }
            // Gone from above what showed: at once, as the list keeps the
            // row read at its top where it was.
            let above = !row.leaving && row.top + row.height <= showed + SLACK;
            let shown = if above {
                Shown::Settled(false)
            } else {
                painter.shown(&keyed, false, Some(&leaves.transition))
            };
            if shown.hidden() {
                painter.motion.forget(&keyed.path);
                continue;
            }
            gone.push((order, key.as_str(), leaves, row.height, at, keyed, shown));
        }
        // A leaving row sits under those leaving above it.
        gone.sort_by_key(|(order, _, _, _, at, ..)| (*at, *order));
        let leaving = Self {
            gone: gone
                .into_iter()
                .map(|(_, key, leaves, height, at, place, shown)| Gone {
                    key,
                    leaves,
                    height,
                    place,
                    at,
                    shown,
                })
                .collect(),
        };
        let heights = &list.row_height;
        for row in &mut rows {
            row.top = heights.top(row.index) + leaving.offset(row.index);
        }
        let mut above = 0.0;
        for gone in &leaving.gone {
            rows.push(ListRow {
                key: Some(gone.key.to_owned()),
                index: gone.at,
                top: heights.top(gone.at) + above,
                height: gone.height,
                leaves: Some(gone.leaves.clone()),
                leaving: true,
            });
            above += gone.height();
        }
        let animated = rows.iter().any(|row| row.leaves.is_some());
        tracing::trace!(
            target: "moonframe::list",
            path = %place.path,
            before = before.map(|before| before.rows.len()),
            rows = rows.len(),
            animated,
            leaving = leaving.gone.len(),
            "list rows"
        );
        // Only a list with a row that can leave is kept for the next frame.
        painter.motion.drew_list(
            place.path.clone(),
            animated.then(|| ListRows {
                rows,
                seen: painter.now,
            }),
        );
        leaving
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
            let element = painter.moving(true, |painter| {
                gone.leaves.node.draw(painter, &gone.place, cx)
            });
            let fades = matches!(
                gone.leaves.transition.kind,
                TransitionKind::Fade | TransitionKind::SlideFade
            );
            let amount = gone.shown.moving().unwrap_or(1.0);
            let outer = div()
                .absolute()
                .top(crate::zoom::px(top))
                .left_0()
                .right_0()
                .h(crate::zoom::px(gone.height()))
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .h(crate::zoom::px(gone.height))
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

/// The rows built now: each keyed one's number, and which have no key.
struct Now<'a> {
    keys: HashMap<&'a str, usize>,
    start: usize,
    /// From `start`, whether each row built has no key.
    unkeyed: Vec<bool>,
}

impl Now<'_> {
    /// Whether row `index` is built and has no key.
    fn unkeyed(&self, index: usize) -> bool {
        index
            .checked_sub(self.start)
            .and_then(|at| self.unkeyed.get(at))
            .copied()
            .unwrap_or(false)
    }
}

/// The rows of `before` that went, each with the row it now sits above:
/// runs of rows missing now whose neighbours are both still there and now
/// next to each other (or the run was at the top or the bottom of the
/// list), and rows already leaving wherever they now sit, unless none of
/// the rows that showed is still there: the list was replaced.
fn closed_gaps<'r>(
    before: &'r [ListRow],
    now: &Now<'_>,
    count: usize,
) -> Vec<(&'r ListRow, usize)> {
    let mut order: Vec<&ListRow> = before.iter().collect();
    // A leaving row sits above the row at its index.
    order.sort_by_key(|row| (row.index, !row.leaving));
    let mut gone = Vec::new();
    let mut run: Vec<&ListRow> = Vec::new();
    let mut previous: Option<usize> = None;
    let mut at_top = true;
    // Whether any row that showed is found again.
    let mut stayed = false;
    // Ends the run before a row found at `at`: all of it gone when `closed`,
    // else only the rows already leaving.
    let mut close = |run: &mut Vec<&'r ListRow>, at: Option<usize>, closed: bool| {
        for row in run.drain(..) {
            if closed || row.leaving {
                gone.push((row, at.unwrap_or(row.index).min(count)));
            }
        }
    };
    for row in order {
        let found = match &row.key {
            Some(key) => now.keys.get(key.as_str()).copied(),
            // Without a key: still there if a row without one is built
            // where it would be now, else not known.
            None => {
                let next = previous.map_or(at_top.then_some(0), |previous| Some(previous + 1));
                match next.filter(|next| now.unkeyed(*next)) {
                    Some(next) => Some(next),
                    None => {
                        close(&mut run, next, false);
                        previous = None;
                        at_top = false;
                        continue;
                    },
                }
            },
        };
        match found {
            // Called back while leaving: drawn as a row again.
            Some(_) if row.leaving => {},
            Some(index) => {
                stayed = true;
                let closed = match previous {
                    Some(previous) => index == previous + 1,
                    None => at_top && index == 0,
                };
                close(&mut run, Some(index), closed);
                previous = Some(index);
                at_top = false;
            },
            None => {
                // At the top while the rows missing from it were the first
                // ones, one after another; one already leaving holds no place.
                let place = run.iter().filter(|row| !row.leaving).count();
                if previous.is_none() && !row.leaving && row.index != place {
                    at_top = false;
                }
                run.push(row);
            },
        }
    }
    // A run after the last row still there: gone if that row is the last.
    let closed = previous.map_or(count == 0, |previous| previous + 1 == count);
    let at = previous
        .map(|previous| previous + 1)
        .or(closed.then_some(count));
    close(&mut run, at, closed);
    if !stayed && count > 0 {
        gone.clear();
    }
    gone
}

#[cfg(test)]
mod tests;
