use {
    super::*,
    crate::{
        ListSource, SharedList, Workspace,
        component::Library,
        data::proxy::{DataProxy, to_lua},
        vm::{self, Meter},
    },
    mlua::{Function, Table, Value},
    std::{
        fs,
        sync::atomic::{AtomicUsize, Ordering},
    },
    tempfile::TempDir,
};

fn sandboxed_lua(memory: usize) -> Lua {
    let meter = Meter::default();
    vm::open("budget-test", &meter, &Library::default(), memory).unwrap()
}

/// Builds a ~2 MiB `Data::List` (70 entries > `EAGER_BUDGET`, so it becomes a
/// `DataProxy`, each holding a ~30 KiB string).
fn multi_megabyte_snapshot(tag: usize, payload_bytes: usize) -> Data {
    let chunk = "x".repeat(payload_bytes);
    let mut items = Vec::with_capacity(70);
    items.push(Data::Integer(tag as i64));
    for _ in 1..70 {
        items.push(Data::String(chunk.clone()));
    }
    Data::List(items)
}

#[test]
fn retaining_distinct_snapshots_hits_memory_limit() {
    let lua = sandboxed_lua(vm::SMALL_MEMORY);
    let kept: Table = lua.create_table().unwrap();

    // Each snapshot is ~2 MiB; an 8 MiB VM must reject before retaining 6 of them.
    let mut hit_memory_error = false;
    for i in 0..8 {
        let snapshot = SharedData::new(multi_megabyte_snapshot(i, 32 * 1024));
        match to_lua(&snapshot, &lua) {
            Ok(value) => kept.raw_push(value).unwrap(),
            Err(mlua::Error::MemoryError(msg)) => {
                assert!(
                    msg.contains("not enough memory"),
                    "unexpected memory error: {msg}"
                );
                hit_memory_error = true;
                break;
            },
            Err(other) => panic!("expected MemoryError, got: {other:?}"),
        }
    }
    assert!(
        hit_memory_error,
        "retaining unbounded snapshots must fail with MemoryError"
    );
    assert!(retained_bytes(&lua) <= vm::SMALL_MEMORY);
}

#[test]
fn non_retained_snapshots_reclaim_via_gc_across_many_publishes() {
    let lua = sandboxed_lua(vm::SMALL_MEMORY);
    let read_len: Function = lua.load("return function(p) return #p end").eval().unwrap();

    // Publish 20 distinct ~2 MiB snapshots (~40 MiB cumulative > 8 MiB limit)
    // without retaining previous ones: GC must reclaim old RootLeases cleanly.
    for i in 0..20 {
        let snapshot = SharedData::new(multi_megabyte_snapshot(i, 32 * 1024));
        let value = to_lua(&snapshot, &lua).unwrap();
        let len: usize = read_len.call(value).unwrap();
        assert_eq!(len, 70);
    }

    lua.gc_collect().unwrap();
    assert_eq!(tracked_root_count(&lua), 0);
    assert_eq!(retained_bytes(&lua), 0);
}

#[test]
fn shared_root_and_child_proxies_are_counted_once() {
    let lua = sandboxed_lua(vm::SMALL_MEMORY);
    let sub_list = Data::List((0..200).map(|_| Data::String("a".repeat(4096))).collect());
    let root = SharedData::new(Data::map([
        ("sub_a", sub_list.clone()),
        ("sub_b", sub_list),
        ("extra", Data::List((0..100).map(Data::Integer).collect())),
    ]));

    let expected = estimate_data_bytes(&root, usize::MAX);
    assert!(expected > 1_000_000, "expected >1 MiB root, got {expected}");

    let p1 = lua
        .create_userdata(DataProxy::new(&lua, root.clone()).unwrap())
        .unwrap();
    let p2 = lua
        .create_userdata(DataProxy::new(&lua, root.clone()).unwrap())
        .unwrap();
    let p3 = to_lua(&root, &lua).unwrap();

    let access_children: Function = lua
        .load(
            r#"
            return function(a, b, c)
                return { a.sub_a, a.sub_b, b.sub_a, b.sub_b, c.sub_a, c.sub_b, a.extra, b.extra }
            end
            "#,
        )
        .eval()
        .unwrap();
    let children: Table = access_children.call((p1, p2, p3)).unwrap();

    assert_eq!(tracked_root_count(&lua), 1);
    assert_eq!(retained_bytes(&lua), expected);

    // Dropping all proxies referencing `root` reclaims the entire root once GC runs.
    drop(children);
    lua.gc_collect().unwrap();
    assert_eq!(tracked_root_count(&lua), 0);
    assert_eq!(retained_bytes(&lua), 0);
}

