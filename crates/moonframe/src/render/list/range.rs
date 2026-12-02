//! A `ui.list` with `range`: told which rows show, and how far it is
//! scrolled, as the user scrolls, so its mod can ask a provider for the
//! rows around them while `count` stays the whole total, and knows when it
//! is at the top. Told only of changes, and at most every [`EVERY`]
//! while they come fast, the last one always arriving.

use {
    super::super::{Cx, Painter, Place, pointer::Sender},
    gpui_kit::*,
    moonframe_core::{Action, Data, RowHeights, with_fields},
    std::{
        cell::{Cell, RefCell},
        collections::{BTreeMap, HashMap},
        rc::Rc,
        time::{Duration, Instant},
    },
};

/// The least time between two messages of one list.
const EVERY: Duration = Duration::from_millis(100);
/// How long a list not drawn is remembered: its window closed, or the
/// view dropped it.
const FORGET: Duration = Duration::from_secs(60);

thread_local! {
    /// What each list told its mod, by its window and place.
    static KEPT: RefCell<HashMap<String, Kept>> = RefCell::new(HashMap::new());
}

/// The rows that show, one-based; `(0, 0)` when none does.
pub(super) type Shown = (usize, usize);

/// What a list tells: the rows that show, and how far down it is scrolled
/// in whole pixels.
pub(super) type Reading = (Shown, i64);

#[derive(Default)]
struct Kept {
    /// The list drawn there: its id and `range`. Another list in its place
    /// starts afresh.
    list: Option<(String, Action)>,
    /// The last range told, and when.
    told: Option<(Reading, Instant)>,
    /// A range held back until [`EVERY`] has passed.
    untold: Option<Reading>,
    /// The window frame it was last drawn in, and when.
    frame: u64,
    seen: Option<Instant>,
    /// Counts the lists drawn here: a range held back for one is never
    /// sent once another took its place.
    generation: u64,
}

/// What to do with a range the list read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tell {
    Now,
    /// Held back: send the latest after this long, if the list it was held
    /// for (of this generation) is still there.
    After(Duration, u64),
    /// Nothing new, or already held back.
    No,
}

/// The rows of `count`, as tall as `heights` says, that show in a box
/// `height` high scrolled `scrolled` down, one-based. Half a pixel either
/// way is layout's rounding, not a row showing.
pub(super) fn shown(scrolled: f32, height: f32, heights: &RowHeights, count: usize) -> Shown {
    if count == 0 || height <= 0.0 {
        return (0, 0);
    }
    let top = scrolled.max(0.0) + 0.5;
    let bottom = (scrolled + height - 0.5).max(top);
    let first = heights.at(top, count).min(count - 1);
    let last = heights.at(bottom, count).clamp(first, count - 1);
    (first + 1, last + 1)
}

/// Whether the list `list` at `key`, drawn in window frame `frame` and
/// showing `rows`, tells its mod `now`.
fn tell(key: &str, list: &(String, Action), frame: u64, rows: Reading, now: Instant) -> Tell {
    KEPT.with_borrow_mut(|kept| {
        kept.retain(|_, entry| {
            entry
                .seen
                .is_none_or(|seen| now.saturating_duration_since(seen) < FORGET)
        });
        let entry = kept.entry(key.to_owned()).or_default();
        // Missing from the frame before: drawn anew, so its mod (whose
        // state may have started over) is told again. Another list in its
        // place, or the same asking elsewhere, is told afresh too, and what
        // was held back for the last one is dropped.
        if (frame > 0 && entry.frame + 1 < frame) || entry.list.as_ref() != Some(list) {
            *entry = Kept {
                list: Some(list.clone()),
                generation: entry.generation + 1,
                ..Kept::default()
            };
        }
        entry.frame = frame;
        entry.seen = Some(now);
        if entry.untold.is_some() {
            entry.untold = Some(rows);
            return Tell::No;
        }
        match entry.told {
            Some((told, _)) if told == rows => Tell::No,
            Some((_, at)) if now.saturating_duration_since(at) < EVERY => {
                entry.untold = Some(rows);
                Tell::After(EVERY - now.saturating_duration_since(at), entry.generation)
            },
            _ => {
                entry.told = Some((rows, now));
                Tell::Now
            },
        }
    })
}

/// The range held back from the list `key` of `generation`, if that list
/// is still there (drawn in `frame`, the window's last, or the one before)
/// and it is not the range told; and the list's `range`, which tells it.
fn late(key: &str, generation: u64, frame: u64, now: Instant) -> Option<(Reading, Action)> {
    KEPT.with_borrow_mut(|kept| {
        let entry = kept.get_mut(key)?;
        // Held for another list: what waits now is that one's.
        if entry.generation != generation {
            return None;
        }
        if frame > 0 && entry.frame + 1 < frame {
            entry.untold = None;
            return None;
        }
        let rows = entry.untold.take()?;
        if entry.told.is_some_and(|(told, _)| told == rows) {
            return None;
        }
        entry.told = Some((rows, now));
        Some((rows, entry.list.as_ref()?.1.clone()))
    })
}

