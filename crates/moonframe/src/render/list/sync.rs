//! Synchronous pre-render list window sync: before [`Painter`] walks the node
//! tree for a scrolled frame, updates any `ui.list` whose scroll handle moved
//! past its built window in place so newly visible rows paint on the same frame
//! without a blank flash or a full `view()` re-run.

use {
    super::{
        super::{ends, styling},
        FIRST_HEIGHT, OVERSCAN, scroll,
    },
    crate::motion::Motion,
    gpui_kit::WindowId,
    moonframe_core::{ListWindow, Workspace},
    std::{
        cell::RefCell,
        collections::HashMap,
        time::{Duration, Instant},
    },
};

/// How long a list not drawn is remembered.
const FORGET: Duration = Duration::from_secs(60);

struct Tracked {
    owner: String,
    id: String,
    pad: scroll::Pad,
    seen: Instant,
}

thread_local! {
    /// Lists drawn per window, keyed by element path.
    static TRACKED: RefCell<HashMap<Option<WindowId>, HashMap<String, Tracked>>> =
        RefCell::new(HashMap::new());
}

/// Remembers a drawn `ui.list` so subsequent frames can evaluate newly visible
/// rows synchronously before painting.
pub(super) fn remember(
    window: Option<WindowId>,
    path: &str,
    owner: &str,
    id: &str,
    pad: scroll::Pad,
) {
    let now = Instant::now();
    TRACKED.with_borrow_mut(|windows| {
        let lists = windows.entry(window).or_default();
        lists.retain(|_, entry| now.saturating_duration_since(entry.seen) < FORGET);
        lists.insert(path.to_owned(), Tracked {
            owner: owner.to_owned(),
            id: id.to_owned(),
            pad,
            seen: now,
        });
    });
}

/// Drops tracked lists for windows that have closed.
pub(crate) fn closed(open: &[WindowId]) {
    TRACKED.with_borrow_mut(|windows| {
        windows.retain(|window, _| window.is_none_or(|id| open.contains(&id)));
    });
}

/// Updates every remembered `ui.list` in `window` whose scrolled viewport moved
/// outside its built rows, using scoped row evaluation in [`Workspace`].
/// Returns whether any list window changed.
pub(crate) fn sync(
    workspace: &mut Workspace,
    motion: &mut Motion,
    window: Option<WindowId>,
) -> bool {
    let now = Instant::now();
    let entries: Vec<(String, String, String, scroll::Pad)> = TRACKED.with_borrow_mut(|windows| {
        let Some(lists) = windows.get_mut(&window) else {
            return Vec::new();
        };
        lists.retain(|_, entry| now.saturating_duration_since(entry.seen) < FORGET);
        lists
            .iter()
            .map(|(path, entry)| {
                (
                    path.clone(),
                    entry.owner.clone(),
                    entry.id.clone(),
                    entry.pad,
                )
            })
            .collect()
    });
    let mut changed = false;
    for (path, owner, id, pad) in entries {
        let Some(list) = workspace.list(&owner, &id) else {
            continue;
        };
        let handle = motion.scroll(&path);
        let rows_of = &list.row_height;
        let was_at_end = list.frame.follow && styling::at_vertical_end(&handle);
        let predicted = scroll::predict(list, &handle, pad, window, &path);
        let mut scrolled = predicted.scrolled;
        let scroll_end = list
            .ends
            .as_deref()
            .and_then(|ends| ends.scroll_end.as_ref())
            .is_some_and(|asked| ends::would_scroll_end(window, &path, asked));
        let height = f32::from(handle.bounds().size.height);
        let height = if height > 0.0 {
            height
        } else {
            FIRST_HEIGHT
        };
        if (was_at_end && !predicted.jumped) || scroll_end {
            scrolled = (pad.top + rows_of.total(list.count) + pad.bottom - height).max(0.0);
        }
        let shown = rows_of.shown(scrolled, height, list.count);
        let built = list.start..list.start + list.rows.len();
        if shown.start < built.start || shown.end > built.end {
            let target = ListWindow {
                start: shown.start.saturating_sub(OVERSCAN),
                len: shown.len() + 2 * OVERSCAN,
            };
            if workspace.set_list_window(&owner, &id, target) {
                changed = true;
                if let Some(updated) = workspace.list(&owner, &id) {
                    scroll::after_sync(
                        updated,
                        pad,
                        window,
                        &path,
                        predicted.anchor_delta,
                        scrolled,
                    );
                }
            }
        }
    }
    changed
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use {
        super::*,
        gpui_kit::{point, px},
        moonframe_core::Node,
        std::fs,
    };

    fn text_of(node: &Node) -> &str {
        match node {
            Node::Text(text) => &text.text,
            other => panic!("expected text row, got {other:?}"),
        }
    }

    #[test]
    fn sync_evaluates_scrolled_rows_before_paint_without_rerunning_view() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("main.luau"),
            r#"
local view_runs = 0
return mod {
  view = function()
    view_runs += 1
    return ui.column {
      ui.text(`views {view_runs}`),
      ui.list {
        id = "big",
        count = 100000,
        row_height = 20,
        row = function(i) return ui.text(`row {i}`) end,
      },
    }
  end,
}
"#,
        )
        .unwrap();
        let mut workspace = Workspace::open(dir.path(), false);
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
        let views_before = workspace.views_run();

        let mut motion = Motion::default();
        let path = "shell/1";
        remember(None, path, "shell", "big", scroll::Pad::default());

        // Simulate jumping the scroll handle far past OVERSCAN (to row 5000).
        let handle = motion.scroll(path);
        handle.set_offset(point(px(0.), px(-100_000.)));

        assert!(sync(&mut workspace, &mut motion, None));
        assert_eq!(
            workspace.views_run(),
            views_before,
            "syncing scrolled rows must not re-run view()"
        );

        let list = workspace.list("shell", "big").unwrap();
        let shown = list.row_height.shown(100_000., FIRST_HEIGHT, list.count);
        let built = list.start..list.start + list.rows.len();
        assert!(
            shown.start >= built.start && shown.end <= built.end,
            "shown {shown:?} must already be built ({built:?}) before List::draw paints"
        );
        assert_eq!(text_of(&list.rows[shown.start - list.start]), "row 5001");

        // A second sync at the same offset is a no-op.
        assert!(!sync(&mut workspace, &mut motion, None));
    }

    #[test]
    fn sync_predicts_scroll_to_y_scroll_end_and_variable_heights() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("main.luau"),
            r#"