#[test]
fn workspace_module_retaining_app_snapshots_hits_memory_limit_while_clean_view_succeeds() {
    let retaining_view = r#"
local kept = {}
return mod {
  view = function(_, app)
    local big = app.big
    if big then
      table.insert(kept, big)
      return ui.text(`kept:{#kept} len:{#big}`)
    end
    return ui.text("empty")
  end,
}"#;
    let clean_view = r#"
return mod {
  view = function(_, app)
    local big = app.big
    if big then
      return ui.text(`len:{#big} tag:{big[1]}`)
    end
    return ui.text("empty")
  end,
}"#;

    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("main.luau"),
        "return mod { view = function() return ui.text('shell') end }",
    )
    .unwrap();
    for (name, source) in [("retainer", retaining_view), ("clean", clean_view)] {
        let mod_dir = dir.path().join("mods").join(name);
        fs::create_dir_all(&mod_dir).unwrap();
        fs::write(mod_dir.join("main.luau"), source).unwrap();
    }

    let mut workspace = Workspace::open(dir.path(), false);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );

    // Each snapshot is ~10 MiB (70 entries * ~150 KiB strings).
    // Across 10 publishes (~100 MiB cumulative > 64 MiB mod VM budget):
    // - `retainer` keeps every `app.big` in `kept` and must fail with a memory error.
    // - `clean` does not retain old snapshots and must keep rendering cleanly.
    let mut retainer_failed = false;
    for i in 1..=10 {
        workspace.set_host("big", multi_megabyte_snapshot(i, 150 * 1024));
        if let Some((_, error)) = workspace
            .problems()
            .iter()
            .find(|(name, _)| name.contains("retainer"))
        {
            let msg = error.to_string();
            assert!(
                msg.contains("not enough memory"),
                "expected memory limit problem for retainer, got: {msg}"
            );
            retainer_failed = true;
        }
        assert!(
            !workspace
                .problems()
                .iter()
                .any(|(name, _)| name.contains("clean")),
            "clean view must not fail across publishes: {:?}",
            workspace.problems()
        );
    }
    assert!(
        retainer_failed,
        "retaining module must hit memory limit across large publishes"
    );
}

#[test]
fn virtual_list_counts_as_inline_data_and_bare_lua_uses_default_budget() {
    #[derive(Debug)]
    struct CountingSource(AtomicUsize);
    impl ListSource for CountingSource {
        fn len(&self) -> usize {
            100_000
        }

        fn revision(&self) -> u64 {
            1
        }

        fn get(&self, _index: usize) -> Option<Data> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Some(Data::Integer(1))
        }
    }

    let source = Arc::new(CountingSource(AtomicUsize::new(0)));
    let vl = Data::VirtualList(SharedList::new(source.clone()));
    assert_eq!(estimate_data_bytes(&vl, usize::MAX), size_of::<Data>());
    assert_eq!(source.0.load(Ordering::SeqCst), 0);

    // Early exit stops as soon as `limit` is exceeded.
    let huge = Data::List((0..10_000).map(Data::Integer).collect());
    assert!(estimate_data_bytes(&huge, 1_000) > 1_000);

    // Bare `Lua::new()` without `vm::open` falls back to `vm::MEMORY`.
    let bare = Lua::new();
    let root = SharedData::new(Data::List((0..200).map(Data::Integer).collect()));
    let val = to_lua(&root, &bare).unwrap();
    assert!(matches!(val, Value::UserData(_)));
    assert_eq!(tracked_root_count(&bare), 1);
    assert_eq!(
        retained_bytes(&bare),
        estimate_data_bytes(&root, usize::MAX)
    );
}

