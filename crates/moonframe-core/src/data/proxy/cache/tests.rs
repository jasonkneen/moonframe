use {
    super::*,
    crate::{
        component::Library,
        data::proxy::{DataProxy, to_lua},
        vm::{self, Meter},
    },
    mlua::Function,
    std::{collections::BTreeMap, sync::Arc},
};

fn sandboxed_lua() -> Lua {
    let meter = Meter::default();
    vm::open("cache-test", &meter, &Library::default(), vm::MEMORY).unwrap()
}

fn small_map_rows(count: usize) -> Data {
    Data::List(
        (1..=count)
            .map(|i| {
                Data::map([
                    ("id", Data::Integer(i as i64)),
                    ("label", Data::from(format!("row-{i}"))),
                    ("meta", Data::map([("active", Data::Bool(i % 2 == 0))])),
                ])
            })
            .collect(),
    )
}

#[test]
fn large_list_of_small_maps_keeps_stable_references_and_table_find() {
    let lua = sandboxed_lua();
    let rows = Arc::new(small_map_rows(120));
    let val = to_lua(&rows, &lua).unwrap();
    assert!(matches!(&val, Value::UserData(ud) if ud.is::<DataProxy>()));

    let check: Function = lua
        .load(
            r#"
            return function(rows)
                assert(rows[1] == rows[1], "rows[1] == rows[1]")
                assert(rawequal(rows[1], rows[1]), "rawequal(rows[1], rows[1])")
                assert(rows[1].meta == rows[1].meta, "nested small table stable")
                assert(rawget(rows, 1) == rows[1], "rawget matches __index")

                assert(table.find(rows, rows[1]) == 1, "find rows[1]")
                assert(table.find(rows, rows[50]) == 50, "find rows[50]")
                assert(table.find(rows, rows[50], 50) == 50, "find rows[50] from 50")
                assert(table.find(rows, rows[50], 51) == nil, "find rows[50] from 51")
                assert(table.find(rows, {}) == nil, "fresh uncached table returns nil")
                assert(table.find(rows, rows[1].meta) == nil, "nested child is not a list element")

                for i, row in ipairs(rows) do
                    assert(row == rows[i], `ipairs row {i} matches rows[{i}]`)
                    assert(rawequal(row, rows[i]), `ipairs rawequal {i}`)
                    assert(table.find(rows, row) == i, `table.find(rows, row) == {i}`)
                end

                for i, row in pairs(rows) do
                    assert(row == rows[i], `pairs row {i} matches rows[{i}]`)
                end

                local k, v = next(rows)
                assert(k == 1 and v == rows[1], "next returns cached row")

                local u1, u2 = table.unpack(rows, 1, 2)
                assert(u1 == rows[1] and u2 == rows[2], "unpack returns cached rows")

                local cloned = table.clone(rows)
                assert(cloned[10] == rows[10], "table.clone shares cached row ref")
                assert(table.find(rows, cloned[10]) == 10, "find cloned row in proxy")

                local dst = {}
                table.move(rows, 1, 3, 1, dst)
                assert(dst[2] == rows[2], "table.move shares cached row ref")

                local fe_match = true
                table.foreach(rows, function(i, row)
                    if row ~= rows[i] then fe_match = false end
                end)
                assert(fe_match, "table.foreach shares cached row refs")

                local fei_match = true
                table.foreachi(rows, function(i, row)
                    if row ~= rows[i] then fei_match = false end
                end)
                assert(fei_match, "table.foreachi shares cached row refs")
                return true
            end
            "#,
        )
        .eval()
        .unwrap();
    let ok: bool = check.call(val).unwrap();
    assert!(ok);
}