return mod {
  init = function() return { jump = nil, to_end = nil } end,
  update = function(state, msg)
    if msg == "jump" then state.jump = { y = 12000 } end
    if msg == "end" then state.to_end = 1 end
  end,
  view = function(state)
    return ui.column {
      ui.list {
        id = "var",
        count = 1000,
        row_height = function(i) return if i % 2 == 0 then 30 else 20 end,
        scroll_to = state.jump,
        scroll_end = state.to_end,
        row = function(i) return ui.text(`v{i}`) end,
      },
    }
  end,
}
"#,
        )
        .unwrap();
        let mut workspace = Workspace::open(dir.path(), false);
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
        let mut motion = Motion::default();
        let path = "shell/var-test";
        remember(None, path, "shell", "var", scroll::Pad::default());

        // `scroll_to = { y = 12000 }` updates the built window before List::draw runs.
        workspace.send("shell", "shell", moonframe_core::Data::from("jump"));
        let views_after_jump = workspace.views_run();
        assert!(sync(&mut workspace, &mut motion, None));
        assert_eq!(workspace.views_run(), views_after_jump);
        let list = workspace.list("shell", "var").unwrap();
        let shown = list.row_height.shown(12_000., FIRST_HEIGHT, list.count);
        assert!(shown.start >= list.start && shown.end <= list.start + list.rows.len());

        // `scroll_end` predicts the bottom rows before List::draw runs.
        workspace.send("shell", "shell", moonframe_core::Data::from("end"));
        let views_after_end = workspace.views_run();
        assert!(sync(&mut workspace, &mut motion, None));
        assert_eq!(workspace.views_run(), views_after_end);
        let list = workspace.list("shell", "var").unwrap();
        assert_eq!(list.start + list.rows.len(), 1000);
        assert_eq!(text_of(list.rows.last().unwrap()), "v1000");
    }

    #[test]
    fn sync_and_place_share_one_anchor_decision_when_rows_arrive_with_scroll() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("main.luau"),
            r#"
