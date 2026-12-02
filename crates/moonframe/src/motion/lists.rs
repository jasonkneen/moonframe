//! The rows each `ui.list` drew, kept for the next frame so a keyed row
//! that goes can still be drawn while it leaves.
//!
//! Only lists with a row that has a transition are kept, and only those
//! rows keep their drawing. Lists a frame does not draw are carried over
//! within a budget of lists and rows, so a mod that draws its list under a
//! new path every frame keeps no more than that budget alive.

use {
    moonframe_core::{ListWindow, Node, Transition},
    std::{
        collections::HashMap,
        rc::Rc,
        time::{Duration, Instant},
    },
};

/// How long a list not drawn keeps its rows for a leave to play.
const KEPT_FOR: Duration = Duration::from_secs(60);
/// The most lists carried over to a frame, those drawn last first.
const KEPT_LISTS: usize = 32;
/// The most rows, all lists together, carried over to a frame.
const KEPT_ROWS: usize = 2 * ListWindow::MAX;

/// A `ui.list`'s rows as last drawn, and those still leaving.
pub(crate) struct ListRows {
    pub(crate) rows: Vec<ListRow>,
    pub(crate) seen: Instant,
}

pub(crate) struct ListRow {
    /// `None` for a row without a key: only where it was is known.
    pub(crate) key: Option<String>,
    /// Its row number; for one leaving, that of the row it sits above.
    pub(crate) index: usize,
    /// Its top among the rows, leaving ones above it included, in pixels.
    pub(crate) top: f32,
    /// Its height at rest, in pixels.
    pub(crate) height: f32,
    /// How it leaves, from its rules, with its last drawing; `None` when it
    /// goes at once.
    pub(crate) leaves: Option<Leaves>,
    pub(crate) leaving: bool,
}

/// How a row leaves, and what it looked like.
#[derive(Clone)]
pub(crate) struct Leaves {
    pub(crate) node: Rc<Node>,
    pub(crate) transition: Transition,
}

/// The rows each list drew, by list path.
pub(crate) type Lists = HashMap<String, Rc<ListRows>>;

/// What of `last` a new frame starts with: the lists drawn most recently,
/// within the budget, and none not drawn for [`KEPT_FOR`].
pub(super) fn carry(last: &Lists, now: Instant) -> Lists {
    let mut recent: Vec<(&String, &Rc<ListRows>)> = last
        .iter()
        .filter(|(_, rows)| now.saturating_duration_since(rows.seen) < KEPT_FOR)
        .collect();
    recent.sort_by_key(|(_, rows)| std::cmp::Reverse(rows.seen));
    let mut kept = 0;
    recent
        .into_iter()
        .take(KEPT_LISTS)
        .take_while(|(_, rows)| {
            kept += rows.rows.len();
            kept <= KEPT_ROWS
        })
        .map(|(path, rows)| (path.clone(), rows.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use {
        super::{KEPT_FOR, KEPT_LISTS, KEPT_ROWS, ListRow, ListRows, Lists, carry},
        std::{
            rc::Rc,
            time::{Duration, Instant},
        },
    };

    fn rows(count: usize, seen: Instant) -> Rc<ListRows> {
        Rc::new(ListRows {
            rows: (0..count)
                .map(|index| ListRow {
                    key: Some(index.to_string()),
                    index,
                    top: 0.0,
                    height: 20.0,
                    leaves: None,
                    leaving: false,
                })
                .collect(),
            seen,
        })
    }

    #[test]
    fn lists_not_drawn_for_long_are_dropped() {
        let start = Instant::now();
        let last: Lists = [("list".to_owned(), rows(3, start))].into();
        assert!(carry(&last, start + Duration::from_secs(1)).contains_key("list"));
        assert!(carry(&last, start + KEPT_FOR).is_empty());
    }

    #[test]
    fn a_list_under_a_new_path_each_frame_keeps_a_bounded_few() {
        let start = Instant::now();
        let mut last = Lists::new();
        for frame in 0..10 * KEPT_LISTS {
            let now = start + Duration::from_millis(frame as u64);
            last = carry(&last, now);
            last.insert(format!("list-{frame}"), rows(10, now));
        }
        assert!(last.len() <= KEPT_LISTS + 1, "{}", last.len());
        // The newest are those kept.
        assert!(last.contains_key(&format!("list-{}", 10 * KEPT_LISTS - 2)));
    }

    #[test]
    fn rows_carried_over_stay_within_the_budget() {
        let start = Instant::now();
        let big = KEPT_ROWS / 2 + 1;
        let last: Lists = (0..4)
            .map(|frame| {
                (
                    format!("list-{frame}"),
                    rows(big, start + Duration::from_millis(frame)),
                )
            })
            .collect();
        let kept = carry(&last, start + Duration::from_secs(1));
        let total: usize = kept.values().map(|rows| rows.rows.len()).sum();
        assert!(total <= KEPT_ROWS, "{total}");
        assert!(kept.contains_key("list-3"), "the newest is kept");
    }
}