#[test]
fn large_map_and_nested_proxies_keep_stable_references() {
    let lua = sandboxed_lua();
    let mut entries = BTreeMap::new();
    for i in 1..=80 {
        entries.insert(
            format!("k{i}"),
            Data::map([("n", Data::Integer(i)), ("tag", Data::from("ok"))]),
        );
    }
    entries.insert("sub".to_owned(), small_map_rows(90));
    entries.insert("other_sub".to_owned(), small_map_rows(90));
    let root = Arc::new(Data::Map(entries));
    let val = to_lua(&root, &lua).unwrap();
    assert!(matches!(&val, Value::UserData(ud) if ud.is::<DataProxy>()));

    let check: Function = lua
        .load(
            r#"
            return function(big)
                assert(big.k1 == big.k1, "big.k1 == big.k1")
                assert(rawequal(big.k1, big.k1), "rawequal(big.k1, big.k1)")
                assert(big.k80 == big.k80, "big.k80 == big.k80")
                assert(big.k1 ~= big.k2, "distinct keys are distinct tables")

                assert(big.sub == big.sub, "nested proxy stable")
                assert(rawequal(big.sub, big.sub), "nested proxy rawequal")
                assert(big.sub[1] == big.sub[1], "row inside nested proxy stable")
                assert(rawequal(big.sub[1], big.sub[1]), "row inside nested proxy rawequal")
                assert(table.find(big.sub, big.sub[25]) == 25, "find inside nested proxy")

                -- Row from a sibling list in the same root must not falsely match.
                assert(table.find(big.sub, big.other_sub[1]) == nil, "sibling list row does not match")
                return big.sub[1]
            end
            "#,
        )
        .eval()
        .unwrap();
    let kept_row: Value = check.call(val.clone()).unwrap();

    // Even after GC collects the unreferenced intermediate `big.sub` proxy
    // userdata, the root cache keeps `kept_row` matched against `big.sub[1]`.
    lua.gc_collect().unwrap();
    let check_after_gc: Function = lua
        .load(
            r#"
            return function(big, kept_row)
                assert(big.sub[1] == kept_row, "row remains stable across intermediate proxy GC")
                assert(rawequal(big.sub[1], kept_row), "row rawequal across intermediate proxy GC")
                assert(table.find(big.sub, kept_row) == 1, "table.find works across intermediate proxy GC")
                return true
            end
            "#,
        )
        .eval()
        .unwrap();
    let ok: bool = check_after_gc.call((val, kept_row)).unwrap();
    assert!(ok);
}

#[test]
fn table_find_on_uncached_table_does_not_materialize_rows() {
    let lua = sandboxed_lua();
    let rows = Arc::new(small_map_rows(5_000));
    let val = to_lua(&rows, &lua).unwrap();

    lua.gc_collect().unwrap();
    let mem_before = lua.used_memory();

    let find_fresh: Function = lua
        .load("return function(rows) return table.find(rows, {}) end")
        .eval()
        .unwrap();
    let found: Value = find_fresh.call(val.clone()).unwrap();
    assert!(found.is_nil());

    lua.gc_collect().unwrap();
    let mem_after = lua.used_memory();
    assert!(
        mem_after.saturating_sub(mem_before) < 4096,
        "table.find(rows, {{}}) should not materialize rows: before={mem_before}, after={mem_after}"
    );
    // Cache table was not even created for the root since no child was read.
    let Value::UserData(ud) = &val else {
        panic!("expected DataProxy");
    };
    assert!(!ud.borrow::<DataProxy>().unwrap().lease.is_cached());
}

#[test]
fn weak_child_cache_allows_gc_to_reclaim_unreferenced_scrolled_rows() {
    let lua = sandboxed_lua();
    let rows = Arc::new(small_map_rows(4_000));
    let val = to_lua(&rows, &lua).unwrap();

    // Keep row 42 strongly referenced while scanning all 4,000 rows without
    // retaining the rest.
    let scan_and_keep_one: Function = lua
        .load(
            r#"
            return function(rows)
                local kept = rows[42]
                local sum = 0
                for i = 1, #rows do
                    local r = rows[i]
                    sum += r.id
                end
                return kept, sum
            end
            "#,
        )
        .eval()
        .unwrap();
    let (kept, sum): (Value, i64) = scan_and_keep_one.call(val.clone()).unwrap();
    assert_eq!(sum, (4_000 * 4_001) / 2);

    // After GC, the weak forward/reverse caches must have collected all 3,999
    // unreferenced rows, leaving only the single retained `rows[42]` entry.
    lua.gc_collect().unwrap();
    let lease = {
        let Value::UserData(ud) = &val else {
            panic!("expected DataProxy");
        };
        Arc::clone(&ud.borrow::<DataProxy>().unwrap().lease)
    };
    let (forward, reverse) = root_pair(&lua, &lease, false).unwrap().unwrap();
    assert_eq!(forward.pairs::<Value, Value>().count(), 1);
    assert_eq!(reverse.pairs::<Value, Value>().count(), 1);

    let verify_kept: Function = lua
        .load(
            r#"
            return function(rows, kept)
                return rows[42] == kept
                    and rawequal(rows[42], kept)
                    and table.find(rows, kept) == 42
            end
            "#,
        )
        .eval()
        .unwrap();
    let still_stable: bool = verify_kept.call((val, kept)).unwrap();
    assert!(still_stable);

    // Dropping the last reference to `kept` allows GC to clear the final entry too.
    lua.gc_collect().unwrap();
    assert_eq!(forward.pairs::<Value, Value>().count(), 0);
    assert_eq!(reverse.pairs::<Value, Value>().count(), 0);
}