/// `msg` with `first`, `last` and `y` added.
pub(super) fn message(msg: &Data, ((first, last), y): Reading) -> Data {
    let number = |row: usize| Data::Integer(row as i64);
    with_fields(
        msg,
        BTreeMap::from([
            ("first".to_owned(), number(first)),
            ("last".to_owned(), number(last)),
            ("y".to_owned(), Data::Integer(y)),
        ]),
    )
}

/// A box of no size among the list's children that reads `handle` once
/// the list has laid out and scrolled, and tells `range` what shows.
pub(super) fn reader(
    id: &str,
    range: &Action,
    handle: &ScrollHandle,
    rows: Rc<Cell<Bounds<Pixels>>>,
    heights: &RowHeights,
    count: usize,
    painter: &Painter<'_, '_>,
    place: &Place<'_>,
    cx: Cx,
) -> Option<AnyElement> {
    let Action::Send { to, msg } = range else {
        return None;
    };
    if painter.preview {
        return None;
    }
    let key = format!("{:?}/{}", painter.window, place.path);
    let list = (id.to_owned(), range.clone());
    let frame = painter.frame;
    let (app, owner) = (cx.entity().downgrade(), place.owner.to_owned());
    let sender = Sender {
        app: app.clone(),
        owner: owner.clone(),
        to: to.clone(),
    };
    let (msg, handle, heights) = (msg.clone(), handle.clone(), heights.clone());
    let element = canvas(
        move |_, window, cx| {
            // From the box's top, how far down the rows it shows: above the
            // first while the list's padding shows.
            let shows = handle.bounds();
            let scrolled = crate::zoom::unscaled(shows.top() - rows.get().top());
            let height = crate::zoom::unscaled(shows.size.height);
            let rows = (
                shown(scrolled, height, &heights, count),
                crate::zoom::unscaled(-handle.offset().y).max(0.0).round() as i64,
            );
            match tell(&key, &list, frame, rows, Instant::now()) {
                Tell::No => {},
                Tell::Now => {
                    let msg = message(&msg, rows);
                    window.defer(cx, move |window, cx| sender.send(msg, window, cx));
                },
                Tell::After(wait, generation) => {
                    window
                        .spawn(cx, async move |cx| {
                            cx.background_executor().timer(wait).await;
                            let _ = cx.update(|window, cx| {
                                let frame =
                                    super::super::viewer::frame(window.window_handle().window_id());
                                if let Some((rows, Action::Send { to, msg })) =
                                    late(&key, generation, frame, Instant::now())
                                {
                                    let sender = Sender { app, owner, to };
                                    sender.send(message(&msg, rows), window, cx);
                                }
                            });
                        })
                        .detach();
                },
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_0();
    Some(element.into_any_element())
}

#[cfg(test)]
mod tests {
    use {
        super::{Action, Data, RowHeights, Tell, late, message, shown, tell},
        std::time::{Duration, Instant},
    };

    fn every(row: f32) -> RowHeights {
        RowHeights::Same(row)
    }

    fn list(msg: &str) -> (String, Action) {
        let msg = Data::String(msg.to_owned());
        ("list".to_owned(), Action::Send { to: None, msg })
    }

    #[test]
    fn the_rows_any_part_of_which_shows() {
        // Rows 20 high in a box 100 high: five, and a sixth once scrolled.
        assert_eq!(shown(0.0, 100.0, &every(20.0), 1000), (1, 5));
        assert_eq!(shown(10.0, 100.0, &every(20.0), 1000), (1, 6));
        assert_eq!(shown(20.0, 100.0, &every(20.0), 1000), (2, 6));
        // Rounding is not a row showing.
        assert_eq!(shown(19.7, 100.0, &every(20.0), 1000), (2, 6));
        // At the end, or with fewer rows than room.
        assert_eq!(shown(19_900.0, 100.0, &every(20.0), 1000), (996, 1000));
        assert_eq!(shown(0.0, 100.0, &every(20.0), 3), (1, 3));
        assert_eq!(shown(0.0, 100.0, &every(20.0), 0), (0, 0));
        assert_eq!(shown(0.0, 0.0, &every(20.0), 10), (0, 0));
        // Padding above the rows takes room the rows do not show in.
        assert_eq!(shown(-20.0, 100.0, &every(20.0), 1000), (1, 4));
        // Squeezed at the end, or scrolled past it: the last row.
        assert_eq!(shown(199.75, 0.25, &every(20.0), 10), (10, 10));
        assert_eq!(shown(5000.0, 100.0, &every(20.0), 10), (10, 10));
        // Rows of their own heights: 44, then 60, then 44s.
        let own = RowHeights::each([44.0, 60.0, 44.0, 44.0, 44.0]);
        assert_eq!(shown(0.0, 100.0, &own, 5), (1, 2));
        assert_eq!(shown(50.0, 100.0, &own, 5), (2, 4));
    }

    #[test]
    fn changes_are_told_at_most_every_little_while_and_the_last_arrives() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let (key, rows) = ("told", list("rows"));
        assert_eq!(tell(key, &rows, 1, ((1, 5), 0), at(0)), Tell::Now);
        assert_eq!(tell(key, &rows, 2, ((1, 5), 0), at(10)), Tell::No);
        assert_eq!(
            tell(key, &rows, 3, ((2, 6), 0), at(30)),
            Tell::After(Duration::from_millis(70), 1)
        );
        // Held back already: the latest replaces it.
        assert_eq!(tell(key, &rows, 4, ((3, 7), 0), at(50)), Tell::No);
        assert_eq!(
            late(key, 1, 4, at(100)),
            Some((((3, 7), 0), rows.1.clone()))
        );
        assert_eq!(late(key, 1, 4, at(100)), None);
        assert_eq!(tell(key, &rows, 5, ((9, 13), 0), at(300)), Tell::Now);
        // Back where it was told before the wait ended: nothing to say.
        assert_eq!(
            tell(key, &rows, 6, ((10, 14), 0), at(310)),
            Tell::After(Duration::from_millis(90), 1)
        );
        assert_eq!(tell(key, &rows, 7, ((9, 13), 0), at(320)), Tell::No);
        assert_eq!(late(key, 1, 7, at(400)), None);
    }

    #[test]
    fn a_list_drawn_again_after_a_gap_tells_its_mod_again() {
        let now = Instant::now();
        let (key, rows) = ("again", list("rows"));
        assert_eq!(tell(key, &rows, 1, ((1, 5), 0), now), Tell::Now);
        assert_eq!(tell(key, &rows, 2, ((1, 5), 0), now), Tell::No);
        // Not drawn in frame 3.
        assert_eq!(tell(key, &rows, 4, ((1, 5), 0), now), Tell::Now);
    }

    #[test]
    fn another_list_in_the_same_place_is_told_afresh_and_drops_what_waited() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let (key, old, new) = ("replaced", list("old"), list("new"));
        assert_eq!(tell(key, &old, 1, ((1, 5), 0), at(0)), Tell::Now);
        assert_eq!(
            tell(key, &old, 2, ((2, 6), 0), at(10)),
            Tell::After(Duration::from_millis(90), 1)
        );
        // The same rows, another list: told at once.
        assert_eq!(tell(key, &new, 3, ((2, 6), 0), at(20)), Tell::Now);
        // The new list scrolls before the old wait ends: its own range
        // waits, and the old wait leaves it alone.
        assert_eq!(
            tell(key, &new, 4, ((3, 7), 0), at(30)),
            Tell::After(Duration::from_millis(90), 2)
        );
        assert_eq!(late(key, 1, 4, at(100)), None);
        assert_eq!(late(key, 2, 4, at(120)), Some((((3, 7), 0), new.1.clone())));
    }

    #[test]
    fn a_range_held_back_for_a_list_gone_is_not_sent() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let (key, rows) = ("gone", list("rows"));
        assert_eq!(tell(key, &rows, 1, ((1, 5), 0), at(0)), Tell::Now);
        assert_eq!(
            tell(key, &rows, 2, ((2, 6), 0), at(10)),
            Tell::After(Duration::from_millis(90), 1)
        );
        // Frames 3 and 4 drew the window without it.
        assert_eq!(late(key, 1, 4, at(100)), None);
    }

    #[test]
    fn a_list_not_drawn_for_long_is_forgotten() {
        let start = Instant::now();
        let (key, rows) = ("forgotten", list("rows"));
        assert_eq!(tell(key, &rows, 1, ((1, 5), 0), start), Tell::Now);
        let later = start + super::FORGET + Duration::from_secs(1);
        assert_eq!(tell("other", &rows, 1, ((1, 5), 0), later), Tell::Now);
        assert!(super::KEPT.with_borrow(|kept| !kept.contains_key(key)));
    }

    #[test]
    fn the_message_is_the_mods_with_the_rows_added() {
        let Data::Map(told) = message(&Data::String("rows".into()), ((3, 9), 120)) else {
            panic!("a map")
        };
        assert_eq!(told.get("msg"), Some(&Data::String("rows".into())));
        assert_eq!(told.get("first"), Some(&Data::Integer(3)));
        assert_eq!(told.get("last"), Some(&Data::Integer(9)));
        assert_eq!(told.get("y"), Some(&Data::Integer(120)));
    }

    #[test]
    fn a_scroll_within_the_same_rows_is_told_too() {
        let now = Instant::now();
        let (key, rows) = ("scrolled", list("rows"));
        assert_eq!(tell(key, &rows, 1, ((1, 5), 0), now), Tell::Now);
        let later = now + Duration::from_millis(200);
        assert_eq!(tell(key, &rows, 2, ((1, 5), 8), later), Tell::Now);
    }
}
