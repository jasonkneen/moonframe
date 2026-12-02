//! Scoped `ui.list` row evaluation on scroll: `set_list_window` evaluates only
//! newly entering rows without re-running the owner's `view(state, app)`.

use {
    super::*,
    crate::{List, ListWindow, RowHeights},
    std::collections::BTreeMap,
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

#[test]
fn two_lists_share_live_node_budget_across_scoped_and_cached_updates() {
    // Part A: both lists start heavy (~4,480 nodes each, ~8,963 total). Shrinking A
    // frees its node budget so B can grow to ~7,000 nodes without hitting the 10,000
    // limit, and restoring A from its row cache must still trip the 10,000-node limit.
    let shrink_then_grow = r#"
local function make_row(i)
  if i <= 100 then
    local cells = {}
    for c = 1, 69 do
      cells[c] = ui.text(`{i}:{c}`)
    end
    return ui.row(cells)
  end
  return ui.text(`light {i}`)
end
return mod {
  view = function()
    return ui.column {
      ui.list { id = "a", count = 300, row_height = 20, row = make_row },
      ui.list { id = "b", count = 300, row_height = 20, row = make_row },
    }
  end,
}
"#;
    let dir = app(&[("budget", shrink_then_grow)]);
    let mut workspace = Workspace::open(dir.path(), false);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let views_before = workspace.views_run();

    // Shrink A to 64 light rows (64 nodes); A's heavy rows 0..64 move to A's cache.
    assert!(workspace.set_list_window("budget", "a", ListWindow {
        start: 100,
        len: 64,
    }));
    assert_eq!(workspace.views_run(), views_before);
    assert!(workspace.slot("budget").unwrap().error().is_none());

    // Grow B to 100 heavy rows (~7,000 nodes). Live total is ~7,067 <= 10,000, so
    // this succeeds instead of charging A's stale initial 4,480-node cost.
    assert!(workspace.set_list_window("budget", "b", ListWindow { start: 0, len: 100 }));
    assert_eq!(workspace.views_run(), views_before);
    assert!(workspace.slot("budget").unwrap().error().is_none());
    assert_eq!(workspace.list("budget", "b").unwrap().rows.len(), 100);

    // Scroll A back to 0..64 (cache-only hit, zero Lua evaluation): combined live
    // nodes would be ~11,483 > 10,000, so the scoped cache update must be rejected.
    assert!(workspace.set_list_window("budget", "a", ListWindow { start: 0, len: 64 }));
    assert_eq!(workspace.views_run(), views_before);
    let err = workspace
        .slot("budget")
        .unwrap()
        .error()
        .expect("cache-only update exceeding 10,000 nodes must fail")
        .to_string();
    assert!(err.contains("more than 10000 elements"), "{err}");
    assert_eq!(
        workspace.list("budget", "a").unwrap().start,
        100,
        "failed scoped update must leave previous rows intact"
    );

    // Part B: both lists start light (64 nodes each). Growing A to ~5,600 nodes then
    // growing B to ~5,600 newly evaluated nodes must fail the combined 10,000 limit.
    let grow_both = r#"
local function make_row(i)
  if i > 64 then
    local cells = {}
    for c = 1, 69 do
      cells[c] = ui.text(`{i}:{c}`)
    end
    return ui.row(cells)
  end
  return ui.text(`light {i}`)
end
return mod {
  view = function()
    return ui.column {
      ui.list { id = "a", count = 300, row_height = 20, row = make_row },
      ui.list { id = "b", count = 300, row_height = 20, row = make_row },
    }
  end,
}
"#;
    let dir = app(&[("grow", grow_both)]);
    let mut workspace = Workspace::open(dir.path(), false);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let views_before = workspace.views_run();

    assert!(workspace.set_list_window("grow", "a", ListWindow {
        start: 100,
        len: 80,
    }));
    assert_eq!(workspace.views_run(), views_before);
    assert!(workspace.slot("grow").unwrap().error().is_none());

    assert!(workspace.set_list_window("grow", "b", ListWindow {
        start: 100,
        len: 80,
    }));
    assert_eq!(workspace.views_run(), views_before);
    let err = workspace
        .slot("grow")
        .unwrap()
        .error()
        .expect("combined growth across two lists must trip 10,000-node limit")
        .to_string();
    assert!(err.contains("more than 10000 elements"), "{err}");
}

#[test]
fn shared_snapshot_updates_immediately_on_scoped_scroll_and_error() {
    let source = r#"
return mod {
  view = function(_, app)
    return ui.list {
      id = "rows",
      count = 500,
      row_height = 20,
      row = function(i)
        if i == 205 then
          return ui.row { padding = 8, ui.text("bad") }
        end
        if i == 305 then
          error("boom")
        end
        if i > 200 then
          return ui.text(`row {i}:{app.extra or "none"}`)
        end
        return ui.text(`row {i}`)
      end,
    }
  end,
}
"#;
    let dir = app(&[]);
    let external = tempfile::tempdir().unwrap();
    write(external.path(), "main.luau", source);
    let entries = crate::entries::Entries::default();
    entries
        .add_root(
            "user",
            external.path(),
            crate::entries::RootPolicy::default(),
        )
        .unwrap();
    entries.add_entry("user", "feed", external.path()).unwrap();

    let mut workspace = Workspace::open(entries.apply(dir.path().into()), false);
    workspace.share_views(entries.clone());
    let first = entries.snapshot_view("user:feed").unwrap();
    let first_rows = match first.tree.get("children") {
        Some(Data::List(rows)) => rows,
        other => panic!("expected list children in snapshot, got {other:?}"),
    };
    assert_eq!(first_rows[0].get("text"), Some(&Data::from("row 1")));
    assert!(first.diagnostics.is_empty());
    assert!(first.error.is_none());
    assert!(
        first
            .reads
            .as_ref()
            .is_some_and(|reads| !reads.iter().any(|k| k == "extra"))
    );

    let views_before = workspace.views_run();

    // Scoped scroll into rows 201..210 updates snapshot rows, reads, and diagnostics
    // immediately without re-running view().
    assert!(workspace.set_list_window("user:feed", "rows", ListWindow {
        start: 200,
        len: 10,
    }));
    assert_eq!(workspace.views_run(), views_before);
    let scrolled = entries.snapshot_view("user:feed").unwrap();
    assert!(scrolled.draws > first.draws);
    let scrolled_rows = match scrolled.tree.get("children") {
        Some(Data::List(rows)) => rows,
        other => panic!("expected list children in snapshot, got {other:?}"),
    };
    assert_eq!(
        scrolled_rows[0].get("text"),
        Some(&Data::from("row 201:none"))
    );
    assert!(
        scrolled
            .reads
            .as_ref()
            .is_some_and(|reads| reads.iter().any(|k| k == "extra")),
        "reads should include newly read `extra`: {:?}",
        scrolled.reads
    );
    assert_eq!(scrolled.diagnostics.len(), 1);
    assert!(
        scrolled.diagnostics[0].path.contains("row[205]"),
        "{:?}",
        scrolled.diagnostics[0]
    );
    assert!(scrolled.error.is_none());

    // Scoped scroll into a throwing row publishes the error snapshot immediately.
    assert!(workspace.set_list_window("user:feed", "rows", ListWindow {
        start: 300,
        len: 10,
    }));
    let errored = entries.snapshot_view("user:feed").unwrap();
    assert!(errored.draws > scrolled.draws);
    let err = errored
        .error
        .as_deref()
        .expect("snapshot must expose scoped row error");
    assert!(err.contains("boom"), "{err}");
}

#[test]
fn throwing_list_row_does_not_disable_sibling_list_capture() {
    let source = r#"
local view_runs = 0
return mod {
  view = function()
    view_runs += 1
    return ui.column {
      ui.text(`views {view_runs}`),
      ui.list {
        id = "broken",
        count = 10,
        row_height = 20,
        row = function(i)
          error(`bad row {i}`)
        end,
      },
      ui.list {
        id = "healthy",
        count = 500,
        row_height = 20,
        row = function(i)
          return ui.text(`ok {i}`)
        end,
      },
    }
  end,
}
"#;
    let dir = app(&[("siblings", source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    assert_eq!(workspace.slot("siblings").unwrap().broken().len(), 1);
    let initial = workspace.list("siblings", "healthy").unwrap();
    assert_eq!(initial.start, 0);
    assert_eq!(text_of(&initial.rows[0]), "ok 1");

    let views_before = workspace.views_run();
    assert!(
        workspace.set_list_window("siblings", "healthy", ListWindow {
            start: 200,
            len: 20,
        })
    );
    assert_eq!(
        workspace.views_run(),
        views_before,
        "healthy sibling list after a throwing list must still use scoped row evaluation"
    );
    let scrolled = workspace.list("siblings", "healthy").unwrap();
    assert_eq!((scrolled.start, scrolled.rows.len()), (200, 20));
    assert_eq!(text_of(&scrolled.rows[0]), "ok 201");
}

#[derive(Debug)]
struct CountingVirtualMail {
    len: usize,
    revision: u64,
    get_calls: std::sync::atomic::AtomicUsize,
    field_calls: std::sync::atomic::AtomicUsize,
    accessed: std::sync::Mutex<Vec<usize>>,
}

impl CountingVirtualMail {
    fn new(len: usize, revision: u64) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            len,
            revision,
            get_calls: std::sync::atomic::AtomicUsize::new(0),
            field_calls: std::sync::atomic::AtomicUsize::new(0),
            accessed: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn reset(&self) {
        self.get_calls.store(0, std::sync::atomic::Ordering::SeqCst);
        self.field_calls
            .store(0, std::sync::atomic::Ordering::SeqCst);
        self.accessed.lock().unwrap().clear();
    }

    fn get_calls(&self) -> usize {
        self.get_calls.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn field_calls(&self) -> usize {
        self.field_calls.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn accessed(&self) -> Vec<usize> {
        self.accessed.lock().unwrap().clone()
    }
}

impl crate::ListSource for CountingVirtualMail {
    fn len(&self) -> usize {
        self.len
    }

    fn revision(&self) -> u64 {
        self.revision
    }

    fn row_is_lazy(&self, _index: usize) -> bool {
        true
    }

    fn get(&self, index: usize) -> Option<Data> {
        self.get_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if index >= self.len {
            return None;
        }
        self.accessed.lock().unwrap().push(index);
        Some(Data::Map(BTreeMap::from([(
            "subject".to_owned(),
            Data::from(format!("Subject {}", index + 1)),
        )])))
    }

    fn field(&self, index: usize, key: &str) -> Option<Data> {
        self.field_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if index >= self.len {
            return None;
        }
        self.accessed.lock().unwrap().push(index);
        match key {
            "subject" => Some(Data::from(format!("Subject {}", index + 1))),
            _ => None,
        }
    }
}

#[test]
fn data_proxy_virtual_list_scrollbar_and_scoped_row_eval_work_together() {
    let source = CountingVirtualMail::new(100_000, 1);
    let mod_source = r#"
local view_runs = 0
return mod {
  view = function(_state, app)
    view_runs += 1
    if not app.mail then
      return ui.text("loading")
    end
    assert(type(app.mail) == "table", "DataProxy presents as table")
    local wrote, err = pcall(function() app.mail.meta_00 = 999 end)
    assert(
      not wrote and string.find(tostring(err), "read-only app data", 1, true),
      "expected DataProxy for >64-key app.mail"
    )
    assert(tostring(app.mail.rows) == "VirtualList(100000 rows)", "expected VirtualList")
    return ui.column {
      ui.text(`views {view_runs}`),
      ui.list {
        id = "messages",
        count = #app.mail.rows,
        row_height = 24,
        scrollbar = "always",
        row = function(i)
          local r = app.mail.rows[i]
          return ui.text { r.subject }
        end,
      },
    }
  end,
}
"#;
    let dir = app(&[("mail", mod_source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );

    // Pre-size the list window to 20 rows before publishing the 100k-row snapshot.
    workspace.set_list_window("mail", "messages", ListWindow { start: 0, len: 20 });

    // Build a >64-key host map so `app.mail` crosses `EAGER_BUDGET` and becomes a `DataProxy`,
    // containing a 100,000-row `Data::VirtualList(SharedList)` at `app.mail.rows`.
    let make_mail_snapshot = |src: &std::sync::Arc<CountingVirtualMail>| {
        let mut map = BTreeMap::new();
        for idx in 0..70 {
            map.insert(format!("meta_{idx:02}"), Data::Integer(idx));
        }
        map.insert(
            "rows".to_owned(),
            Data::VirtualList(crate::SharedList::new(src.clone())),
        );
        Data::Map(map)
    };

    workspace.set_host("mail", make_mail_snapshot(&source));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );

    // 1. Initial render with ListWindow { start: 0, len: 20 } only materializes 20 rows
    //    and preserves scrollbar = "always".
    let (header, initial) = column_list(&workspace, "mail");
    assert_eq!(initial.count, 100_000);
    assert_eq!(initial.row_height, RowHeights::Same(24.0));
    assert_eq!(initial.scrollbar, crate::ListScrollbar::Always);
    assert_eq!((initial.start, initial.rows.len()), (0, 20));
    assert_eq!(text_of(&initial.rows[0]), "Subject 1");
    assert_eq!(text_of(&initial.rows[19]), "Subject 20");
    assert_eq!(source.get_calls(), 0);
    assert_eq!(source.field_calls(), 20);
    assert_eq!(source.accessed(), (0..20).collect::<Vec<_>>());

    // 2. Scoped scroll to start: 50_000, len: 20 updates rows in place without re-running
    //    view(), without dropping scrollbar, and fetching only rows 50_000..50_020.
    source.reset();
    let views_before = workspace.views_run();
    assert!(workspace.set_list_window("mail", "messages", ListWindow {
        start: 50_000,
        len: 20,
    }));
    assert_eq!(
        workspace.views_run(),
        views_before,
        "scoped scroll must not re-run view()"
    );
    let (header_after, scrolled) = column_list(&workspace, "mail");
    assert_eq!(header_after, header);
    assert_eq!(scrolled.count, 100_000);
    assert_eq!(scrolled.row_height, RowHeights::Same(24.0));
    assert_eq!(scrolled.scrollbar, crate::ListScrollbar::Always);
    assert_eq!((scrolled.start, scrolled.rows.len()), (50_000, 20));
    assert_eq!(text_of(&scrolled.rows[0]), "Subject 50001");
    assert_eq!(text_of(&scrolled.rows[19]), "Subject 50020");
    assert_eq!(source.get_calls(), 0);
    assert_eq!(source.field_calls(), 20);
    assert_eq!(source.accessed(), (50_000..50_020).collect::<Vec<_>>());

    // 3. Overlapping scroll only fetches the 10 newly entering rows (50_020..50_030).
    source.reset();
    assert!(workspace.set_list_window("mail", "messages", ListWindow {
        start: 50_010,
        len: 20,
    }));
    assert_eq!(workspace.views_run(), views_before);
    let (_, overlap) = column_list(&workspace, "mail");
    assert_eq!(overlap.scrollbar, crate::ListScrollbar::Always);
    assert_eq!((overlap.start, overlap.rows.len()), (50_010, 20));
    assert_eq!(text_of(&overlap.rows[0]), "Subject 50011");
    assert_eq!(text_of(&overlap.rows[19]), "Subject 50030");
    assert_eq!(source.field_calls(), 10);
    assert_eq!(source.accessed(), (50_020..50_030).collect::<Vec<_>>());

    // 4. Scroll-back hits the bounded LRU row cache: 0 ListSource reads, 0 view() runs.
    source.reset();
    assert!(workspace.set_list_window("mail", "messages", ListWindow {
        start: 50_000,
        len: 20,
    }));
    assert_eq!(workspace.views_run(), views_before);
    assert_eq!(source.field_calls(), 0);
    assert!(source.accessed().is_empty());

    // 5. Replacing the snapshot re-runs view() cleanly and preserves the current window.
    let source_v2 = CountingVirtualMail::new(100_000, 2);
    let drawn = workspace.set_host("mail", make_mail_snapshot(&source_v2));
    assert_eq!(drawn, 1);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let (_, refreshed) = column_list(&workspace, "mail");
    assert_eq!(refreshed.scrollbar, crate::ListScrollbar::Always);
    assert_eq!((refreshed.start, refreshed.rows.len()), (50_000, 20));
    assert_eq!(source_v2.field_calls(), 20);
    assert_eq!(source_v2.accessed(), (50_000..50_020).collect::<Vec<_>>());
}

#[test]
fn scoped_outer_row_rebuild_preserves_nested_list_saved_window() {
    let source = r#"
local view_runs = 0
local row1_builds = 0
return mod {
  view = function()
    view_runs += 1
    return ui.column {
      ui.text(`views {view_runs}`),
      ui.list {
        id = "outer",
        count = 1000,
        row_height = 24,
        row = function(i)
          if i == 1 then
            row1_builds += 1
            return ui.column {
              ui.text(`outer 1 build {row1_builds}`),
              ui.list {
                id = "inner",
                count = 100,
                row_height = 24,
                row = function(j)
                  return ui.text(`inner {j}`)
                end,
              },
            }
          end
          return ui.text(`outer {i}`)
        end,
      },
    }
  end,
}
"#;
    let dir = app(&[("nested", source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );

    let extract_row1 = |ws: &Workspace| -> (String, List) {
        let (_, outer) = column_list(ws, "nested");
        assert_eq!(outer.start, 0);
        let Node::Stack(row1) = &outer.rows[0] else {
            panic!("expected column in outer row 1");
        };
        let label = text_of(&row1.children[0]).to_owned();
        let Node::List(inner) = &row1.children[1] else {
            panic!("expected nested inner list in outer row 1");
        };
        (label, inner.clone())
    };

    // Scroll the nested inner list to 40..50 so slot.lists saves that window.
    assert!(workspace.set_list_window("nested", "inner", ListWindow { start: 40, len: 10 }));
    let (label_before, inner_before) = extract_row1(&workspace);
    assert_eq!((inner_before.start, inner_before.rows.len()), (40, 10));
    assert_eq!(text_of(&inner_before.rows[0]), "inner 41");
    assert_eq!(text_of(&inner_before.rows[9]), "inner 50");

    // Scroll the outer list past ROW_CACHE_CAP (512) distinct evicted rows so
    // outer row 1 is evicted from the row cache without re-running view().
    let views_before = workspace.views_run();
    for step in 1..=20 {
        assert!(workspace.set_list_window("nested", "outer", ListWindow {
            start: step * 32,
            len: 32,
        }));
    }
    assert_eq!(workspace.views_run(), views_before);

    // Scroll back to outer row 1 via scoped row eval: row 1 must be rebuilt
    // from scratch (cache miss) and preserve the inner list's saved 40..50 window.
    assert!(workspace.set_list_window("nested", "outer", ListWindow { start: 0, len: 10 }));
    assert_eq!(
        workspace.views_run(),
        views_before,
        "returning to outer row 1 must stay scoped"
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );

    let (label_after, inner_after) = extract_row1(&workspace);
    assert_ne!(
        label_after, label_before,
        "outer row 1 must have been evicted and rebuilt via read_list_row"
    );
    assert_eq!(
        (inner_after.start, inner_after.rows.len()),
        (40, 10),
        "rebuilt nested list must restore its saved window instead of ListWindow::FIRST"
    );
    assert_eq!(text_of(&inner_after.rows[0]), "inner 41");
    assert_eq!(text_of(&inner_after.rows[9]), "inner 50");
}
