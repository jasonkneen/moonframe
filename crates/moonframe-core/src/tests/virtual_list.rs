use {
    super::*,
    crate::{ListSource, ListWindow, SharedList},
    std::sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

/// A 100,000-row virtual source implementing fast `field()` lookup and counting
/// every `get()` and `field()` access.
#[derive(Debug)]
struct CountingMailSource {
    len: usize,
    revision: u64,
    get_calls: AtomicUsize,
    field_calls: AtomicUsize,
    accessed: Mutex<Vec<usize>>,
}

impl CountingMailSource {
    fn new(len: usize, revision: u64) -> Arc<Self> {
        Arc::new(Self {
            len,
            revision,
            get_calls: AtomicUsize::new(0),
            field_calls: AtomicUsize::new(0),
            accessed: Mutex::new(Vec::new()),
        })
    }

    fn reset(&self) {
        self.get_calls.store(0, Ordering::SeqCst);
        self.field_calls.store(0, Ordering::SeqCst);
        self.accessed.lock().unwrap().clear();
    }

    fn get_calls(&self) -> usize {
        self.get_calls.load(Ordering::SeqCst)
    }

    fn field_calls(&self) -> usize {
        self.field_calls.load(Ordering::SeqCst)
    }

    fn accessed(&self) -> Vec<usize> {
        self.accessed.lock().unwrap().clone()
    }
}

impl ListSource for CountingMailSource {
    fn len(&self) -> usize {
        self.len
    }

    fn revision(&self) -> u64 {
        self.revision
    }

    fn get(&self, index: usize) -> Option<Data> {
        if index >= self.len {
            return None;
        }
        self.get_calls.fetch_add(1, Ordering::SeqCst);
        self.accessed.lock().unwrap().push(index);
        Some(Data::map([
            ("id", Data::Integer((index + 1) as i64)),
            ("subject", Data::from(format!("Subject {}", index + 1))),
            (
                "from",
                Data::from(format!("sender{}@example.com", index + 1)),
            ),
            ("unread", Data::Bool(index.is_multiple_of(2))),
        ]))
    }

    fn field(&self, index: usize, key: &str) -> Option<Data> {
        if index >= self.len {
            return None;
        }
        self.field_calls.fetch_add(1, Ordering::SeqCst);
        self.accessed.lock().unwrap().push(index);
        match key {
            "id" => Some(Data::Integer((index + 1) as i64)),
            "subject" => Some(Data::from(format!("Subject {}", index + 1))),
            "from" => Some(Data::from(format!("sender{}@example.com", index + 1))),
            "unread" => Some(Data::Bool(index.is_multiple_of(2))),
            _ => None,
        }
    }

    fn row_is_lazy(&self, _index: usize) -> bool {
        true
    }
}

/// A source that only implements `get()`, relying on the default `field()`.
#[derive(Debug)]
struct DefaultFieldSource {
    len: usize,
    get_calls: AtomicUsize,
    accessed: Mutex<Vec<usize>>,
}

impl DefaultFieldSource {
    fn new(len: usize) -> Arc<Self> {
        Arc::new(Self {
            len,
            get_calls: AtomicUsize::new(0),
            accessed: Mutex::new(Vec::new()),
        })
    }
}

impl ListSource for DefaultFieldSource {
    fn len(&self) -> usize {
        self.len
    }

    fn revision(&self) -> u64 {
        1
    }

    fn get(&self, index: usize) -> Option<Data> {
        if index >= self.len {
            return None;
        }
        self.get_calls.fetch_add(1, Ordering::SeqCst);
        self.accessed.lock().unwrap().push(index);
        Some(Data::map([(
            "subject",
            Data::from(format!("Default {}", index + 1)),
        )]))
    }
}

/// An interior-mutable source that updates rows and bumps its revision in place.
#[derive(Debug)]
struct LiveSource {
    rows: RwLock<Vec<String>>,
    revision: AtomicU64,
    accesses: AtomicUsize,
}

impl LiveSource {
    fn new(len: usize) -> Arc<Self> {
        let rows = (0..len).map(|i| format!("Row {}", i + 1)).collect();
        Arc::new(Self {
            rows: RwLock::new(rows),
            revision: AtomicU64::new(1),
            accesses: AtomicUsize::new(0),
        })
    }

    fn set_subject(&self, index: usize, subject: &str) {
        self.rows.write().unwrap()[index] = subject.to_owned();
        self.revision.fetch_add(1, Ordering::SeqCst);
    }

    fn accesses(&self) -> usize {
        self.accesses.load(Ordering::SeqCst)
    }
}

impl ListSource for LiveSource {
    fn len(&self) -> usize {
        self.rows.read().unwrap().len()
    }

    fn revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst)
    }

    fn get(&self, index: usize) -> Option<Data> {
        self.accesses.fetch_add(1, Ordering::SeqCst);
        let subject = self.rows.read().unwrap().get(index)?.clone();
        Some(Data::map([("subject", Data::from(subject))]))
    }

    fn field(&self, index: usize, key: &str) -> Option<Data> {
        if key != "subject" {
            return None;
        }
        self.accesses.fetch_add(1, Ordering::SeqCst);
        self.rows
            .read()
            .unwrap()
            .get(index)
            .cloned()
            .map(Data::from)
    }

    fn row_is_lazy(&self, _index: usize) -> bool {
        true
    }
}

