//! Keeping `app.acp` within the host's value limit ([`moonframe_providers::MAX_ENTRIES`]).
//!
//! Each run's transcript can hold hundreds of tool calls, so thirty saved runs
//! together easily pass the limit and would make the whole publish fail. When
//! they do, older finished runs give up their tool-call details first while
//! keeping their text, summary and `tool_count`, then the oldest finished runs
//! go; active runs stay whole unless even they alone do not fit.

use serde_json::{Value, json};

/// Leave headroom below [`moonframe_providers::MAX_ENTRIES`] so both
/// `publish_json` and mods that keep `app.acp.runs` in their own state stay
/// within the host's 10,000-value limit.
pub(crate) const PUBLISH_LIMIT: usize = moonframe_providers::MAX_ENTRIES * 8 / 10;

/// How many values `value` is to the host, which counts each one.
pub(crate) fn values(value: &Value) -> usize {
    1 + match value {
        Value::Array(items) => items.iter().map(values).sum(),
        Value::Object(fields) => fields.values().map(values).sum(),
        _ => 0,
    }
}

/// Fits `runs` (newest first, each paired with whether it is finished) into
/// `room` values, as a JSON array.
pub(crate) fn runs(mut runs: Vec<(bool, Value)>, room: usize) -> Value {
    if room == 0 {
        return Value::Array(Vec::new());
    }
    let mut total: usize = 1 + runs.iter().map(|(_, run)| values(run)).sum::<usize>();
    if total <= room {
        return Value::Array(runs.into_iter().map(|(_, run)| run).collect());
    }

    // First: compact finished runs, oldest first, keeping their reply text and
    // metadata while dropping per-call tool and plan details.
    for (finished, run) in runs.iter_mut().rev() {
        if total <= room {
            break;
        }
        if !*finished {
            continue;
        }
        let before = values(run);
        compact_finished(run);
        total -= before.saturating_sub(values(run));
    }

    // Second: drop finished runs, oldest first, so live replies keep their
    // text and tool details for as long as they fit on their own.
    while total > room {
        let Some(index) = runs.iter().rposition(|(finished, _)| *finished) else {
            break;
        };
        let (_, removed) = runs.remove(index);
        total -= values(&removed);
    }

    // Third: if active runs alone still exceed the room, trim their oldest
    // transcript parts, plan and tools, oldest active run first.
    for (_, run) in runs.iter_mut().rev() {
        if total <= room {
            break;
        }
        trim_active(run, &mut total, room);
    }

    // Last resort: drop the oldest remaining runs.
    while total > room {
        let Some((_, removed)) = runs.pop() else {
            break;
        };
        total -= values(&removed);
    }

    Value::Array(runs.into_iter().map(|(_, run)| run).collect())
}

/// Drops tool calls and plan entries from a finished run, folding any text
/// parts into a single text part so the run stays compact without losing what
/// the agent said.
fn compact_finished(run: &mut Value) {
    let Some(fields) = run.as_object_mut() else {
        return;
    };
    fields.insert("tools".to_owned(), Value::Array(Vec::new()));
    fields.insert("plan".to_owned(), Value::Array(Vec::new()));
    let mut text = String::new();
    if let Some(parts) = fields.get("parts").and_then(Value::as_array) {
        for part in parts {
            if part.get("kind").and_then(Value::as_str) == Some("text")
                && let Some(chunk) = part.get("text").and_then(Value::as_str)
                && !chunk.is_empty()
            {
                if !text.is_empty() {
                    text.push_str("\n\n");
                }
                text.push_str(chunk);
            }
        }
    }
    let parts = if text.is_empty() {
        Vec::new()
    } else {
        vec![json!({ "kind": "text", "text": text })]
    };
    fields.insert("parts".to_owned(), Value::Array(parts));
}