return mod {
  init = function() return { count = 1000, offset = 0 } end,
  update = function(state, msg)
    if msg == "append100" then
      state.count += 100
    elseif msg == "prepend100" then
      state.count += 100
      state.offset += 100
    elseif msg == "prepend10_append50" then
      state.count += 60
      state.offset += 10
    end
  end,
  view = function(state)
    return ui.column {
      ui.list {
        id = "keyed",
        count = state.count,
        row_height = 20,
        row = function(i)
          local key = `k{i - state.offset}`
          return ui.row { key = key, ui.text(key) }
        end,
      },
    }
  end,
}
"#,
        )
        .unwrap();
        let mut workspace = Workspace::open(dir.path(), false);
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
        let mut motion = Motion::default();
        let pad = scroll::Pad::default();
        let path = "shell/anchor-sync-regression";
        remember(None, path, "shell", "keyed", pad);

        // Frame 1: scroll to row 100 (`y = 2000`) and establish anchor `k101` at index 100.
        let handle = motion.scroll(path);
        handle.set_offset(point(px(0.), px(-2_000.)));
        assert!(sync(&mut workspace, &mut motion, None));
        let list = workspace.list("shell", "keyed").unwrap();
        let placed = scroll::place(list, &handle, pad, None, path);
        assert_eq!(placed.scrolled, 2_000.);

        // Frame 2: 100 rows are appended AND the user jumps from row 100 to row 500 (`y = 10000`).
        // Before sync replaces `built`, `k101` is still at index 100 (unchanged), so the anchor
        // decision is zero shift. Replacing the rows drops `k101` from `built`; `scroll::place`
        // must reuse sync's anchor decision rather than assuming a 100-row prepend.
        workspace.send("shell", "shell", moonframe_core::Data::from("append100"));
        handle.set_offset(point(px(0.), px(-10_000.)));
        assert!(sync(&mut workspace, &mut motion, None));
        // A second sync before paint must be a no-op and not trigger a fallback prepend shift.
        assert!(!sync(&mut workspace, &mut motion, None));
        let list = workspace.list("shell", "keyed").unwrap();
        let placed = scroll::place(list, &handle, pad, None, path);
        assert_eq!(
            placed.scrolled, 10_000.,
            "append + jump must not double-shift"
        );
        assert_eq!(f32::from(handle.offset().y), -10_000.);
        let shown = list
            .row_height
            .shown(placed.scrolled, FIRST_HEIGHT, list.count);
        let built = list.start..list.start + list.rows.len();
        assert!(
            shown.start >= built.start && shown.end <= built.end,
            "painted rows {shown:?} must stay within built window {built:?}"
        );

        // Frame 3: 100 rows are prepended while parked at row 500 (`y = 10000`).
        // Sync + place must shift once to row 600 (`y = 12000`), not double-shift.
        workspace.send("shell", "shell", moonframe_core::Data::from("prepend100"));
        assert!(sync(&mut workspace, &mut motion, None));
        let list = workspace.list("shell", "keyed").unwrap();
        let placed = scroll::place(list, &handle, pad, None, path);
        assert_eq!(placed.scrolled, 12_000.);
        assert_eq!(f32::from(handle.offset().y), -12_000.);
        let shown = list
            .row_height
            .shown(placed.scrolled, FIRST_HEIGHT, list.count);
        let built = list.start..list.start + list.rows.len();
        assert!(shown.start >= built.start && shown.end <= built.end);

        // Frame 4: 10 rows prepended + 50 rows appended while jumping to row 100 (`y = 2000`).
        // Pre-replacement rows still contain the anchor shifted by +10 rows (+200px), not +60.
        workspace.send(
            "shell",
            "shell",
            moonframe_core::Data::from("prepend10_append50"),
        );
        handle.set_offset(point(px(0.), px(-2_000.)));
        assert!(sync(&mut workspace, &mut motion, None));
        let list = workspace.list("shell", "keyed").unwrap();
        let placed = scroll::place(list, &handle, pad, None, path);
        assert_eq!(placed.scrolled, 2_200.);
        assert_eq!(f32::from(handle.offset().y), -2_200.);
        let shown = list
            .row_height
            .shown(placed.scrolled, FIRST_HEIGHT, list.count);
        let built = list.start..list.start + list.rows.len();
        assert!(shown.start >= built.start && shown.end <= built.end);
    }
}
