use {
    super::{ListRow, Now, closed_gaps},
    std::collections::HashMap,
};

fn row(key: &str, index: usize, leaving: bool) -> ListRow {
    ListRow {
        key: Some(key.to_owned()),
        index,
        top: 20.0 * index as f32,
        height: 20.0,
        leaves: None,
        leaving,
    }
}

/// A row without a key at `index`.
fn plain(index: usize) -> ListRow {
    ListRow {
        key: None,
        ..row("", index, false)
    }
}

/// The rows built now, from `start`: `Some(key)` for a keyed one.
fn gone_from(
    before: &[ListRow],
    start: usize,
    built: &[Option<&'static str>],
    count: usize,
) -> Vec<(String, usize)> {
    let now = Now {
        keys: built
            .iter()
            .enumerate()
            .filter_map(|(at, key)| Some(((*key)?, start + at)))
            .collect::<HashMap<_, _>>(),
        start,
        unkeyed: built.iter().map(Option::is_none).collect(),
    };
    closed_gaps(before, &now, count)
        .into_iter()
        .map(|(row, at)| (row.key.clone().unwrap_or_default(), at))
        .collect()
}

/// The keyed rows built now, from 0.
fn gone(before: &[ListRow], now: &[&'static str], count: usize) -> Vec<(String, usize)> {
    let built: Vec<_> = now.iter().copied().map(Some).collect();
    gone_from(before, 0, &built, count)
}

fn left(key: &str, at: usize) -> Vec<(String, usize)> {
    vec![(key.to_owned(), at)]
}

#[test]
fn a_row_taken_out_from_between_two_leaves_above_the_next() {
    let before = [row("a", 0, false), row("b", 1, false), row("c", 2, false)];
    assert_eq!(gone(&before, &["a", "c"], 2), left("b", 1));
}

#[test]
fn rows_scrolled_out_of_what_is_built_do_not_leave() {
    // Scrolled down: the first rows are no longer built, the rest keep
    // their numbers.
    let before = [row("a", 0, false), row("b", 1, false), row("c", 2, false)];
    assert!(gone_from(&before, 2, &[Some("c")], 10).is_empty());
    // Scrolled up: the last rows built are no longer built.
    let before = [row("x", 7, false), row("y", 8, false), row("z", 9, false)];
    assert!(gone_from(&before, 7, &[Some("x")], 10).is_empty());
}

#[test]
fn the_first_and_last_rows_leave_too() {
    let before = [row("a", 0, false), row("b", 1, false), row("c", 2, false)];
    assert_eq!(gone(&before, &["b", "c"], 2), left("a", 0));
    assert_eq!(gone(&before, &["a", "b"], 2), left("c", 2));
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
    assert_eq!(gone(&before, &["a", "c"], 2), left("b", 1));
}

#[test]
fn a_leaving_row_keeps_leaving_as_rows_arrive_around_it() {
    // "x" arrives between "a" and "c" while "b" leaves above "c".
    let before = [row("a", 0, false), row("b", 1, true), row("c", 1, false)];
    assert_eq!(gone(&before, &["a", "x", "c"], 3), left("b", 2));
    // And one arriving after the last row.
    let before = [row("a", 0, false), row("b", 1, true)];
    assert_eq!(gone(&before, &["a", "x"], 2), left("b", 1));
}

#[test]
fn a_leaving_row_called_back_is_not_gone() {
    let before = [row("a", 0, false), row("b", 1, true), row("c", 1, false)];
    assert!(gone(&before, &["a", "b", "c"], 3).is_empty());
}

#[test]
fn a_new_list_in_its_place_leaves_nothing() {
    let before = [row("a", 0, false), row("b", 1, false)];
    assert!(gone(&before, &["x", "y"], 2).is_empty());
}

#[test]
fn rows_without_a_key_count_as_neighbours() {
    // "a", a row without a key, "b": "b" taken out, last.
    let before = [row("a", 0, false), plain(1), row("b", 2, false)];
    assert_eq!(gone_from(&before, 0, &[Some("a"), None], 2), left("b", 2));
    // "a", "b", a row without a key, "c": "b" taken out, before it.
    let before = [
        row("a", 0, false),
        row("b", 1, false),
        plain(2),
        row("c", 3, false),
    ];
    assert_eq!(
        gone_from(&before, 0, &[Some("a"), None, Some("c")], 3),
        left("b", 1)
    );
    // A row without a key first, then "a" taken out.
    let before = [plain(0), row("a", 1, false), row("b", 2, false)];
    assert_eq!(gone_from(&before, 0, &[None, Some("b")], 2), left("a", 1));
}

#[test]
fn a_row_without_a_key_not_found_again_leaves_nothing() {
    // Where the row without a key was, a keyed one is built: not known.
    let before = [row("a", 0, false), plain(1), row("b", 2, false)];
    assert!(gone_from(&before, 0, &[Some("a"), Some("x")], 2).is_empty());
}

#[test]
fn a_list_replaced_while_a_row_leaves_drops_it() {
    // "b" leaving above "c", then the list holds other rows altogether.
    let before = [row("a", 0, false), row("b", 1, true), row("c", 1, false)];
    assert!(gone(&before, &["x", "y"], 2).is_empty());
    // Emptied, though, all of it leaves.
    assert_eq!(gone(&before, &[], 0).len(), 3);
}

#[test]
fn rows_leaving_together_keep_their_order() {
    // "b" leaving above "c", then "a" taken out too: "a" stays above "b".
    let before = [
        row("a", 0, false),
        row("b", 1, true),
        row("c", 1, false),
        row("d", 2, false),
    ];
    assert_eq!(gone(&before, &["c", "d"], 2), [
        ("a".to_owned(), 0),
        ("b".to_owned(), 0)
    ]);
}

#[test]
fn the_first_rows_taken_out_together_leave() {
    let before = [row("a", 0, false), row("b", 1, false), row("c", 2, false)];
    assert_eq!(gone(&before, &["c"], 1), [
        ("a".to_owned(), 0),
        ("b".to_owned(), 0)
    ]);
}
