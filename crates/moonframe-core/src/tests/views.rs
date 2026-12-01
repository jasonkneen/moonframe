use super::*;

#[test]
fn a_publish_redraws_only_the_views_that_read_it() {
    // Each view counts how often it ran, in its own state.
    let counting = |key: &str| {
        format!(
            r#"return mod {{
              init = function() return {{ runs = 0 }} end,
              update = function(state) end,
              view = function(state, app)
                state.runs += 1
                local seen = app.{key}
                return ui.text(`{{state.runs}} {{if seen then seen.n else "-"}}`)
              end,
            }}"#
        )
    };
    let dir = app(&[
        ("cpu", &counting("system")),
        ("files", &counting("projects")),
    ]);
    let mut workspace = Workspace::open(dir.path(), false);
    let text = |workspace: &Workspace, name: &str| match workspace.slot(name).unwrap().view() {
        Some(Node::Text(text)) => text.text.clone(),
        other => panic!("expected text, got {other:?}"),
    };
    let number = |n: f64| Data::Map([("n".to_owned(), Data::Number(n))].into());
    let before = text(&workspace, "files");

    workspace.set_host("system", number(1.0));
    workspace.set_host("system", number(2.0));
    assert!(
        text(&workspace, "cpu").ends_with(" 2"),
        "{}",
        text(&workspace, "cpu")
    );
    // `files` never read `app.system`, so it did not run again.
    assert_eq!(text(&workspace, "files"), before);

    workspace.set_host("projects", number(7.0));
    assert!(text(&workspace, "files").ends_with(" 7"));

    // A message redraws its mod only, with `app` as it was.
    let cpu = text(&workspace, "cpu");
    workspace.send("files", "files", Data::Nil);
    assert_eq!(text(&workspace, "cpu"), cpu);
    assert!(text(&workspace, "files").ends_with(" 7"));
}

fn text_of(node: &Node) -> &str {
    match node {
        Node::Text(text) => &text.text,
        other => panic!("not a text: {other:?}"),
    }
}

/// The text of the first child of mod `name`'s column.
fn first_text(workspace: &Workspace, name: &str) -> String {
    let Some(Node::Stack(column)) = workspace.slot(name).unwrap().view() else {
        panic!("{name} drew no column");
    };
    let Node::Text(text) = &column.children[0] else {
        panic!("no text");
    };
    text.text.clone()
}

