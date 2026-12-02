//! How many views one mod may keep watching. Every view runs again on each
//! index change, inline on the provider's tick, and some (`context`,
//! `history`) walk the vault's git history: an unbounded number of them
//! from one mod would stall the provider for every other.

use {super::views::View, serde_json::Value, std::collections::BTreeMap};

/// Views of any kind one mod may watch at once.
const MAX_VIEWS: usize = 64;
/// Views that read git history one mod may watch at once.
const MAX_HISTORY_VIEWS: usize = 8;

/// Whether `kind` walks git history on every refresh.
fn reads_history(kind: Option<&str>) -> bool {
    matches!(kind, Some("context" | "diff" | "history"))
}

fn kind(query: &Value) -> Option<&str> {
    query.get("kind").and_then(Value::as_str)
}

/// Why `owner` may not add the view `key` asking `query`, if it may not. A
/// view replacing one the mod already has (same id) does not count twice.
pub(super) fn refusal(
    views: &BTreeMap<(String, String), View>,
    key: &(String, String),
    query: &Value,
) -> Option<String> {
    let others = views
        .iter()
        .filter(|(other, _)| other.0 == key.0 && *other != key);
    let (total, history) = others.fold((0, 0), |(total, history), (_, view)| {
        let reads = usize::from(reads_history(kind(&view.query)));
        (total + 1, history + reads)
    });
    if total >= MAX_VIEWS {
        return Some(format!("too many views: at most {MAX_VIEWS} per mod"));
    }
    if reads_history(kind(query)) && history >= MAX_HISTORY_VIEWS {
        return Some(format!(
            "too many history views: at most {MAX_HISTORY_VIEWS} per mod"
        ));
    }
    None
}