#[test]
fn shared_data_caches_size_estimate_across_vms_and_gc_reacquisition() {
    let vm1 = sandboxed_lua(vm::MEMORY);
    let vm2 = sandboxed_lua(vm::SMALL_MEMORY);
    let vm3 = sandboxed_lua(vm::MEMORY);

    // Small snapshots materialized eagerly never scan at all.
    let small = SharedData::new(Data::List((0..16).map(Data::Integer).collect()));
    assert_eq!(small.cached_estimated_bytes(), None);
    assert_eq!(small.estimate_scans(), 0);
    let _small_val = to_lua(&small, &vm1).unwrap();
    assert_eq!(small.cached_estimated_bytes(), None);
    assert_eq!(small.estimate_scans(), 0);

    // Large snapshot: O(1) construction without scanning.
    let snapshot = SharedData::new(Data::List(
        (0..500)
            .map(|i| {
                Data::map([
                    ("id", Data::Integer(i)),
                    ("text", Data::from(format!("row-payload-{i}"))),
                ])
            })
            .collect(),
    ));
    assert_eq!(snapshot.cached_estimated_bytes(), None);
    assert_eq!(snapshot.estimate_scans(), 0);

    let expected = estimate_data_bytes(snapshot.as_data(), vm::MEMORY.saturating_add(1));

    // First VM scans once and populates the snapshot's cached size.
    let p1 = to_lua(&snapshot, &vm1).unwrap();
    assert!(matches!(p1, Value::UserData(_)));
    assert_eq!(snapshot.cached_estimated_bytes(), Some(expected));
    assert_eq!(snapshot.estimate_scans(), 1);
    assert_eq!(retained_bytes(&vm1), expected);

    // Additional subscribing VMs reuse the cached estimate without rescanning.
    let _p2 = to_lua(&snapshot, &vm2).unwrap();
    let _p3 = to_lua(&snapshot, &vm3).unwrap();
    assert_eq!(snapshot.estimate_scans(), 1);
    assert_eq!(retained_bytes(&vm2), expected);
    assert_eq!(retained_bytes(&vm3), expected);

    // Collecting vm1's lease and re-acquiring a proxy on a later render still
    // hits the cached estimate with zero rescans.
    drop(p1);
    vm1.gc_collect().unwrap();
    assert_eq!(tracked_root_count(&vm1), 0);
    assert_eq!(retained_bytes(&vm1), 0);

    let _p1_again = to_lua(&snapshot, &vm1).unwrap();
    assert_eq!(tracked_root_count(&vm1), 1);
    assert_eq!(retained_bytes(&vm1), expected);
    assert_eq!(snapshot.estimate_scans(), 1);

    // A ~10 MiB snapshot rejected by an 8 MiB component VM still caches its
    // true >8 MiB footprint (up to vm::MEMORY) so a 64 MiB mod VM accounts
    // for it accurately without rescanning.
    let big = SharedData::new(multi_megabyte_snapshot(99, 150 * 1024));
    let expected_big = estimate_data_bytes(big.as_data(), vm::MEMORY.saturating_add(1));
    assert!(expected_big > vm::SMALL_MEMORY && expected_big < vm::MEMORY);
    assert!(matches!(
        to_lua(&big, &vm2),
        Err(mlua::Error::MemoryError(_))
    ));
    assert_eq!(big.estimate_scans(), 1);
    assert_eq!(big.cached_estimated_bytes(), Some(expected_big));

    let _big_in_mod = to_lua(&big, &vm3).unwrap();
    assert_eq!(big.estimate_scans(), 1);
    assert_eq!(retained_bytes(&vm3), expected + expected_big);
}