#[test]
fn a_view_runs_again_only_when_what_it_read_changes() {
    // `calls` counts the view's runs; it lives as long as the mod's state.
    let source = r#"
local calls = 0
return mod {
  init = function() return { n = 0 } end,
  update = function(state, msg) state.n += 1 end,
  view = function(state, app)
    calls += 1
    local branch = app.git and app.git.branch or "-"
    return ui.column { ui.text(`{calls} {branch} {state.n}`) }
  end,
}"#;
    let dir = app(&[("watch", source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    let start = first_text(&workspace, "watch");
    assert!(start.ends_with(" - 0"), "{start}");
    let calls = |workspace: &Workspace| -> u32 {
        first_text(workspace, "watch")
            .split(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    let before = calls(&workspace);
    // A key it never read: the view keeps what it drew.
    workspace.set_host(
        "system",
        Data::Map([("cpu".to_owned(), Data::Number(0.5))].into()),
    );
    workspace.set_dark(true);
    assert_eq!(calls(&workspace), before);
    // A key it read, even one that was missing: it runs again.
    workspace.set_host(
        "git",
        Data::Map([("branch".to_owned(), Data::from("main"))].into()),
    );
    assert_eq!(calls(&workspace), before + 1);
    assert!(first_text(&workspace, "watch").ends_with(" main 0"));
    // The same value again changes nothing.
    workspace.set_host(
        "git",
        Data::Map([("branch".to_owned(), Data::from("main"))].into()),
    );
    assert_eq!(calls(&workspace), before + 1);
    // A message to it: its state may have changed.
    workspace.send("watch", "watch", Data::from("bump"));
    assert_eq!(calls(&workspace), before + 2);
    assert!(first_text(&workspace, "watch").ends_with(" main 1"));
    // A reload runs the new source, which starts counting again.
    workspace.reload();
    assert_eq!(calls(&workspace), 1);
}

#[test]
fn a_view_that_goes_through_all_of_app_runs_on_any_change() {
    let source = r#"
local calls = 0
return mod {
  view = function(state, app)
    calls += 1
    local keys = 0
    for _ in app do keys += 1 end
    return ui.column { ui.text(`{calls} {keys}`) }
  end,
}"#;
    let dir = app(&[("all", source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    let before = first_text(&workspace, "all");
    workspace.set_host(
        "system",
        Data::Map([("cpu".to_owned(), Data::Number(0.5))].into()),
    );
    let after = first_text(&workspace, "all");
    assert_ne!(before, after);
    // It saw the new key among the rest.
    let count = |text: &str| -> usize { text.split(' ').nth(1).unwrap().parse().unwrap() };
    assert_eq!(count(&after), count(&before) + 1);
}

#[test]
fn a_list_builds_only_the_rows_it_is_asked_for() {
    let source = r#"
return mod {
  view = function()
    return ui.column {
      ui.list { id = "rows", count = 100000, row_height = 20,
        row = function(i) return ui.text(`row {i}`) end },
    }
  end,
}"#;
    let dir = app(&[("long", source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let list = |workspace: &Workspace| -> crate::List {
        let Some(Node::Stack(column)) = workspace.slot("long").unwrap().view() else {
            panic!("no column");
        };
        let Node::List(list) = &column.children[0] else {
            panic!("no list");
        };
        list.clone()
    };
    let first = list(&workspace);
    assert_eq!(
        (first.count, &first.row_height, first.start),
        (100_000, &crate::RowHeights::Same(20.0), 0)
    );
    assert_eq!(first.rows.len(), crate::ListWindow::FIRST.len);
    assert_eq!(text_of(&first.rows[0]), "row 1");
    let window = crate::ListWindow {
        start: 5000,
        len: 30,
    };
    assert!(workspace.set_list_window("long", "rows", window));
    assert!(!workspace.set_list_window("long", "rows", window));
    let scrolled = list(&workspace);
    assert_eq!((scrolled.start, scrolled.rows.len()), (5000, 30));
    assert_eq!(text_of(&scrolled.rows[0]), "row 5001");
    // Past the end, it stops at the last row.
    workspace.set_list_window("long", "rows", crate::ListWindow {
        start: 99_990,
        len: 30,
    });
    assert_eq!(list(&workspace).rows.len(), 10);
}

#[test]
fn a_list_keeps_its_range_and_sends_it_where_to_says() {
    let range = |list: &str| {
        let source = format!("return mod {{ view = function() return {list} end }}");
        let Node::List(list) = view_of(&source).unwrap() else {
            panic!("expected a list");
        };
        list.range
    };
    let row = "row_height = 20, row = function() return 'x' end";
    assert_eq!(range(&format!("ui.list {{ count = 3, {row} }}")), None);
    let Some(Action::Send { to: None, msg }) =
        range(&format!("ui.list {{ count = 3, range = 'rows', {row} }}"))
    else {
        panic!("range kept");
    };
    assert_eq!(msg, Data::String("rows".into()));
    assert!(matches!(
        range(&format!("ui.list {{ count = 3, range = {{ people = true }}, to = 'feed', {row} }}")),
        Some(Action::Send { to: Some(to), .. }) if to == "feed"
    ));
}

#[test]
fn a_list_row_draws_its_marked_text() {
    let source = r#"
local titles = { "Acme notes", "Weekly acme sync" }
return mod {
  view = function()
    return ui.list { count = #titles, row_height = 20, row = function(i)
      local title = titles[i]
      return ui.text { title, marks = { { string.find(title:lower(), "acme", 1, true) } } }
    end }
  end,
}"#;
    let Node::List(list) = view_of(source).unwrap() else {
        panic!("expected a list");
    };
    let marked: Vec<&str> = list
        .rows
        .iter()
        .map(|row| match row {
            Node::Text(text) => &text.text[text.marks[0].clone()],
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(marked, ["Acme", "acme"]);
}

#[test]
fn a_list_row_can_have_its_own_height() {
    let source = r#"
local chats = { "one", "two\nsecond line", "three" }
return mod {
  view = function()
    return ui.column {
      ui.list { count = #chats, row = function(i) return ui.text(chats[i]) end,
        row_height = function(i) return if chats[i]:find("\n") then 60 else 44 end },
    }
  end,
}"#;
    let dir = app(&[("chats", source)]);
    let workspace = Workspace::open(dir.path(), false);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let Some(Node::Stack(column)) = workspace.slot("chats").unwrap().view() else {
        panic!("no column");
    };
    let Node::List(list) = &column.children[0] else {
        panic!("no list");
    };
    let heights = &list.row_height;
    assert_eq!(
        (heights.height(0), heights.height(1), heights.top(2)),
        (44.0, 60.0, 104.0)
    );
    assert_eq!(heights.total(list.count), 148.0);
}

#[test]
fn lists_are_checked() {
    for (list, expected) in [
        (
            "ui.list { count = 3, row_height = 20, row = function(i) return 'x' end }, ui.list { count = 1, row_height = 20, row = function() return 'y' end }",
            "two lists with the id `list`",
        ),
        (
            "ui.list { count = -1, row_height = 20, row = function() end }",
            "expected 0 to",
        ),
        (
            "ui.list { count = 3, row = function() return 'x' end }",
            "row_height: missing",
        ),
        ("ui.list { count = 3, row_height = 20 }", "row: missing"),
        (
            "ui.list { count = 3, row_height = 20, to = 'feed', row = function() return 'x' end }",
            "`to` goes with a `range`",
        ),
        (
            "ui.list { count = 3, row_height = function(i) return 0 end, row = function() return 'x' end }",
            "row_height[1]",
        ),
        (
            "ui.list { count = 200000, row_height = function(i) return 20 end, row = function() return 'x' end }",
            "a function only for up to",
        ),
        (
            "ui.list { count = 3, row_height = 20, row = function(i) error('no row ' .. i) end }",
            "no row 1",
        ),
    ] {
        let source =
            format!("return mod {{ view = function() return ui.column {{ {list} }} end }}");
        let dir = app(&[("bad", &source)]);
        let workspace = Workspace::open(dir.path(), false);
        let slot = workspace.slot("bad").unwrap();
        let problem = slot
            .error()
            .map(ToString::to_string)
            .or_else(|| slot.broken().first().map(ToString::to_string))
            .unwrap_or_default();
        assert!(problem.contains(expected), "{list}: {problem}");
    }
}

#[test]
fn memo_keeps_what_it_built_while_its_dependencies_stay_the_same() {
    let source = r#"
local builds = 0
return mod {
  init = function() return { a = 1, b = 1 } end,
  update = function(state, msg) state[msg] += 1 end,
  view = function(state)
    local part = ui.memo("part", { state.a }, function()
      builds += 1
      return ui.text(`a {state.a}`)
    end)
    return ui.column { part, ui.text(`{builds}`) }
  end,
}"#;
    let dir = app(&[("memo", source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    let shown = |workspace: &Workspace| -> (String, String) {
        let Some(Node::Stack(column)) = workspace.slot("memo").unwrap().view() else {
            panic!("no column");
        };
        let text = |node: &Node| match node {
            Node::Text(text) => text.text.clone(),
            other => panic!("{other:?}"),
        };
        (text(&column.children[0]), text(&column.children[1]))
    };
    assert_eq!(shown(&workspace), ("a 1".to_owned(), "1".to_owned()));
    workspace.send("memo", "memo", Data::from("b"));
    assert_eq!(shown(&workspace), ("a 1".to_owned(), "1".to_owned()));
    workspace.send("memo", "memo", Data::from("a"));
    assert_eq!(shown(&workspace), ("a 2".to_owned(), "2".to_owned()));
}

#[test]
fn a_lazy_pane_starts_what_it_mounts_when_it_shows_and_keeps_it_hidden() {
    let host = r#"
return mod {
  init = function() return { open = false } end,
  update = function(state) state.open = not state.open end,
  view = function(state)
    return ui.hsplit {
      ui.pane { ui.text "main" },
      ui.pane { lazy = true, visible = state.open, ui.mount { "counter", id = "side" } },
    }
  end,
}"#;
    let dir = app(&[("host", host), ("counter", COUNTER)]);
    let mut workspace = Workspace::open(dir.path(), false);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    assert!(
        workspace.slot("counter#side").is_none(),
        "started before it showed"
    );
    workspace.send("host", "host", Data::from("toggle"));
    assert!(
        workspace.slot("counter#side").is_some(),
        "not started when shown"
    );
    // Its state moves on while it shows...
    workspace.send("host", "counter#side", Data::from("add"));
    workspace.send("host", "host", Data::from("toggle"));
    // ...and it sleeps, kept, once hidden.
    let slot = workspace.slot("counter#side").expect("dropped when hidden");
    let Some(Node::Panel(panel)) = slot.view() else {
        panic!("no panel");
    };
    assert_eq!(text_of(&panel.children[0]), "count 1");
}

#[test]
fn large_list_in_app_converts_only_visible_rows_and_skips_unchanged_slices() {
    use std::time::{Duration, Instant};

    let viewer = r#"
local calls = 0
return mod {
  view = function(_, app)
    calls += 1
    local rows = app.big
    if not rows then
      return ui.column { ui.text(`{calls} empty`) }
    end
    return ui.column {
      ui.text(`{calls} {#rows}`),
      ui.list {
        id = "rows",
        count = #rows,
        row_height = 24,
        row = function(i)
          local r = rows[i]
          return ui.text(`{r.id}: {r.subject} <{r.sender}>`)
        end,
      },
    }
  end,
}"#;
    let bystander = r#"
return mod {
  init = function() return { n = 0 } end,
  update = function(state) state.n += 1 end,
  view = function(state, app)
    return ui.text(`{state.n} {tostring(app.other)}`)
  end,
}"#;
    let scanner = r#"
return mod {
  view = function(_, app)
    local keys = 0
    for _ in app do keys += 1 end
    return ui.text(`keys:{keys}`)
  end,
}"#;
    let dir = app(&[
        ("viewer", viewer),
        ("bystander", bystander),
        ("scanner", scanner),
    ]);
    let mut workspace = Workspace::open(dir.path(), false);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );

    // Build a 50,000-row list of maps (mimicking a large inbox).
    let rows: Vec<Data> = (1..=50_000_i64)
        .map(|i| {
            Data::map([
                ("id", Data::Integer(i)),
                ("subject", Data::from(format!("Message subject #{i}"))),
                ("sender", Data::from(format!("user{i}@example.com"))),
                ("unread", Data::Bool(i % 3 == 0)),
            ])
        })
        .collect();

    // Limit the list window to 20 visible rows before publishing the 50k list.
    workspace.set_list_window("viewer", "rows", crate::ListWindow { start: 0, len: 20 });

    let start_publish = Instant::now();
    workspace.set_host("big", Data::List(rows));
    let publish_elapsed = start_publish.elapsed();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    assert!(
        publish_elapsed < Duration::from_millis(50),
        "initial 50k-row publish+render took {publish_elapsed:?} (expected < 50ms)"
    );

    let list_of = |workspace: &Workspace| -> crate::List {
        let Some(Node::Stack(column)) = workspace.slot("viewer").unwrap().view() else {
            panic!("viewer drew no column");
        };
        let Node::List(list) = &column.children[1] else {
            panic!("no list");
        };
        list.clone()
    };

    let initial = list_of(&workspace);
    assert_eq!(
        (initial.count, initial.start, initial.rows.len()),
        (50_000, 0, 20)
    );
    assert_eq!(
        text_of(&initial.rows[0]),
        "1: Message subject #1 <user1@example.com>"
    );
    assert_eq!(
        text_of(&initial.rows[19]),
        "20: Message subject #20 <user20@example.com>"
    );

    // Scrolling to row 40,000 reads only those 20 rows out of the 50,000-row proxy.
    let start_scroll = Instant::now();
    assert!(
        workspace.set_list_window("viewer", "rows", crate::ListWindow {
            start: 40_000,
            len: 20,
        },)
    );
    let scroll_elapsed = start_scroll.elapsed();
    assert!(
        scroll_elapsed < Duration::from_millis(50),
        "scrolling 50k-row list took {scroll_elapsed:?} (expected < 50ms)"
    );
    let scrolled = list_of(&workspace);
    assert_eq!((scrolled.start, scrolled.rows.len()), (40_000, 20));
    assert_eq!(
        text_of(&scrolled.rows[0]),
        "40001: Message subject #40001 <user40001@example.com>"
    );

    // Unrelated renders must neither re-run `viewer` nor deep-clone/compare `app.big`.
    let before_header = first_text(&workspace, "viewer");
    let start_unrelated = Instant::now();
    for i in 0..20 {
        workspace.set_host("other", Data::Integer(i));
        workspace.send("bystander", "bystander", Data::Nil);
    }
    let unrelated_elapsed = start_unrelated.elapsed();
    assert_eq!(first_text(&workspace, "viewer"), before_header);
    assert!(
        unrelated_elapsed < Duration::from_millis(100),
        "40 unrelated renders with 50k unchanged slice took {unrelated_elapsed:?}"
    );
}

#[test]
fn proxied_app_data_supports_iteration_clone_and_read_only_protection_in_views() {
    let reader = r#"
return mod {
  view = function(_, app)
    local items = app.items
    if not items then return ui.text("none") end
    local gen_sum = 0
    for i, v in items do
      if i > 5 then break end
      gen_sum += v
    end
    local ip_sum = 0
    for i, v in ipairs(items) do
      if i > 5 then break end
      ip_sum += v
    end
    local pa_sum = 0
    for i, v in pairs(items) do
      if i > 5 then break end
      pa_sum += v
    end
    local cloned = table.clone(items)
    cloned[1] = 999
    local mutated, err = pcall(function() items[1] = 0 end)
    return ui.text(`{#items} {gen_sum} {ip_sum} {pa_sum} {cloned[1]} {items[1]} {mutated} {tostring(err)}`)
  end,
}"#;
    let dir = app(&[("reader", reader)]);
    let mut workspace = Workspace::open(dir.path(), false);
    let items: Vec<Data> = (1..=200).map(Data::Integer).collect();
    workspace.set_host("items", Data::List(items));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let text = text_of(workspace.slot("reader").unwrap().view().unwrap());
    assert!(
        text.starts_with("200 15 15 15 999 1 false "),
        "unexpected output: {text}"
    );
    assert!(
        text.contains("read-only"),
        "expected read-only error in: {text}"
    );
}

#[test]
fn growing_app_collections_work_transparently_in_view_readers() {
    let source = r#"
return mod {
  view = function(_, app)
    if not app.history then return ui.text("loading") end
    return ui.column {
      ui.input {
        id = "prompt",
        history = app.history,
        keys = app.input_keys,
      },
      ui.markdown {
        text = "see [home](https://example.com)",
        tooltips = app.tooltips,
      },
      ui.row {
        class = app.classes,
        style = app.row_style,
        keys = app.row_keys,
        scroll_to = app.scroll_to,
        ui.button { label = "Send", msg = app.payload },
      },
      ui.list {
        id = "items",
        count = 3,
        row_height = 20,
        scroll_to = app.list_scroll_to,
        row = function(i) return ui.text(`row {i}`) end,
      },
      ui.document {
        html = "<p>hello</p>",
        scroll_to = app.doc_scroll_to,
      },
      ui.revision_timeline {
        entries = app.revisions,
      },
      ui.map {
        center = app.center,
        pins = app.pins,
      },
      ui.text(ui.t("greeting", app.word_args)),
    }
  end,
}"#;
    let dir = app(&[("app", source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );

    let publish_all = |workspace: &mut Workspace, count: usize| {
        let history: Vec<Data> = (1..=count)
            .map(|i| Data::from(format!("cmd {i}")))
            .collect();
        let tooltips = Data::Map(
            (1..=count)
                .map(|i| {
                    (
                        format!("https://example.com/{i}"),
                        Data::from(format!("tip {i}")),
                    )
                })
                .collect(),
        );
        let payload = Data::List((1..=count as i64).map(Data::Integer).collect());
        let revisions: Vec<Data> = (1..=count)
            .map(|i| {
                Data::map([
                    ("id", Data::from(format!("r{i}"))),
                    ("label", Data::from(format!("Rev {i}"))),
                ])
            })
            .collect();
        let pins: Vec<Data> = (1..=count)
            .map(|i| {
                Data::map([
                    ("lat", Data::Number(37.0 + (i as f64) * 0.001)),
                    ("lon", Data::Number(-122.0)),
                ])
            })
            .collect();
        // Put 70 nil padding keys on small maps when count > 64 so they become DataProxy too.
        let with_optional_proxy = |mut map: std::collections::BTreeMap<String, Data>| {
            if count > 64 {
                for i in 0..70 {
                    map.insert(format!("_nil_{i:02}"), Data::Nil);
                }
            }
            Data::Map(map)
        };
        let input_keys = with_optional_proxy(
            [("up".to_owned(), Data::from("prev"))]
                .into_iter()
                .collect(),
        );
        let row_keys = with_optional_proxy(
            [("cmd-k".to_owned(), Data::from("palette"))]
                .into_iter()
                .collect(),
        );
        let row_style = with_optional_proxy(
            [
                (
                    "padding".to_owned(),
                    Data::map([("x", Data::Integer(8)), ("y", Data::Integer(4))]),
                ),
                (
                    "radius".to_owned(),
                    Data::List(vec![Data::Integer(4), Data::Integer(8)]),
                ),
            ]
            .into_iter()
            .collect(),
        );
        let scroll_to = with_optional_proxy(
            [
                ("y".to_owned(), Data::Integer(120)),
                ("seq".to_owned(), Data::Integer(1)),
            ]
            .into_iter()
            .collect(),
        );
        let list_scroll_to = with_optional_proxy(
            [
                ("row".to_owned(), Data::Integer(2)),
                ("seq".to_owned(), Data::Integer(1)),
            ]
            .into_iter()
            .collect(),
        );
        let doc_scroll_to = with_optional_proxy(
            [
                ("y".to_owned(), Data::Integer(240)),
                ("seq".to_owned(), Data::Integer(1)),
            ]
            .into_iter()
            .collect(),
        );
        let word_args = with_optional_proxy(
            [
                ("name".to_owned(), Data::from("Ada")),
                ("count".to_owned(), Data::Integer(2)),
            ]
            .into_iter()
            .collect(),
        );
        let classes = Data::List(
            (1..=count.min(100))
                .map(|i| Data::from(format!("c-{i}")))
                .collect(),
        );
        let center = Data::List(vec![Data::Number(37.79), Data::Number(-122.40)]);

        workspace.set_host("history", Data::List(history));
        workspace.set_host("input_keys", input_keys);
        workspace.set_host("tooltips", tooltips);
        workspace.set_host("classes", classes);
        workspace.set_host("row_style", row_style);
        workspace.set_host("row_keys", row_keys);
        workspace.set_host("scroll_to", scroll_to);
        workspace.set_host("list_scroll_to", list_scroll_to);
        workspace.set_host("doc_scroll_to", doc_scroll_to);
        workspace.set_host("payload", payload);
        workspace.set_host("revisions", Data::List(revisions));
        workspace.set_host("center", center);
        workspace.set_host("pins", Data::List(pins));
        workspace.set_host("word_args", word_args);
    };

    // Under EAGER_BUDGET (<= 64): plain Lua tables.
    publish_all(&mut workspace, 10);
    assert!(
        workspace.problems().is_empty(),
        "<=64 problems: {:?}",
        workspace.problems()
    );
    let Some(Node::Stack(small_col)) = workspace.slot("app").unwrap().view() else {
        panic!("expected column");
    };
    let Node::Input(small_input) = &small_col.children[0] else {
        panic!("expected input");
    };
    assert_eq!(small_input.history.len(), 10);

    // Above EAGER_BUDGET (> 64): every collection is a DataProxy userdata and must read seamlessly.
    publish_all(&mut workspace, 80);
    assert!(
        workspace.problems().is_empty(),
        ">64 problems: {:?}",
        workspace.problems()
    );
    let Some(Node::Stack(big_col)) = workspace.slot("app").unwrap().view() else {
        panic!("expected column");
    };
    let Node::Input(big_input) = &big_col.children[0] else {
        panic!("expected input");
    };
    assert_eq!(big_input.history.len(), 80);
    assert_eq!(big_input.history[0], "cmd 1");
    assert_eq!(big_input.history[79], "cmd 80");
    assert_eq!(big_input.keys.len(), 1);

    let Node::Markdown(md) = &big_col.children[1] else {
        panic!("expected markdown");
    };
    assert_eq!(md.tooltips.len(), 80);

    let Node::Stack(row) = &big_col.children[2] else {
        panic!("expected row");
    };
    assert_eq!(row.look.class.len(), 80);
    assert!(row.scroll_to.is_some());
    assert_eq!(row.keys.0.len(), 1);

    let Node::RevisionTimeline(timeline) = &big_col.children[5] else {
        panic!("expected timeline");
    };
    assert_eq!(timeline.entries.len(), 80);

    let Node::Map(map) = &big_col.children[6] else {
        panic!("expected map");
    };
    assert_eq!(map.pins.len(), 80);
}

#[test]
fn prelude_helpers_and_ui_memo_accept_proxied_app_collections() {
    let source = r#"
local builds = 0
return mod {
  init = function() return { tick = 0 } end,
  update = function(state) state.tick += 1 end,
  view = function(state, app)
    local items = app.large_list
    if type(items) ~= "table" or typeof(items) ~= "table" then
      return ui.text("bad-type")
    end
    local memoized = ui.memo("k", items, function()
      builds += 1
      local a, b = table.unpack(items, 1, 2)
      local c = unpack(items, #items, #items)
      local moved = {}
      table.move(items, 1, 2, 1, moved)
      return ui.text(`b={builds} n={rawlen(items)} {a},{b},{c} m={moved[1]},{moved[2]} rg={rawget(items, 3)}`)
    end)
    return ui.column {
      memoized,
      ui.text(`tick={state.tick}`),
      ui.text(app.text_props),
      ui.diagram(app.diagram_props),
    }
  end,
}"#;
    let dir = app(&[("memo_proxy", source)]);
    let mut workspace = Workspace::open(dir.path(), false);

    let make_padded_map = |pairs: &[(&str, Data)], pad: bool| {
        let mut map: std::collections::BTreeMap<String, Data> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect();
        if pad {
            for i in 0..70 {
                map.insert(format!("_nil_{i:02}"), Data::Nil);
            }
        }
        Data::Map(map)
    };

    // Start at 64 entries (plain table), then grow to 80 entries (DataProxy).
    for (count, pad, expected_builds) in [(64_i64, false, 1), (80_i64, true, 2)] {
        workspace.set_host(
            "text_props",
            make_padded_map(&[("text", Data::from("proxied-text"))], pad),
        );
        workspace.set_host(
            "diagram_props",
            make_padded_map(&[("id", Data::from("d1"))], pad),
        );
        workspace.set_host(
            "large_list",
            Data::List((1..=count).map(Data::Integer).collect()),
        );
        assert!(
            workspace.problems().is_empty(),
            "count={count} problems: {:?}",
            workspace.problems()
        );
        assert_eq!(
            first_text(&workspace, "memo_proxy"),
            format!("b={expected_builds} n={count} 1,2,{count} m=1,2 rg=3")
        );
    }

    // An unrelated state update re-runs `view`, hits `ui.memo`'s cache on the
    // 80-item DataProxy, and does NOT increment `builds`.
    workspace.send("memo_proxy", "memo_proxy", Data::from("bump"));
    assert!(
        workspace.problems().is_empty(),
        "after bump problems: {:?}",
        workspace.problems()
    );
    assert_eq!(
        first_text(&workspace, "memo_proxy"),
        "b=2 n=80 1,2,80 m=1,2 rg=3"
    );

    // Changing an element of the >64 DataProxy invalidates `ui.memo` and rebuilds.
    let mut updated: Vec<Data> = (1..=80_i64).map(Data::Integer).collect();
    updated[79] = Data::Integer(999);
    workspace.set_host("large_list", Data::List(updated));
    assert!(
        workspace.problems().is_empty(),
        "after update problems: {:?}",
        workspace.problems()
    );
    assert_eq!(
        first_text(&workspace, "memo_proxy"),
        "b=3 n=80 1,2,999 m=1,2 rg=3"
    );
}

#[test]
fn child_element_readers_accept_proxied_app_tables_and_lists() {
    let source = r#"
return mod {
  view = function(_, app)
    return ui.column {
      ui.column(app.items),
      app.text_el,
      ui.hsplit { app.pane_el },
      ui.column { scroll = true, app.stack_no_shrink, app.stack_keep_shrink },
    }
  end,
}"#;
    let dir = app(&[("proxy_children", source)]);
    let mut workspace = Workspace::open(dir.path(), false);

    let padded = |pairs: &[(&str, Data)]| {
        let mut map: std::collections::BTreeMap<String, Data> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect();
        for i in 0..70 {
            map.insert(format!("_nil_{i:02}"), Data::Nil);
        }
        Data::Map(map)
    };

    workspace.set_host(
        "items",
        Data::List((1..=70).map(|i| Data::from(format!("row {i}"))).collect()),
    );
    workspace.set_host(
        "text_el",
        padded(&[("type", Data::from("text")), ("text", Data::from("hi"))]),
    );
    workspace.set_host(
        "pane_el",
        padded(&[("type", Data::from("pane")), ("size", Data::Integer(180))]),
    );
    workspace.set_host("stack_no_shrink", padded(&[("type", Data::from("column"))]));
    workspace.set_host(
        "stack_keep_shrink",
        padded(&[("type", Data::from("column")), ("shrink", Data::Bool(true))]),
    );

    assert!(
        workspace.problems().is_empty(),
        "problems: {:?}",
        workspace.problems()
    );
    let Some(Node::Stack(root)) = workspace.slot("proxy_children").unwrap().view() else {
        panic!("expected root column");
    };
    let Node::Stack(items_col) = &root.children[0] else {
        panic!("expected items column");
    };
    assert_eq!(items_col.children.len(), 70);
    assert!(
        items_col
            .children
            .iter()
            .enumerate()
            .all(|(i, n)| matches!(n, Node::Text(t) if t.text == format!("row {}", i + 1)))
    );

    let Node::Text(text) = &root.children[1] else {
        panic!("expected proxied text element");
    };
    assert_eq!(text.text, "hi");

    let Node::Split(split) = &root.children[2] else {
        panic!("expected hsplit");
    };
    assert_eq!(split.panes.len(), 1);
    assert_eq!(split.panes[0].size, Some(180.0));

    let Node::Stack(scrolled) = &root.children[3] else {
        panic!("expected scrolled column");
    };
    let Node::Stack(no_shrink) = &scrolled.children[0] else {
        panic!("expected proxied stack without shrink");
    };
    assert!(!no_shrink.frame.shrink);
    let Node::Stack(keep_shrink) = &scrolled.children[1] else {
        panic!("expected proxied stack with shrink = true");
    };
    assert!(keep_shrink.frame.shrink);
}