/// Trims an active run's oldest parts, then plan and tools, until `total` fits
/// in `room`.
fn trim_active(run: &mut Value, total: &mut usize, room: usize) {
    let Some(fields) = run.as_object_mut() else {
        return;
    };
    if let Some(parts) = fields.get_mut("parts").and_then(Value::as_array_mut) {
        while *total > room && !parts.is_empty() {
            let removed = parts.remove(0);
            *total -= values(&removed);
        }
    }
    for key in ["plan", "tools"] {
        if *total <= room {
            break;
        }
        if let Some(list) = fields.get_mut(key).and_then(Value::as_array_mut)
            && !list.is_empty()
        {
            let before: usize = list.iter().map(values).sum();
            list.clear();
            *total -= before;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn heavy_run(id: &str, status: &str, calls: usize) -> Value {
        let tool_list: Vec<Value> = (0..calls)
            .map(|n| {
                json!({
                    "id": format!("t{n}"),
                    "title": format!("Read file {n}"),
                    "kind": "read",
                    "status": "completed",
                    "ms": 12,
                })
            })
            .collect();
        let recent: Vec<Value> = tool_list.iter().rev().take(12).rev().cloned().collect();
        json!({
            "id": id,
            "owner": "feedback",
            "agent": "claude",
            "text": "fix it",
            "status": status,
            "message": "Done.",
            "tool_count": calls,
            "tools": recent,
            "plan": [{ "content": "step 1", "status": "completed" }],
            "parts": [
                { "kind": "text", "text": "Looking." },
                { "kind": "tools", "tools": tool_list },
                { "kind": "text", "text": "Done." },
            ],
        })
    }

    #[test]
    fn thirty_heavy_finished_runs_fit_by_compacting_the_oldest_first() {
        let input: Vec<(bool, Value)> = (0..30)
            .map(|n| (true, heavy_run(&format!("r{n}"), "done", 90)))
            .collect();
        assert!(
            values(&Value::Array(
                input.iter().map(|(_, r)| r.clone()).collect()
            )) > 10_000
        );

        let room = PUBLISH_LIMIT - 100;
        let fitted = runs(input, room);
        let list = fitted.as_array().unwrap();

        assert!(values(&fitted) <= room);
        assert_eq!(list.len(), 30, "all 30 runs stay visible once compacted");
        // Newest run is untouched.
        assert_eq!(list[0]["id"], "r0");
        assert_eq!(list[0]["tools"].as_array().unwrap().len(), 12);
        assert_eq!(list[0]["parts"].as_array().unwrap().len(), 3);
        // Oldest run kept its reply text and tool_count, dropped tool details.
        let oldest = list.last().unwrap();
        assert_eq!(oldest["id"], "r29");
        assert_eq!(oldest["tool_count"], 90);
        assert_eq!(oldest["tools"], json!([]));
        assert_eq!(oldest["plan"], json!([]));
        assert_eq!(
            oldest["parts"],
            json!([{ "kind": "text", "text": "Looking.\n\nDone." }])
        );
    }

    #[test]
    fn active_runs_stay_whole_while_finished_runs_compact() {
        let input = vec![
            (false, heavy_run("active", "running", 120)),
            (true, heavy_run("old-1", "done", 120)),
            (true, heavy_run("old-2", "done", 120)),
        ];
        let active_cost = values(&input[0].1);
        let room = active_cost + 200;
        let fitted = runs(input, room);
        let list = fitted.as_array().unwrap();

        assert!(values(&fitted) <= room);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0]["id"], "active");
        assert_eq!(list[0]["tools"].as_array().unwrap().len(), 12);
        assert_eq!(list[0]["parts"].as_array().unwrap().len(), 3);
        assert_eq!(list[2]["tools"], json!([]));
    }

    #[test]
    fn finished_runs_go_before_an_active_run_is_trimmed() {
        let input = vec![
            (false, heavy_run("active", "running", 120)),
            (true, heavy_run("old-1", "done", 120)),
            (true, heavy_run("old-2", "done", 120)),
        ];
        let active_cost = values(&input[0].1);
        // The active run fits alone, but not beside any compacted history.
        let room = active_cost + 5;
        let fitted = runs(input, room);
        let list = fitted.as_array().unwrap();

        assert!(values(&fitted) <= room);
        assert_eq!(list.len(), 1, "finished runs are dropped");
        assert_eq!(list[0]["id"], "active");
        assert_eq!(list[0]["tools"].as_array().unwrap().len(), 12);
        assert_eq!(list[0]["parts"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn an_active_run_too_big_alone_is_trimmed_not_dropped() {
        let input = vec![
            (false, heavy_run("active", "running", 120)),
            (true, heavy_run("old", "done", 120)),
        ];
        let fitted = runs(input, 200);
        let list = fitted.as_array().unwrap();

        assert!(values(&fitted) <= 200);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["id"], "active");
        assert_eq!(list[0]["text"], "fix it");
    }

    #[test]
    fn drops_oldest_runs_if_compacting_is_not_enough() {
        let input: Vec<(bool, Value)> = (0..10)
            .map(|n| (true, heavy_run(&format!("r{n}"), "done", 10)))
            .collect();
        let fitted = runs(input, 90);
        let list = fitted.as_array().unwrap();
        assert!(values(&fitted) <= 90);
        assert!(!list.is_empty());
        assert_eq!(list[0]["id"], "r0");
    }

    #[test]
    fn zero_room_returns_empty() {
        let input = vec![(true, heavy_run("r0", "done", 5))];
        assert_eq!(runs(input, 0), json!([]));
    }
}