fn text_of(node: &Node) -> &str {
    match node {
        Node::Text(text) => &text.text,
        other => panic!("expected text, got {other:?}"),
    }
}

#[test]
fn hundred_thousand_row_len_and_single_index_access() {
    let source = CountingMailSource::new(100_000, 1);
    let mod_source = r#"
return mod {
  view = function(_state, app)
    if not app.rows then
      return ui.text("empty")
    end
    local n = #app.rows
    local subject = app.rows[50000].subject
    return ui.text(`{n}:{subject}`)
  end,
}"#;
    let dir = app(&[("mail", mod_source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    workspace.set_host("rows", Data::VirtualList(SharedList::new(source.clone())));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let view = workspace.slot("mail").unwrap().view().unwrap();
    assert_eq!(text_of(view), "100000:Subject 50000");
    assert_eq!(source.get_calls(), 0);
    assert_eq!(source.field_calls(), 1);
    assert_eq!(source.accessed(), vec![49_999]);

    // Also verify the default `field()` implementation delegates to `get()`
    // only once for the single accessed index.
    let default_source = DefaultFieldSource::new(100_000);
    workspace.set_host(
        "rows",
        Data::VirtualList(SharedList::new(default_source.clone())),
    );
    let view = workspace.slot("mail").unwrap().view().unwrap();
    assert_eq!(text_of(view), "100000:Default 50000");
    assert_eq!(default_source.get_calls.load(Ordering::SeqCst), 1);
    assert_eq!(*default_source.accessed.lock().unwrap(), vec![49_999]);
}

#[test]
fn ui_list_renders_only_visible_window_from_virtual_list() {
    let source = CountingMailSource::new(100_000, 1);
    let mod_source = r#"
return mod {
  view = function(_state, app)
    local rows = app.rows
    if not rows then
      return ui.text("loading")
    end
    return ui.column {
      ui.list {
        id = "inbox",
        count = #rows,
        row_height = 24,
        row = function(i)
          return ui.text(rows[i].subject)
        end,
      },
    }
  end,
}"#;
    let dir = app(&[("inbox", mod_source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    workspace.set_host("rows", Data::VirtualList(SharedList::new(source.clone())));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );

    let list_node = |workspace: &Workspace| -> crate::List {
        let Some(Node::Stack(column)) = workspace.slot("inbox").unwrap().view() else {
            panic!("expected column");
        };
        let Node::List(list) = &column.children[0] else {
            panic!("expected list");
        };
        list.clone()
    };

    let initial = list_node(&workspace);
    assert_eq!(initial.count, 100_000);
    assert_eq!(initial.rows.len(), ListWindow::FIRST.len);
    assert_eq!(text_of(&initial.rows[0]), "Subject 1");
    assert_eq!(source.get_calls(), 0);
    assert_eq!(source.field_calls(), ListWindow::FIRST.len);
    assert_eq!(
        source.accessed(),
        (0..ListWindow::FIRST.len).collect::<Vec<_>>()
    );

    // Scroll to the middle of the 100k list with a 15-row window.
    source.reset();
    let window = ListWindow {
        start: 50_000,
        len: 15,
    };
    assert!(workspace.set_list_window("inbox", "inbox", window));
    let scrolled = list_node(&workspace);
    assert_eq!(scrolled.start, 50_000);
    assert_eq!(scrolled.rows.len(), 15);
    assert_eq!(text_of(&scrolled.rows[0]), "Subject 50001");
    assert_eq!(text_of(&scrolled.rows[14]), "Subject 50015");
    assert_eq!(source.get_calls(), 0);
    assert_eq!(source.field_calls(), window.len);
    assert_eq!(source.accessed(), (50_000..50_015).collect::<Vec<_>>());
}

#[test]
fn revision_partial_eq_detects_updates_without_scanning_rows() {
    let live = LiveSource::new(100_000);
    let v1 = SharedList::new(live.clone());
    let v1_clone = v1.clone();
    assert_eq!(v1, v1_clone);
    assert_eq!(live.accesses(), 0);

    // Distinct allocations with the same revision/len compare unequal so
    // replacing a source (e.g. switching folders) always redraws.
    let other_source = CountingMailSource::new(100_000, 1);
    let other_list = SharedList::new(other_source.clone());
    assert_ne!(v1, other_list);
    assert_eq!(live.accesses(), 0);
    assert_eq!(other_source.get_calls(), 0);
    assert_eq!(other_source.field_calls(), 0);

    let mod_source = r#"
local runs = 0
return mod {
  view = function(_state, app)
    runs += 1
    local first = app.rows and app.rows[1].subject or "-"
    return ui.text(`{runs}:{first}`)
  end,
}"#;
    let dir = app(&[("watch", mod_source)]);
    let mut workspace = Workspace::open(dir.path(), false);

    workspace.set_host("rows", Data::VirtualList(v1.clone()));
    let after_v1 = text_of(workspace.slot("watch").unwrap().view().unwrap()).to_owned();
    assert!(after_v1.ends_with(":Row 1"), "{after_v1}");
    let accesses_after_v1 = live.accesses();
    assert_eq!(accesses_after_v1, 1);

    // Republishing an unchanged handle is O(1) equal and skips redrawing.
    let drawn = workspace.set_host("rows", Data::VirtualList(v1_clone));
    assert_eq!(drawn, 0);
    assert_eq!(
        text_of(workspace.slot("watch").unwrap().view().unwrap()),
        after_v1
    );
    assert_eq!(live.accesses(), accesses_after_v1);

    // Mutate in place, bump revision, and refresh: O(1) inequality triggers redraw.
    live.set_subject(0, "Updated Subject");
    let v2 = v1.refresh();
    assert_ne!(v1, v2);
    assert_eq!(v2.revision(), 2);
    assert_eq!(live.accesses(), accesses_after_v1);

    let drawn = workspace.set_host("rows", Data::VirtualList(v2));
    assert_eq!(drawn, 1);
    let after_v2 = text_of(workspace.slot("watch").unwrap().view().unwrap()).to_owned();
    assert!(after_v2.ends_with(":Updated Subject"), "{after_v2}");
    assert_eq!(live.accesses(), accesses_after_v1 + 1);
}

#[test]
fn luau_bounds_iteration_and_read_only_safety() {
    let source = CountingMailSource::new(100_000, 1);
    let mod_source = r#"
return mod {
  view = function(_state, app)
    local rows = app.rows
    if not rows then
      return ui.text("none")
    end
    -- Out-of-bounds and non-integer keys return nil without touching the source.
    assert(rows[0] == nil, "index 0")
    assert(rows[-1] == nil, "negative")
    assert(rows[100001] == nil, "past end")
    assert(rows[1.5] == nil, "fractional")
    assert(rows["subject"] == nil, "string key")
    -- Missing field returns nil.
    assert(rows[1].missing == nil, "missing field")
    -- Read-only enforcement on list and row.
    local ok_list = pcall(function() rows[1] = "nope" end)
    assert(not ok_list, "list must be read-only")
    local ok_row = pcall(function() rows[1].subject = "nope" end)
    assert(not ok_row, "row must be read-only")
    -- Lazy __iter stops early on break.
    local picked = {}
    for i, row in rows do
      if i > 3 then break end
      table.insert(picked, `{i}={row.subject}`)
    end
    -- Row __iter materializes the single row's fields.
    local keys = 0
    for _k, _v in rows[2] do
      keys += 1
    end
    return ui.text(`{table.concat(picked, ",")}|keys={keys}`)
  end,
}"#;
    let dir = app(&[("safe", mod_source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    workspace.set_host("rows", Data::VirtualList(SharedList::new(source.clone())));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let view = workspace.slot("safe").unwrap().view().unwrap();
    assert_eq!(text_of(view), "1=Subject 1,2=Subject 2,3=Subject 3|keys=4");
    // Only indices 0..=2 were accessed for fields (+ index 0 for missing field)
    // and only index 1 for `get()`.
    assert_eq!(source.get_calls(), 1);
    assert_eq!(source.field_calls(), 4);
    assert_eq!(source.accessed(), vec![0, 0, 1, 2, 1]);

    // Data::read cleanly refuses VirtualList and VirtualRow userdata.
    let lua = mlua::Lua::new();
    let list_val = Data::VirtualList(SharedList::new(source.clone()))
        .to_lua(&lua)
        .unwrap();
    let err = Data::read(&list_val).unwrap_err();
    assert!(err.to_string().contains("cannot leave its module"), "{err}");

    let row_val: mlua::Value = lua
        .load("local list = ...; return list[1]")
        .call(list_val)
        .unwrap();
    let err = Data::read(&row_val).unwrap_err();
    assert!(err.to_string().contains("cannot leave its module"), "{err}");
}

#[test]
fn ui_memo_and_luau_formatting_stay_bounded() {
    let source = CountingMailSource::new(100_000, 1);
    let data = Data::VirtualList(SharedList::new(source.clone()));
    let formatted = data.to_luau(200);
    assert!(formatted.contains("more"), "{formatted}");
    assert!(formatted.ends_with("-- cut to fit"), "{formatted}");
    assert!(
        source.get_calls() <= 40,
        "to_luau scanned too many rows: {}",
        source.get_calls()
    );

    // `ui.memo` compares VirtualList handles with O(1) `__eq`.
    source.reset();
    let mod_source = r#"
local builds = 0
return mod {
  init = function() return { tick = 0 } end,
  update = function(state) state.tick += 1 end,
  view = function(state, app)
    local rows = app.rows
    if not rows then
      return ui.text("none")
    end
    local cached = ui.memo("list", { rows }, function()
      builds += 1
      return ui.text(`build={builds} first={rows[1].subject}`)
    end)
    return ui.column { cached, ui.text(`tick={state.tick}`) }
  end,
}"#;
    let dir = app(&[("memo_vlist", mod_source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    workspace.set_host("rows", data);
    let shown = |workspace: &Workspace| -> String {
        let Some(Node::Stack(column)) = workspace.slot("memo_vlist").unwrap().view() else {
            panic!("expected column");
        };
        format!(
            "{} {}",
            text_of(&column.children[0]),
            text_of(&column.children[1])
        )
    };
    assert_eq!(shown(&workspace), "build=1 first=Subject 1 tick=0");
    assert_eq!(source.field_calls(), 1);

    // Updating mod state re-runs `view`, but `ui.memo` keeps the cached tree
    // because `rows == rows` via O(1) `__eq`.
    workspace.send("memo_vlist", "memo_vlist", Data::from("bump"));
    assert_eq!(shown(&workspace), "build=1 first=Subject 1 tick=1");
    assert_eq!(source.field_calls(), 1);

    // Publishing a new VirtualList invalidates `ui.memo`.
    let source2 = CountingMailSource::new(100_000, 2);
    workspace.set_host("rows", Data::VirtualList(SharedList::new(source2.clone())));
    assert_eq!(shown(&workspace), "build=2 first=Subject 1 tick=1");
    assert_eq!(source2.field_calls(), 1);
}

#[derive(Debug)]
struct VecSource {
    items: Vec<Data>,
    lazy: bool,
    get_calls: AtomicUsize,
}

impl VecSource {
    fn new(items: Vec<Data>) -> Arc<Self> {
        Arc::new(Self {
            items,
            lazy: false,
            get_calls: AtomicUsize::new(0),
        })
    }

    fn lazy(items: Vec<Data>) -> Arc<Self> {
        Arc::new(Self {
            items,
            lazy: true,
            get_calls: AtomicUsize::new(0),
        })
    }

    fn get_calls(&self) -> usize {
        self.get_calls.load(Ordering::SeqCst)
    }
}

impl ListSource for VecSource {
    fn len(&self) -> usize {
        self.items.len()
    }

    fn revision(&self) -> u64 {
        1
    }

    fn get(&self, index: usize) -> Option<Data> {
        self.get_calls.fetch_add(1, Ordering::SeqCst);
        self.items.get(index).cloned()
    }

    fn row_is_lazy(&self, _index: usize) -> bool {
        self.lazy
    }
}

#[test]
fn scalar_rows_index_iterate_and_pass_to_ui_text() {
    let source = VecSource::new(vec![
        Data::from("hello"),
        Data::Integer(42),
        Data::Number(3.5),
        Data::Bool(false),
        Data::Bool(true),
        Data::Nil,
        Data::from("after-nil"),
    ]);
    let mod_source = r#"
return mod {
  view = function(_state, app)
    local rows = app.rows
    if not rows then
      return ui.text("none")
    end
    assert(#rows == 7, "length")
    assert(type(rows[1]) == "string" and rows[1] == "hello", "string row")
    assert(type(rows[2]) == "number" and rows[2] == 42, "integer row")
    assert(type(rows[3]) == "number" and rows[3] == 3.5, "float row")
    assert(type(rows[4]) == "boolean" and rows[4] == false and not rows[4], "false row must be falsy")
    assert(type(rows[5]) == "boolean" and rows[5] == true, "true row")
    assert(rows[6] == nil and not rows[6], "nil row must be nil/falsy")
    assert(rows[7] == "after-nil", "row after nil")

    local seen = {}
    for i, v in rows do
      table.insert(seen, `{i}:{type(v)}={tostring(v)}`)
    end

    -- Pass a scalar string row directly to ui.text, plus the collected iteration output.
    return ui.column {
      ui.text(rows[1]),
      ui.text(table.concat(seen, ",")),
    }
  end,
}"#;
    let dir = app(&[("scalars", mod_source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    workspace.set_host("rows", Data::VirtualList(SharedList::new(source.clone())));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let Some(Node::Stack(column)) = workspace.slot("scalars").unwrap().view() else {
        panic!("expected column");
    };
    assert_eq!(text_of(&column.children[0]), "hello");
    assert_eq!(
        text_of(&column.children[1]),
        "1:string=hello,2:number=42,3:number=3.5,4:boolean=false,5:boolean=true,6:nil=nil,7:string=after-nil"
    );

    // Early break during scalar iteration stops lazily without scanning the rest.
    let big_scalars = VecSource::new(
        (0..1_000)
            .map(|i| Data::from(format!("item-{i}")))
            .collect(),
    );
    let break_source = r#"
return mod {
  view = function(_state, app)
    local rows = app.rows
    if not rows then
      return ui.text("none")
    end
    local out = {}
    for i, v in rows do
      if i > 2 then break end
      table.insert(out, v)
    end
    return ui.text(table.concat(out, ","))
  end,
}"#;
    let dir = app(&[("scalar_break", break_source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    workspace.set_host(
        "rows",
        Data::VirtualList(SharedList::new(big_scalars.clone())),
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    assert_eq!(
        text_of(workspace.slot("scalar_break").unwrap().view().unwrap()),
        "item-0,item-1"
    );
    // Visits indices 0, 1, and fetches index 2 before `if i > 2 then break end`.
    assert_eq!(big_scalars.get_calls(), 3);
}

#[test]
fn nested_virtual_list_iterates_lazily_for_maps_and_scalars() {
    for lazy_outer in [false, true] {
        let inner_maps = CountingMailSource::new(3, 1);
        let inner_huge = CountingMailSource::new(10_000, 2);
        let inner_scalars = VecSource::new(vec![
            Data::from("alpha"),
            Data::Number(2.5),
            Data::Bool(false),
            Data::Nil,
            Data::from("omega"),
        ]);

        let rows = vec![
            Data::VirtualList(SharedList::new(inner_maps.clone())),
            Data::VirtualList(SharedList::new(inner_scalars.clone())),
            Data::VirtualList(SharedList::new(inner_huge.clone())),
        ];
        let outer = if lazy_outer {
            VecSource::lazy(rows)
        } else {
            VecSource::new(rows)
        };

        let mod_source = r#"
return mod {
  view = function(_state, app)
    local rows = app.rows
    if not rows then
      return ui.text("none")
    end

    assert(#rows[1] == 3, "nested map list len")
    assert(#rows[2] == 5, "nested scalar list len")
    assert(#rows[3] == 10000, "nested huge list len")

    -- Indexing nested scalar list returns actual Luau values, not VirtualRow userdata.
    assert(type(rows[2][1]) == "string" and rows[2][1] == "alpha", "nested scalar string")
    assert(rows[2][2] == 2.5, "nested scalar number")
    assert(rows[2][3] == false and not rows[2][3], "nested scalar false")
    assert(rows[2][4] == nil and not rows[2][4], "nested scalar nil")
    assert(rows[2][5] == "omega", "nested scalar after nil")

    -- Iterate nested map VirtualList.
    local maps = {}
    for i, row in rows[1] do
      table.insert(maps, `{i}:{row.subject}`)
    end

    -- Iterate nested scalar VirtualList.
    local scalars = {}
    for i, v in rows[2] do
      table.insert(scalars, `{i}:{type(v)}={tostring(v)}`)
    end

    -- Lazily iterate huge nested VirtualList with early break.
    local head = {}
    for i, row in rows[3] do
      if i > 2 then break end
      table.insert(head, row.subject)
    end

    return ui.column {
      ui.text(rows[2][1]),
      ui.text(table.concat(maps, ",")),
      ui.text(table.concat(scalars, ",")),
      ui.text(table.concat(head, ",")),
    }
  end,
}"#;
        let dir = app(&[("nested", mod_source)]);
        let mut workspace = Workspace::open(dir.path(), false);
        workspace.set_host("rows", Data::VirtualList(SharedList::new(outer)));
        assert!(
            workspace.problems().is_empty(),
            "lazy_outer={lazy_outer}: {:?}",
            workspace.problems()
        );

        let Some(Node::Stack(column)) = workspace.slot("nested").unwrap().view() else {
            panic!("expected column");
        };
        assert_eq!(text_of(&column.children[0]), "alpha");
        assert_eq!(
            text_of(&column.children[1]),
            "1:Subject 1,2:Subject 2,3:Subject 3"
        );
        assert_eq!(
            text_of(&column.children[2]),
            "1:string=alpha,2:number=2.5,3:boolean=false,4:nil=nil,5:string=omega"
        );
        assert_eq!(text_of(&column.children[3]), "Subject 1,Subject 2");

        // Inner lazy map lists were never materialized via `get()`, and the
        // 10,000-row inner list only resolved the 2 visible fields before break.
        assert_eq!(inner_maps.get_calls(), 0, "lazy_outer={lazy_outer}");
        assert_eq!(inner_maps.field_calls(), 3, "lazy_outer={lazy_outer}");
        assert_eq!(inner_huge.get_calls(), 0, "lazy_outer={lazy_outer}");
        assert_eq!(inner_huge.field_calls(), 2, "lazy_outer={lazy_outer}");
    }
}

#[test]
fn non_lazy_rows_are_read_only_and_bounded_by_luau_memory_limit() {
    let lua = mlua::Lua::new();
    lua.set_memory_limit(2 * 1024 * 1024).unwrap();
    let wide_row = Data::map([
        ("payload", Data::from("value")),
        ("items", Data::List((0..1_024).map(Data::Integer).collect())),
    ]);
    let source = VecSource::new(vec![wide_row]);
    let list_val = Data::VirtualList(SharedList::new(source))
        .to_lua(&lua)
        .unwrap();
    let err = lua
        .load(
            r#"
            local list = ...
            local ok = pcall(function() list[1].payload = "nope" end)
            assert(not ok, "non-lazy row table must be read-only")
            local ok_nested = pcall(function() list[1].items[1] = 0 end)
            assert(not ok_nested, "nested non-lazy list table must be read-only")
            local retained = {}
            for i = 1, 500 do
                retained[i] = list[1]
            end
            return #retained
            "#,
        )
        .call::<mlua::Value>(list_val)
        .unwrap_err();
    let is_memory_error = match &err {
        mlua::Error::MemoryError(_) => true,
        mlua::Error::CallbackError { cause, .. } => {
            matches!(cause.as_ref(), mlua::Error::MemoryError(_))
        },
        _ => false,
    };
    assert!(is_memory_error, "expected MemoryError, got {err:?}");

    // Non-lazy `Data::List` rows preserve 1-based positions across `Data::Nil` entries.
    let sparse_row = Data::List(vec![Data::from("first"), Data::Nil, Data::from("third")]);
    let sparse_source = VecSource::new(vec![sparse_row]);
    let lua = mlua::Lua::new();
    let sparse_val = Data::VirtualList(SharedList::new(sparse_source))
        .to_lua(&lua)
        .unwrap();
    lua.load(
        r#"
        local list = ...
        assert(list[1][1] == "first", "first element")
        assert(list[1][2] == nil, "nil gap must stay nil")
        assert(list[1][3] == "third", "third element must not shift")
        "#,
    )
    .call::<()>(sparse_val)
    .unwrap();
}

#[test]
fn data_proxy_map_with_virtual_list_materializes_single_row() {
    let make_mail_map = |list: SharedList| {
        let mut entries: std::collections::BTreeMap<String, Data> = (0..70)
            .map(|i| (format!("meta_{i:02}"), Data::Integer(i as i64)))
            .collect();
        entries.insert("rows".to_owned(), Data::VirtualList(list));
        Data::Map(entries)
    };

    // 1. Lazy source inside a >64-key Data::Map (wrapped in DataProxy).
    let source = CountingMailSource::new(100_000, 1);
    let mod_source = r#"
return mod {
  view = function(_state, app)
    if not app.mail then
      return ui.text("empty")
    end
    assert(type(app.mail) == "table", "proxied mail map looks like a table")
    local rows = app.mail.rows
    local n = #rows
    local subject = rows[50000].subject
    return ui.text(`{n}:{subject}`)
  end,
}"#;
    let dir = app(&[("mail_proxy", mod_source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    workspace.set_host("mail", make_mail_map(SharedList::new(source.clone())));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let view = workspace.slot("mail_proxy").unwrap().view().unwrap();
    assert_eq!(text_of(view), "100000:Subject 50000");
    assert_eq!(source.get_calls(), 0);
    assert_eq!(source.field_calls(), 1);
    assert_eq!(source.accessed(), vec![49_999]);

    // 2. Non-lazy source inside the same >64-key DataProxy map materializes only 1 row.
    let default_source = DefaultFieldSource::new(100_000);
    workspace.set_host(
        "mail",
        make_mail_map(SharedList::new(default_source.clone())),
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let view = workspace.slot("mail_proxy").unwrap().view().unwrap();
    assert_eq!(text_of(view), "100000:Default 50000");
    assert_eq!(default_source.get_calls.load(Ordering::SeqCst), 1);
    assert_eq!(*default_source.accessed.lock().unwrap(), vec![49_999]);

    // 3. Generalized iteration, pairs, ipairs, next, rawlen, table.getn, and row pairs
    //    all work seamlessly on app.mail.rows without scanning the 100k rows.
    source.reset();
    let iter_mod = r##"
return mod {
  view = function(_state, app)
    if not app.mail then
      return ui.text("empty")
    end
    local rows = app.mail.rows
    assert(#rows == 100000, "#rows")
    assert(rawlen(rows) == 100000, "rawlen(rows)")
    assert(table.getn(rows) == 100000, "table.getn(rows)")

    local k1, v1 = next(rows)
    assert(k1 == 1 and v1.subject == "Subject 1", "next(rows)")
    local k2, v2 = next(rows, k1)
    assert(k2 == 2 and v2.subject == "Subject 2", "next(rows, 1)")
    assert(next(rows, 100000) == nil, "next at end")

    local gen, ps, ips = {}, {}, {}
    for i, row in rows do
      if i > 2 then break end
      table.insert(gen, `{i}={row.subject}`)
    end
    for i, row in pairs(rows) do
      if i > 2 then break end
      table.insert(ps, `{i}={row.subject}`)
    end
    for i, row in ipairs(rows) do
      if i > 2 then break end
      table.insert(ips, `{i}={row.subject}`)
    end

    local row_keys = 0
    for _k, _v in pairs(rows[3]) do
      row_keys += 1
    end

    return ui.text(`{table.concat(gen, ",")}|{table.concat(ps, ",")}|{table.concat(ips, ",")}|k={row_keys}`)
  end,
}"##;
    let dir = app(&[("mail_iter", iter_mod)]);
    let mut workspace = Workspace::open(dir.path(), false);
    workspace.set_host("mail", make_mail_map(SharedList::new(source.clone())));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let view = workspace.slot("mail_iter").unwrap().view().unwrap();
    assert_eq!(
        text_of(view),
        "1=Subject 1,2=Subject 2|1=Subject 1,2=Subject 2|1=Subject 1,2=Subject 2|k=4"
    );
    // Only row 2 (index 2) called `get()` for `pairs(rows[3])`; none of the other 99,999 rows did.
    assert_eq!(source.get_calls(), 1);
    assert_eq!(source.field_calls(), 8);

    // 4. Non-lazy VirtualList with nil holes: `pairs` skips nil, `ipairs` stops at nil.
    let sparse = VecSource::new(vec![Data::from("a"), Data::Nil, Data::from("c")]);
    let sparse_mod = r#"
return mod {
  view = function(_state, app)
    if not app.mail then
      return ui.text("empty")
    end
    local rows = app.mail.rows
    local ps, ips = {}, {}
    for i, v in pairs(rows) do
      table.insert(ps, `{i}={v}`)
    end
    for i, v in ipairs(rows) do
      table.insert(ips, `{i}={v}`)
    end
    return ui.text(`{table.concat(ps, ",")}|{table.concat(ips, ",")}`)
  end,
}"#;
    let dir = app(&[("sparse_iter", sparse_mod)]);
    let mut workspace = Workspace::open(dir.path(), false);
    workspace.set_host("mail", make_mail_map(SharedList::new(sparse)));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    assert_eq!(
        text_of(workspace.slot("sparse_iter").unwrap().view().unwrap()),
        "1=a,3=c|1=a"
    );
}
