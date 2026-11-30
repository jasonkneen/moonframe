//! Scoped `ui.list` row evaluation on scroll: `set_list_window` evaluates only
//! newly entering rows without re-running the owner's `view(state, app)`.

use {
    super::*,
    crate::{List, ListWindow, RowHeights},
};

fn text_of(node: &Node) -> &str {
    match node {
        Node::Text(text) => &text.text,
        other => panic!("expected text, got {other:?}"),
    }
}

fn column_list(workspace: &Workspace, owner: &str) -> (String, List) {
    let Some(Node::Stack(column)) = workspace.slot(owner).and_then(crate::Slot::view) else {
        panic!("expected column view for {owner}");
    };
    let header = text_of(&column.children[0]).to_owned();
    let Node::List(list) = &column.children[1] else {
        panic!("expected list at child 1");
    };
    (header, list.clone())
}

#[test]
fn scoped_set_list_window_skips_view_and_reuses_overlapping_and_cached_rows() {
    let source = r#"
local view_runs = 0
local row_calls = {}
return mod {
  view = function()
    view_runs += 1
    return ui.column {
      ui.text(`header {view_runs}`),
      ui.list {
        id = "rows",
        count = 100000,
        row_height = 24,
        row = function(i)
          row_calls[i] = (row_calls[i] or 0) + 1
          return ui.text(`{i}:{row_calls[i]}`)
        end,
      },
    }
  end,
}
"#;
    let dir = app(&[("long", source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );

    let (header, first) = column_list(&workspace, "long");
    assert_eq!(header, "header 1");
    assert_eq!(first.start, 0);
    assert_eq!(first.rows.len(), ListWindow::FIRST.len);
    assert_eq!(text_of(&first.rows[0]), "1:1");
    assert_eq!(text_of(&first.rows[63]), "64:1");

    let views_before = workspace.views_run();

    // Overlapping forward scroll: 32..64 reused without calling row(i),
    // only 64..96 evaluated in Luau.
    assert!(workspace.set_list_window("long", "rows", ListWindow { start: 32, len: 64 }));
    assert_eq!(workspace.views_run(), views_before);
    let (header, overlapped) = column_list(&workspace, "long");
    assert_eq!(header, "header 1", "non-list sibling must stay untouched");
    assert_eq!((overlapped.start, overlapped.rows.len()), (32, 64));
    assert_eq!(
        text_of(&overlapped.rows[0]),
        "33:1",
        "overlapping row must not re-invoke row(i)"
    );
    assert_eq!(text_of(&overlapped.rows[31]), "64:1");
    assert_eq!(
        text_of(&overlapped.rows[32]),
        "65:1",
        "newly entering row evaluated once"
    );
    assert_eq!(text_of(&overlapped.rows[63]), "96:1");

    // Scrolling back into evicted rows hits the bounded LRU cache: zero new row calls.
    assert!(workspace.set_list_window("long", "rows", ListWindow { start: 16, len: 64 }));
    assert_eq!(workspace.views_run(), views_before);
    let (_, back) = column_list(&workspace, "long");
    assert_eq!(text_of(&back.rows[0]), "17:1");
    assert_eq!(text_of(&back.rows[15]), "32:1");
    assert_eq!(text_of(&back.rows[63]), "80:1");

    // Jump across the 100,000-row list and clamp at the end.
    assert!(workspace.set_list_window("long", "rows", ListWindow {
        start: 50_000,
        len: 40,
    }));
    assert_eq!(workspace.views_run(), views_before);
    let (_, mid) = column_list(&workspace, "long");
    assert_eq!((mid.start, mid.rows.len()), (50_000, 40));
    assert_eq!(text_of(&mid.rows[0]), "50001:1");

    assert!(workspace.set_list_window("long", "rows", ListWindow {
        start: 99_970,
        len: 40,
    }));
    assert_eq!(workspace.views_run(), views_before);
    let (_, tail) = column_list(&workspace, "long");
    assert_eq!((tail.start, tail.rows.len()), (99_970, 30));
    assert_eq!(text_of(&tail.rows[0]), "99971:1");
    assert_eq!(text_of(&tail.rows[29]), "100000:1");

    // Scrolling across 100,000 rows in 200 steps never re-runs view().
    for step in 0..200 {
        let start = step * 500;
        workspace.set_list_window("long", "rows", ListWindow { start, len: 32 });
    }
    assert_eq!(workspace.views_run(), views_before);
    let (header, end) = column_list(&workspace, "long");
    assert_eq!(header, "header 1");
    assert_eq!(end.start, 199 * 500);
    assert_eq!(text_of(&end.rows[0]), "99501:1");
}

#[test]
fn state_update_and_reload_invalidate_row_cache_and_stay_scoped_after() {
    let v1 = r#"
return mod {
  init = function(prev) return prev or { tag = "v1" } end,
  update = function(state, msg)
    if msg == "bump" then state.tag = "v2" end
  end,
  view = function(state)
    return ui.column {
      ui.text(state.tag),
      ui.list {
        id = "items",
        count = 100000,
        row_height = 20,
        row = function(i) return ui.text(`{state.tag}:{i}`) end,
      },
    }
  end,
}
"#;
    let dir = app(&[("feed", v1)]);
    let mut workspace = Workspace::open(dir.path(), false);
    let views_initial = workspace.views_run();

    // Scoped scroll to 5000 (caches rows 0..64 from v1).
    assert!(workspace.set_list_window("feed", "items", ListWindow {
        start: 5000,
        len: 20,
    }));
    assert_eq!(workspace.views_run(), views_initial);
    assert_eq!(
        text_of(&column_list(&workspace, "feed").1.rows[0]),
        "v1:5001"
    );

    // State update re-runs view() once and clears the old v1 row cache.
    workspace.send("feed", "feed", Data::from("bump"));
    assert_eq!(workspace.views_run(), views_initial + 1);
    let (header, bumped) = column_list(&workspace, "feed");
    assert_eq!(header, "v2");
    assert_eq!(bumped.start, 5000);
    assert_eq!(text_of(&bumped.rows[0]), "v2:5001");

    // Scrolling back to 0..20 must show v2 (not stale v1 cache) without re-running view().
    let views_after_bump = workspace.views_run();
    assert!(workspace.set_list_window("feed", "items", ListWindow { start: 0, len: 20 }));
    assert_eq!(workspace.views_run(), views_after_bump);
    assert_eq!(text_of(&column_list(&workspace, "feed").1.rows[0]), "v2:1");

    // Reloading the mod replaces retained closures cleanly and keeps future scrolls scoped.
    let v3 = v1.replace("{state.tag}:{i}", "v3:{i}");
    write(dir.path(), "mods/feed/main.luau", &v3);
    workspace.reload();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    assert_eq!(text_of(&column_list(&workspace, "feed").1.rows[0]), "v3:1");
    let views_after_reload = workspace.views_run();
    assert!(workspace.set_list_window("feed", "items", ListWindow {
        start: 10_000,
        len: 10,
    }));
    assert_eq!(workspace.views_run(), views_after_reload);
    assert_eq!(
        text_of(&column_list(&workspace, "feed").1.rows[0]),
        "v3:10001"
    );
}

#[test]
fn variable_height_list_refreshes_rows_without_rerunning_view_or_row_height() {
    let source = r#"
local height_calls = 0
return mod {
  view = function()
    return ui.column {
      ui.text("var"),
      ui.list {
        id = "var",
        count = 1000,
        row_height = function(i)
          height_calls += 1
          return 20 + (i % 3) * 10
        end,
        row = function(i) return ui.text(`{i}@{height_calls}`) end,
      },
    }
  end,
}
"#;
    let dir = app(&[("varlist", source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    let (_, first) = column_list(&workspace, "varlist");
    assert!(matches!(first.row_height, RowHeights::Each(_)));
    assert_eq!(text_of(&first.rows[0]), "1@1000");

    let views_before = workspace.views_run();
    assert!(workspace.set_list_window("varlist", "var", ListWindow {
        start: 500,
        len: 20,
    }));
    assert_eq!(workspace.views_run(), views_before);
    let (_, scrolled) = column_list(&workspace, "varlist");
    // height_calls stayed at 1000: row_height was not re-evaluated on scroll.
    assert_eq!(text_of(&scrolled.rows[0]), "501@1000");
}

#[test]
fn scoped_list_row_reads_new_app_key_and_subscribes_for_invalidation() {
    let source = r#"
return mod {
  view = function(_, app)
    return ui.column {
      ui.text("static"),
      ui.list {
        id = "app_rows",
        count = 500,
        row_height = 20,
        row = function(i)
          if i > 100 then
            return ui.text(`{i}:{app.detail or "none"}`)
          end
          return ui.text(`{i}:plain`)
        end,
      },
    }
  end,
}
"#;
    let dir = app(&[("reader", source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    let views_before = workspace.views_run();

    // Publish `detail` while rows 1..64 haven't read `app.detail`.
    assert_eq!(workspace.set_host("detail", Data::from("live")), 0);
    assert_eq!(workspace.views_run(), views_before);

    // Scoped scroll to row 151 reads `app.detail` and sees the latest value.
    assert!(workspace.set_list_window("reader", "app_rows", ListWindow {
        start: 150,
        len: 10,
    }));
    assert_eq!(workspace.views_run(), views_before);
    assert_eq!(
        text_of(&column_list(&workspace, "reader").1.rows[0]),
        "151:live"
    );

    // Because the scoped row read `app.detail`, changing it now invalidates the mod.
    assert_eq!(workspace.set_host("detail", Data::from("updated")), 1);
    assert_eq!(
        text_of(&column_list(&workspace, "reader").1.rows[0]),
        "151:updated"
    );
}

#[test]
fn scoped_list_handles_row_diagnostics_runtime_errors_and_mounted_instances() {
    let source = r#"
return mod {
  view = function()
    return ui.column {
      ui.text("ok"),
      ui.list {
        id = "diag",
        count = 1000,
        row_height = 20,
        row = function(i)
          if i == 500 then
            return ui.row { padding = 8, ui.text("bad") }
          end
          if i == 700 then
            error("boom")
          end
          return ui.text(`row {i}`)
        end,
      },
    }
  end,
}
"#;
    let dir = app(&[("diag", source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    assert!(workspace.slot("diag").unwrap().broken().is_empty());
    let views_before = workspace.views_run();

    // Scoped scroll into broken row 500 surfaces its diagnostic and clears when leaving.
    assert!(workspace.set_list_window("diag", "diag", ListWindow {
        start: 495,
        len: 10,
    }));
    assert_eq!(workspace.views_run(), views_before);
    let broken = workspace.slot("diag").unwrap().broken();
    assert_eq!(broken.len(), 1);
    assert!(broken[0].to_string().contains("row[500]"), "{}", broken[0]);

    assert!(workspace.set_list_window("diag", "diag", ListWindow { start: 0, len: 10 }));
    assert_eq!(workspace.views_run(), views_before);
    assert!(workspace.slot("diag").unwrap().broken().is_empty());

    // Runtime error inside row(700) sets slot.error() without panicking.
    assert!(workspace.set_list_window("diag", "diag", ListWindow {
        start: 695,
        len: 10,
    }));
    let err = workspace.slot("diag").unwrap().error().unwrap().to_string();
    assert!(err.contains("boom"), "{err}");

    // Mounted instances inside scrolled-in rows start without re-running owner's view().
    let cell = r#"
return mod {
  view = function(_, _, props) return ui.text(`cell {props}`) end,
}
"#;
    let host = r#"
local owner_views = 0
return mod {
  view = function()
    owner_views += 1
    return ui.column {
      ui.text(`owner {owner_views}`),
      ui.list {
        id = "cells",
        count = 200,
        row_height = 20,
        row = function(i)
          if i == 150 then
            return ui.mount { mod = "cell", id = "c150", props = i }
          end
          return ui.text(`plain {i}`)
        end,
      },
    }
  end,
}
"#;
    let dir = app(&[("cell", cell), ("host", host)]);
    let mut workspace = Workspace::open(dir.path(), false);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    assert!(workspace.slot("cell#c150").is_none());
    assert!(workspace.set_list_window("host", "cells", ListWindow {
        start: 145,
        len: 10,
    }));
    assert_eq!(column_list(&workspace, "host").0, "owner 1");
    assert_eq!(instance_text(&workspace, "cell#c150"), "cell 150");
}
