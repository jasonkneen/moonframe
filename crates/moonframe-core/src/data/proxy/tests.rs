use {
    super::*,
    crate::{
        component::Library,
        read::{Cx, NO_NAMES, Read},
        vm::{self, Meter},
    },
    std::collections::BTreeMap,
};

fn sandboxed_lua() -> Lua {
    let meter = Meter::default();
    vm::open("proxy-test", &meter, &Library::default(), vm::MEMORY).unwrap()
}

fn eval_with_proxy<T: mlua::FromLuaMulti>(data: Data, code: &str) -> mlua::Result<T> {
    eval_with_proxy_kept(data, code).map(|(_, result)| result)
}

fn eval_with_proxy_kept<T: mlua::FromLuaMulti>(data: Data, code: &str) -> mlua::Result<(Lua, T)> {
    let lua = sandboxed_lua();
    let ud = lua.create_userdata(DataProxy::new(&lua, SharedData::new(data))?)?;
    let func: Function = lua.load(format!("return function(p) {code} end")).eval()?;
    let result = func.call(ud)?;
    Ok((lua, result))
}

fn is_proxy(value: &Value) -> bool {
    matches!(value, Value::UserData(ud) if ud.is::<DataProxy>())
}

fn eval_with_lazy_kept<T: mlua::FromLuaMulti>(data: Data, code: &str) -> mlua::Result<(Lua, T)> {
    let lua = sandboxed_lua();
    let val = to_lua(&SharedData::new(data), &lua)?;
    let func: Function = lua.load(format!("return function(p) {code} end")).eval()?;
    let result = func.call(val)?;
    Ok((lua, result))
}

#[test]
fn proxy_list_indexing_and_length() {
    let list = Data::List(vec![
        Data::from("alpha"),
        Data::Integer(42),
        Data::Bool(true),
        Data::Number(3.5),
    ]);
    let result: (usize, String, i64, bool, f64, bool) = eval_with_proxy(
        list,
        r#"
        local n = #p
        local bad = p[0] == nil and p[-1] == nil and p[5] == nil and p[1.5] == nil and p.foo == nil
        return n, p[1], p[2.0], p[3], p[4], bad
        "#,
    )
    .unwrap();
    assert_eq!(result, (4, "alpha".to_owned(), 42, true, 3.5, true));
}

#[test]
fn proxy_map_indexing_and_length() {
    let map = Data::map([
        ("name", Data::from("moonframe")),
        ("count", Data::Integer(7)),
    ]);
    let result: (usize, String, i64, bool) = eval_with_proxy(
        map,
        r#"
        return #p, p.name, p["count"], p.missing == nil and p[1] == nil
        "#,
    )
    .unwrap();
    assert_eq!(result, (0, "moonframe".to_owned(), 7, true));
}

#[test]
fn proxy_is_strictly_read_only() {
    let list_err = eval_with_proxy::<()>(Data::List(vec![Data::Integer(1)]), "p[1] = 2")
        .unwrap_err()
        .to_string();
    assert!(
        list_err.contains("read-only"),
        "expected read-only error, got: {list_err}"
    );

    let map_err = eval_with_proxy::<()>(Data::map([("a", Data::Integer(1))]), "p.a = 2")
        .unwrap_err()
        .to_string();
    assert!(
        map_err.contains("read-only"),
        "expected read-only error, got: {map_err}"
    );
}

#[test]
fn proxy_equality_tracks_identity() {
    let big_child = Data::List((0..200).map(Data::Integer).collect());
    let root = SharedData::new(Data::map([("a", big_child.clone()), ("b", big_child)]));
    let lua = sandboxed_lua();
    let p1 = lua
        .create_userdata(DataProxy::new(&lua, root.clone()).unwrap())
        .unwrap();
    let p2 = lua
        .create_userdata(DataProxy::new(&lua, root.clone()).unwrap())
        .unwrap();
    let other = lua
        .create_userdata(DataProxy::new(&lua, SharedData::new((*root).clone())).unwrap())
        .unwrap();
    let func: Function = lua
        .load(
            r#"
            return function(p1, p2, other)
                return p1 == p2, p1.a == p2.a, p1.a == p1.b, p1 == other,
                    rawequal(p1, p2), rawequal(p1.a, p2.a), rawequal(p1, other)
            end
            "#,
        )
        .eval()
        .unwrap();
    let (same_root, same_child, diff_child, diff_arc, raw_root, raw_child, raw_diff): (
        bool,
        bool,
        bool,
        bool,
        bool,
        bool,
        bool,
    ) = func.call((p1, p2, other)).unwrap();
    assert!(same_root);
    assert!(same_child);
    assert!(!diff_child);
    assert!(!diff_arc);
    assert!(raw_root);
    assert!(raw_child);
    assert!(!raw_diff);
}

#[test]
fn proxy_generalized_iteration_pairs_ipairs_and_next() {
    let list = Data::List(vec![Data::from("a"), Data::from("b"), Data::from("c")]);
    let list_out: (String, String, String, String) = eval_with_proxy(
        list,
        r#"
        local g, ip, pa = {}, {}, {}
        for i, v in p do table.insert(g, `{i}:{v}`) end
        for i, v in ipairs(p) do table.insert(ip, `{i}:{v}`) end
        for i, v in pairs(p) do table.insert(pa, `{i}:{v}`) end
        local k1, v1 = next(p)
        local k2, v2 = next(p, k1)
        return table.concat(g, ","), table.concat(ip, ","), table.concat(pa, ","), `{k1}:{v1},{k2}:{v2}`
        "#,
    )
    .unwrap();
    assert_eq!(list_out.0, "1:a,2:b,3:c");
    assert_eq!(list_out.1, "1:a,2:b,3:c");
    assert_eq!(list_out.2, "1:a,2:b,3:c");
    assert_eq!(list_out.3, "1:a,2:b");

    let map = Data::map([("alpha", Data::Integer(1)), ("beta", Data::Integer(2))]);
    let map_out: (String, String, usize, String) = eval_with_proxy(
        map,
        r#"
        local g, pa, ip_count = {}, {}, 0
        for k, v in p do table.insert(g, `{k}={v}`) end
        for k, v in pairs(p) do table.insert(pa, `{k}={v}`) end
        for _ in ipairs(p) do ip_count += 1 end
        local k1, v1 = next(p)
        local k2, v2 = next(p, k1)
        return table.concat(g, ","), table.concat(pa, ","), ip_count, `{k1}={v1},{k2}={v2}`
        "#,
    )
    .unwrap();
    assert_eq!(map_out.0, "alpha=1,beta=2");
    assert_eq!(map_out.1, "alpha=1,beta=2");
    assert_eq!(map_out.2, 0);
    assert_eq!(map_out.3, "alpha=1,beta=2");
}

#[test]
fn proxy_table_clone_concat_and_find_work_alongside_plain_tables() {
    let list = Data::List(vec![
        Data::from("one"),
        Data::from("two"),
        Data::from("three"),
    ]);
    let (cloned_type, mutated, original, joined, slice, found_two, found_after, plain_ok): (
        String,
        String,
        String,
        String,
        String,
        Option<i64>,
        Option<i64>,
        bool,
    ) = eval_with_proxy(
        list,
        r#"
        local copy = table.clone(p)
        copy[1] = "changed"
        local plain = { "x", "y" }
        local plain_copy = table.clone(plain)
        plain_copy[1] = "z"
        local plain_ok = plain[1] == "x" and plain_copy[1] == "z"
            and table.concat(plain, "-") == "x-y"
            and table.find(plain, "y") == 2
        return type(copy), copy[1], p[1], table.concat(p, ", "), table.concat(p, "-", 2, 3),
            table.find(p, "two"), table.find(p, "two", 3), plain_ok
        "#,
    )
    .unwrap();
    assert_eq!(cloned_type, "table");
    assert_eq!(mutated, "changed");
    assert_eq!(original, "one");
    assert_eq!(joined, "one, two, three");
    assert_eq!(slice, "two-three");
    assert_eq!(found_two, Some(2));
    assert_eq!(found_after, None);
    assert!(plain_ok);

    // Cloning a map proxy keeps huge nested children lazy.
    let nested_big = Data::List((1..=10_000).map(Data::Integer).collect());
    let map = Data::map([("rows", nested_big), ("title", Data::from("Inbox"))]);
    let (_lua, (title, rows_val, rows_type, rows_len, row_9999)): (
        Lua,
        (String, Value, String, usize, i64),
    ) = eval_with_proxy_kept(
        map,
        r#"
            local copy = table.clone(p)
            copy.title = "Edited"
            return copy.title, copy.rows, type(copy.rows), #copy.rows, copy.rows[9999]
            "#,
    )
    .unwrap();
    assert_eq!(title, "Edited");
    assert!(is_proxy(&rows_val));
    assert_eq!(rows_type, "table");
    assert_eq!(rows_len, 10_000);
    assert_eq!(row_9999, 9999);
}

#[test]
fn proxy_reads_back_into_data_and_respects_budget() {
    let lua = sandboxed_lua();
    let small = Data::map([
        ("name", Data::from("ok")),
        ("nums", Data::List(vec![Data::Integer(1), Data::Integer(2)])),
    ]);
    let ud = Value::UserData(
        lua.create_userdata(DataProxy::new(&lua, SharedData::new(small.clone())).unwrap())
            .unwrap(),
    );
    assert_eq!(Data::read(&ud).unwrap(), small);

    let list_ud = Value::UserData(
        lua.create_userdata(
            DataProxy::new(
                &lua,
                SharedData::new(Data::List(vec![Data::Number(1.5), Data::Number(2.5)])),
            )
            .unwrap(),
        )
        .unwrap(),
    );
    let vec = Vec::<f32>::read(&list_ud, &Cx::root(&NO_NAMES)).unwrap();
    assert_eq!(vec, vec![1.5, 2.5]);

    let map_ud = Value::UserData(
        lua.create_userdata(
            DataProxy::new(
                &lua,
                SharedData::new(Data::map([
                    ("a", Data::Integer(10)),
                    ("b", Data::Integer(20)),
                ])),
            )
            .unwrap(),
        )
        .unwrap(),
    );
    let map = BTreeMap::<String, i64>::read(&map_ud, &Cx::root(&NO_NAMES)).unwrap();
    assert_eq!(
        map,
        BTreeMap::from([("a".to_owned(), 10), ("b".to_owned(), 20)])
    );

    // Oversized proxies must still be rejected by Data::read's budget.
    let huge = Data::List((0..20_000).map(Data::Integer).collect());
    let huge_ud = Value::UserData(
        lua.create_userdata(DataProxy::new(&lua, SharedData::new(huge)).unwrap())
            .unwrap(),
    );
    let err = Data::read(&huge_ud).unwrap_err().to_string();
    assert!(err.contains("more than"), "unexpected error: {err}");
}

#[test]
fn to_lua_materializes_small_trees_and_proxies_large_ones() {
    // Small map stays a plain Luau table.
    let small = Data::map([("branch", Data::from("main"))]);
    let (_lua, (val, kind)): (Lua, (Value, String)) =
        eval_with_lazy_kept(small, "return p, type(p)").unwrap();
    assert!(matches!(val, Value::Table(_)));
    assert_eq!(kind, "table");

    // Large list is wrapped in a lazy proxy in O(1), while presenting as a table to Luau.
    let big_list = Data::List((1..=50_000).map(Data::Integer).collect());
    let (_lua, (list_val, list_type, list_typeof, len, first, last)): (
        Lua,
        (Value, String, String, usize, i64, i64),
    ) = eval_with_lazy_kept(big_list, "return p, type(p), typeof(p), #p, p[1], p[50000]").unwrap();
    assert!(is_proxy(&list_val));
    assert_eq!(list_type, "table");
    assert_eq!(list_typeof, "table");
    assert_eq!((len, first, last), (50_000, 1, 50_000));

    // Small outer map with a huge child stays a plain table, while `mail.rows` is a lazy proxy
    // and reading one small row materializes just that row.
    let rows = Data::List(
        (1..=50_000)
            .map(|i| {
                Data::map([
                    ("id", Data::Integer(i)),
                    ("subject", Data::from(format!("Row {i}"))),
                ])
            })
            .collect(),
    );
    let mail = Data::map([
        ("unread", Data::Integer(5)),
        (
            "folder_tree",
            Data::List(vec![Data::from("Inbox"), Data::from("Sent")]),
        ),
        ("rows", rows),
    ]);
    let (_lua, (mail_val, folders_val, rows_val, row_val, row_subject)): (
        Lua,
        (Value, Value, Value, Value, String),
    ) = eval_with_lazy_kept(
        mail,
        "return p, p.folder_tree, p.rows, p.rows[42000], p.rows[42000].subject",
    )
    .unwrap();
    assert!(matches!(mail_val, Value::Table(_)));
    assert!(matches!(folders_val, Value::Table(_)));
    assert!(is_proxy(&rows_val));
    assert!(matches!(row_val, Value::Table(_)));
    assert_eq!(row_subject, "Row 42000");

    // Wide nested tree (40 x 40 = 1,600) stops materializing once EAGER_BUDGET is spent.
    let nested = Data::List(
        (0..40)
            .map(|i| Data::List((0..40).map(|j| Data::Integer(i * 40 + j)).collect()))
            .collect(),
    );
    let (_lua, (outer_val, inner_val, sample)): (Lua, (Value, Value, i64)) =
        eval_with_lazy_kept(nested, "return p, p[1], p[40][40]").unwrap();
    assert!(matches!(outer_val, Value::Table(_)));
    assert!(is_proxy(&inner_val));
    assert_eq!(sample, 39 * 40 + 39);
}

#[test]
fn proxy_concat_enforces_vm_memory_limit() {
    // 1,000 items joined by a 2 MiB separator would allocate ~2 GiB if unchecked,
    // far exceeding the 64 MiB VM memory limit.
    let list = Data::List((0..1_000).map(|_| Data::from("x")).collect());
    let err = eval_with_proxy::<LuaString>(
        list.clone(),
        r#"
        local sep = string.rep("a", 2 * 1024 * 1024)
        return table.concat(p, sep)
        "#,
    )
    .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("not enough memory"),
        "expected memory error, got: {msg}"
    );

    // Component VMs use vm::SMALL_MEMORY (8 MiB) and must enforce that tighter cap too.
    let meter = Meter::default();
    let small_lua = vm::open("small-vm", &meter, &Library::default(), vm::SMALL_MEMORY).unwrap();
    let ud = small_lua
        .create_userdata(DataProxy::new(&small_lua, SharedData::new(list)).unwrap())
        .unwrap();
    let func: Function = small_lua
        .load(
            r#"
            return function(p)
                local sep = string.rep("b", 512 * 1024)
                return table.concat(p, sep)
            end
            "#,
        )
        .eval()
        .unwrap();
    let small_err = func.call::<LuaString>(ud).unwrap_err().to_string();
    assert!(
        small_err.contains("not enough memory"),
        "expected memory error in small VM, got: {small_err}"
    );
}

#[test]
fn proxy_concat_preserves_binary_separators_for_plain_tables_and_proxies() {
    let list = Data::List(vec![Data::from("a"), Data::from("b"), Data::from("c")]);
    let lua = sandboxed_lua();
    let ud = lua
        .create_userdata(DataProxy::new(&lua, SharedData::new(list)).unwrap())
        .unwrap();
    let func: Function = lua
        .load(
            r#"
            return function(p)
                local plain = { "a", "b", "c" }
                local sep1 = string.char(255)
                local sep2 = string.char(0, 255, 128)
                return table.concat(plain, sep1),
                    table.concat(p, sep1),
                    table.concat(plain, sep2),
                    table.concat(p, sep2),
                    table.concat(p, 0)
            end
            "#,
        )
        .eval()
        .unwrap();
    let (plain1, proxy1, plain2, proxy2, num_sep): (
        LuaString,
        LuaString,
        LuaString,
        LuaString,
        LuaString,
    ) = func.call(ud).unwrap();
    let expected1 = [b'a', 255, b'b', 255, b'c'];
    let expected2 = [b'a', 0, 255, 128, b'b', 0, 255, 128, b'c'];
    assert_eq!(&*plain1.as_bytes(), &expected1);
    assert_eq!(&*proxy1.as_bytes(), &expected1);
    assert_eq!(&*plain2.as_bytes(), &expected2);
    assert_eq!(&*proxy2.as_bytes(), &expected2);
    assert_eq!(&*num_sep.as_bytes(), b"a0b0c");
}

#[test]
fn proxy_map_iteration_skips_nil_entries_identically_to_plain_tables() {
    let iter_script = r#"
        local g, pa, nx = {}, {}, {}
        for k, v in p do table.insert(g, `{k}={v}`) end
        for k, v in pairs(p) do table.insert(pa, `{k}={v}`) end
        local k, v = next(p)
        while k ~= nil do
            table.insert(nx, `{k}={v}`)
            k, v = next(p, k)
        end
        table.sort(g)
        table.sort(pa)
        table.sort(nx)
        local cloned = table.clone(p)
        local cl = {}
        for ck, cv in pairs(cloned) do table.insert(cl, `{ck}={cv}`) end
        table.sort(cl)
        return p, type(p), table.concat(g, ","), table.concat(pa, ","), table.concat(nx, ","), table.concat(cl, ",")
    "#;

    // Small map (eagerly materialized plain Lua table) with Data::Nil entries.
    let small = Data::map([
        ("a_nil", Data::Nil),
        ("b_keep", Data::Integer(1)),
        ("c_nil", Data::Nil),
        ("d_keep", Data::Integer(2)),
        ("e_nil", Data::Nil),
    ]);
    let (_lua, (small_val, small_kind, sg, spa, snx, scl)): (
        Lua,
        (Value, String, String, String, String, String),
    ) = eval_with_lazy_kept(small, iter_script).unwrap();
    assert!(matches!(small_val, Value::Table(_)));
    assert_eq!(small_kind, "table");
    assert_eq!(sg, "b_keep=1,d_keep=2");
    assert_eq!(spa, "b_keep=1,d_keep=2");
    assert_eq!(snx, "b_keep=1,d_keep=2");
    assert_eq!(scl, "b_keep=1,d_keep=2");

    // Large map (> EAGER_BUDGET, wrapped in DataProxy) with many Data::Nil entries.
    let mut big_entries = BTreeMap::new();
    for i in 0..80 {
        big_entries.insert(format!("nil_{i:02}"), Data::Nil);
    }
    big_entries.insert("b_keep".to_owned(), Data::Integer(1));
    big_entries.insert("d_keep".to_owned(), Data::Integer(2));
    let big = Data::Map(big_entries);
    let (_lua, (big_val, big_kind, bg, bpa, bnx, bcl)): (
        Lua,
        (Value, String, String, String, String, String),
    ) = eval_with_lazy_kept(big.clone(), iter_script).unwrap();
    assert!(is_proxy(&big_val));
    assert_eq!(big_kind, "table");
    assert_eq!(bg, sg);
    assert_eq!(bpa, spa);
    assert_eq!(bnx, snx);
    assert_eq!(bcl, scl);

    // Data::read and BTreeMap::read on a proxied map also skip Data::Nil entries.
    let lua = sandboxed_lua();
    let big_ud = Value::UserData(
        lua.create_userdata(DataProxy::new(&lua, SharedData::new(big)).unwrap())
            .unwrap(),
    );
    let read_map = BTreeMap::<String, i64>::read(&big_ud, &Cx::root(&NO_NAMES)).unwrap();
    assert_eq!(
        read_map,
        BTreeMap::from([("b_keep".to_owned(), 1), ("d_keep".to_owned(), 2)])
    );
    let read_data = Data::read(&big_ud).unwrap();
    assert_eq!(
        read_data,
        Data::map([("b_keep", Data::Integer(1)), ("d_keep", Data::Integer(2))])
    );

    // All-nil proxied map yields zero entries.
    let all_nil = Data::map([("x", Data::Nil), ("y", Data::Nil)]);
    let (count, next_is_nil): (usize, bool) = eval_with_proxy(
        all_nil,
        r#"
        local n = 0
        for _ in pairs(p) do n += 1 end
        local k = next(p)
        return n, k == nil
        "#,
    )
    .unwrap();
    assert_eq!((count, next_is_nil), (0, true));
}

#[test]
fn eager_budget_does_not_starve_small_sibling_fields() {
    let large_list = Data::List((1..=60).map(Data::Integer).collect());
    let small_list = Data::List(vec![Data::from("one"), Data::from("two")]);
    let small_map = Data::map([("x", Data::Integer(1)), ("y", Data::Integer(2))]);

    // Earlier large sibling must not starve later small siblings.
    let map_a = Data::map([
        ("aaa_large", large_list.clone()),
        ("mmm_small_list", small_list.clone()),
        ("zzz_small_map", small_map.clone()),
    ]);
    let (_lua_a, (a_large, a_slist, a_smap)): (Lua, (Value, Value, Value)) = eval_with_lazy_kept(
        map_a,
        "return p.aaa_large, p.mmm_small_list, p.zzz_small_map",
    )
    .unwrap();
    assert!(is_proxy(&a_large));
    assert!(matches!(a_slist, Value::Table(_)));
    assert!(matches!(a_smap, Value::Table(_)));

    // Reversing key order yields identical representation decisions.
    let map_b = Data::map([
        ("aaa_small_map", small_map),
        ("mmm_small_list", small_list),
        ("zzz_large", large_list),
    ]);
    let (_lua_b, (b_large, b_slist, b_smap)): (Lua, (Value, Value, Value)) = eval_with_lazy_kept(
        map_b,
        "return p.zzz_large, p.mmm_small_list, p.aaa_small_map",
    )
    .unwrap();
    assert_eq!(is_proxy(&b_large), is_proxy(&a_large));
    assert_eq!(
        matches!(b_slist, Value::Table(_)),
        matches!(a_slist, Value::Table(_))
    );
    assert_eq!(
        matches!(b_smap, Value::Table(_)),
        matches!(a_smap, Value::Table(_))
    );

    // Many huge siblings do not reduce the budget available to a single small sibling.
    let huge = Data::List((1..=1_000).map(Data::Integer).collect());
    let mut entries = BTreeMap::new();
    for i in 0..10 {
        entries.insert(format!("huge_{i}"), huge.clone());
    }
    entries.insert(
        "small".to_owned(),
        Data::List((1..=20).map(Data::Integer).collect()),
    );
    let (_lua_c, (huge_val, small_val)): (Lua, (Value, Value)) =
        eval_with_lazy_kept(Data::Map(entries), "return p.huge_0, p.small").unwrap();
    assert!(is_proxy(&huge_val));
    assert!(matches!(small_val, Value::Table(_)));
}

#[test]
fn proxy_unpack_and_global_unpack_handle_ranges_and_stack_bounds() {
    let list = Data::List(vec![
        Data::from("a"),
        Data::from("b"),
        Data::from("c"),
        Data::from("d"),
    ]);
    let (a, b, c, d, sub1, sub2, g1, g2, empty_count, plain_ok): (
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        usize,
        bool,
    ) = eval_with_proxy(
        list,
        r#"
        local a, b, c, d = table.unpack(p)
        local sub1, sub2 = table.unpack(p, 2, 3)
        local g1, g2 = unpack(p, 3, 4)
        local empty = { table.unpack(p, 4, 2) }
        local px, py = table.unpack({ 10, 20 })
        local gx, gy = unpack({ 30, 40 })
        return a, b, c, d, sub1, sub2, g1, g2, #empty, px == 10 and py == 20 and gx == 30 and gy == 40
        "#,
    )
    .unwrap();
    assert_eq!(
        (a, b, c, d),
        ("a".into(), "b".into(), "c".into(), "d".into())
    );
    assert_eq!((sub1, sub2), ("b".into(), "c".into()));
    assert_eq!((g1, g2), ("c".into(), "d".into()));
    assert_eq!(empty_count, 0);
    assert!(plain_ok);

    // Map proxy unpacks to zero results, matching plain maps.
    let map = Data::map([("a", Data::Integer(1))]);
    let map_count: usize = eval_with_proxy(map, "return select('#', table.unpack(p))").unwrap();
    assert_eq!(map_count, 0);

    // Oversized unpack (> 7999) is rejected safely before allocating.
    let huge = Data::List((1..=50_000).map(Data::Integer).collect());
    let err = eval_with_proxy::<Value>(huge.clone(), "return table.unpack(p)")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("too many results to unpack"),
        "expected unpack limit error, got: {err}"
    );
    let global_err = eval_with_proxy::<Value>(huge.clone(), "return unpack(p, 1, 8000)")
        .unwrap_err()
        .to_string();
    assert!(
        global_err.contains("too many results to unpack"),
        "expected unpack limit error, got: {global_err}"
    );
    // Small slice of a huge list still unpacks in O(1).
    let (tail1, tail2): (i64, i64) =
        eval_with_proxy(huge, "return table.unpack(p, 49999, 50000)").unwrap();
    assert_eq!((tail1, tail2), (49_999, 50_000));
}

#[test]
fn proxy_table_move_copies_to_plain_tables_and_rejects_readonly_dst() {
    let list = Data::List(vec![
        Data::Integer(10),
        Data::Integer(20),
        Data::Integer(30),
        Data::Integer(40),
    ]);
    let (copied, same_ref, plain_ok): (String, bool, bool) = eval_with_proxy(
        list.clone(),
        r#"
        local dst = { 1, 2, 3, 4 }
        local ret = table.move(p, 2, 4, 2, dst)
        local plain_dst = {}
        table.move({ "x", "y" }, 1, 2, 1, plain_dst)
        return table.concat(dst, ","), ret == dst, plain_dst[1] == "x" and plain_dst[2] == "y"
        "#,
    )
    .unwrap();
    assert_eq!(copied, "1,20,30,40");
    assert!(same_ref);
    assert!(plain_ok);

    // Sparse wide range clears overlapping keys in dst without stalling.
    let sparse: (bool, Option<i64>, Option<i64>) = eval_with_proxy(
        list.clone(),
        r#"
        local dst = { [1] = 99, [500] = 88, [100000] = 77 }
        table.move(p, 1, 90000, 1, dst)
        return dst[1] == 10 and dst[4] == 40, dst[500], dst[100000]
        "#,
    )
    .unwrap();
    assert_eq!(sparse, (true, None, Some(77)));

    // Omitting dst, passing proxy as dst, or moving plain table into proxy all fail read-only.
    for expr in [
        "table.move(p, 1, 2, 1)",
        "table.move(p, 1, 2, 1, p)",
        "table.move({ 1, 2 }, 1, 2, 1, p)",
    ] {
        let err = eval_with_proxy::<Value>(list.clone(), expr)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("read-only"),
            "expected read-only error for `{expr}`, got: {err}"
        );
    }

    // Moving into a frozen plain table also fails.
    let frozen_err =
        eval_with_proxy::<Value>(list, "return table.move(p, 1, 2, 1, table.freeze({}))")
            .unwrap_err()
            .to_string();
    assert!(
        frozen_err.contains("readonly"),
        "expected readonly error, got: {frozen_err}"
    );
}

#[test]
fn proxy_freeze_isfrozen_getn_maxn_foreach_and_mutating_table_helpers() {
    let list = Data::List(vec![
        Data::from("one"),
        Data::Nil,
        Data::from("three"),
        Data::Nil,
    ]);
    let (frozen, freeze_same, getn, maxn, fe_all, fe_stop, fei_all, fei_stop, plain_ok): (
        bool,
        bool,
        usize,
        usize,
        String,
        String,
        String,
        String,
        bool,
    ) = eval_with_proxy(
        list.clone(),
        r#"
        local frozen = table.isfrozen(p)
        local same = table.freeze(p) == p
        local getn = table.getn(p)
        local maxn = table.maxn(p)
        local fe_buf = {}
        table.foreach(p, function(k, v) table.insert(fe_buf, `{k}:{v}`) end)
        local fe_stop = table.foreach(p, function(k, v) if k == 3 then return v end end)
        local fei_buf = {}
        table.foreachi(p, function(k, v) table.insert(fei_buf, `{k}:{v}`) end)
        local fei_stop = table.foreachi(p, function(k, v) if k == 1 then return v end end)
        local plain = { "a", "b" }
        local plain_frozen_before = table.isfrozen(plain)
        table.freeze(plain)
        local plain_ok = (not plain_frozen_before)
            and table.isfrozen(plain)
            and table.getn(plain) == 2
            and table.maxn(plain) == 2
        return frozen, same, getn, maxn, table.concat(fe_buf, ","), fe_stop,
            table.concat(fei_buf, ","), fei_stop, plain_ok
        "#,
    )
    .unwrap();
    assert!(frozen);
    assert!(freeze_same);
    assert_eq!(getn, 4);
    assert_eq!(maxn, 3);
    assert_eq!(fe_all, "1:one,3:three");
    assert_eq!(fe_stop, "three");
    assert_eq!(fei_all, "1:one,3:three");
    assert_eq!(fei_stop, "one");
    assert!(plain_ok);

    // Map proxy with nil entries skips nil in `table.foreach` and yields 0 for `getn`/`maxn`/`foreachi`.
    let map = Data::map([
        ("a", Data::Nil),
        ("b", Data::Integer(2)),
        ("c", Data::Integer(3)),
    ]);
    let (m_getn, m_maxn, m_fe, m_fei_calls): (usize, usize, String, usize) = eval_with_proxy(
        map,
        r#"
        local out = {}
        table.foreach(p, function(k, v) table.insert(out, `{k}={v}`) end)
        local fei_calls = 0
        table.foreachi(p, function() fei_calls += 1 end)
        return table.getn(p), table.maxn(p), table.concat(out, ","), fei_calls
        "#,
    )
    .unwrap();
    assert_eq!(
        (m_getn, m_maxn, m_fe, m_fei_calls),
        (0, 0, "b=2,c=3".into(), 0)
    );

    // Mutating `table.*` functions raise the consistent read-only error on a proxy.
    for expr in [
        "table.insert(p, 'x')",
        "table.remove(p, 1)",
        "table.sort(p)",
        "table.clear(p)",
    ] {
        let err = eval_with_proxy::<Value>(list.clone(), expr)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("read-only"),
            "expected read-only error for `{expr}`, got: {err}"
        );
    }
}

#[test]
fn proxy_rawget_rawlen_rawset_type_typeof_and_metatables_match_tables() {
    let list = Data::List(vec![Data::from("alpha"), Data::from("beta")]);
    let (rg1, rg_miss, rl, t, to, mt_nil, plain_ok): (
        String,
        bool,
        usize,
        String,
        String,
        bool,
        bool,
    ) = eval_with_proxy(
        list.clone(),
        r#"
        local plain = { "x", "y", "z" }
        rawset(plain, 4, "w")
        local plain_ok = rawget(plain, 4) == "w"
            and rawlen(plain) == 4
            and type(plain) == "table"
            and typeof(plain) == "table"
            and type(42) == "number"
            and typeof("hi") == "string"
        return rawget(p, 1), rawget(p, 99) == nil, rawlen(p), type(p), typeof(p),
            getmetatable(p) == nil, plain_ok
        "#,
    )
    .unwrap();
    assert_eq!(rg1, "alpha");
    assert!(rg_miss);
    assert_eq!(rl, 2);
    assert_eq!(t, "table");
    assert_eq!(to, "table");
    assert!(mt_nil);
    assert!(plain_ok);

    for expr in ["rawset(p, 1, 'z')", "setmetatable(p, {})"] {
        let err = eval_with_proxy::<Value>(list.clone(), expr)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("read-only"),
            "expected read-only error for `{expr}`, got: {err}"
        );
    }

    // Crossing the 64 -> 65 EAGER_BUDGET boundary preserves `type` and `typeof`.
    for count in [64_i64, 65_i64] {
        let data = Data::List((1..=count).map(Data::Integer).collect());
        let (_lua, (val, kind, kindof, len, first, last)): (
            Lua,
            (Value, String, String, usize, i64, i64),
        ) = eval_with_lazy_kept(
            data,
            "return p, type(p), typeof(p), rawlen(p), rawget(p, 1), rawget(p, #p)",
        )
        .unwrap();
        assert_eq!(is_proxy(&val), count > EAGER_BUDGET as i64);
        assert_eq!(kind, "table");
        assert_eq!(kindof, "table");
        assert_eq!((len, first, last), (count as usize, 1, count));
    }
}

#[test]
fn proxy_containing_virtual_list_stays_lazy_across_stdlib_and_data_read() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug)]
    struct ZeroTouchList {
        len: usize,
        gets: AtomicUsize,
    }

    impl crate::ListSource for ZeroTouchList {
        fn len(&self) -> usize {
            self.len
        }

        fn revision(&self) -> u64 {
            1
        }

        fn get(&self, index: usize) -> Option<Data> {
            self.gets.fetch_add(1, Ordering::SeqCst);
            Some(Data::Integer((index + 1) as i64))
        }
    }

    let source = Arc::new(ZeroTouchList {
        len: 100_000,
        gets: AtomicUsize::new(0),
    });
    let shared = crate::SharedList::new(source.clone());

    // A >64-element list containing a VirtualList at index 1 stays lazy.
    let mut items = vec![Data::VirtualList(shared.clone())];
    items.extend((2..=70).map(Data::Integer));
    let data = Data::List(items);

    let (_lua, (found, cloned_len, unpacked_len, concat_err)): (
        Lua,
        (Option<usize>, usize, usize, String),
    ) = eval_with_lazy_kept(
        data.clone(),
        r#"
        local vl = p[1]
        local found = table.find(p, vl)
        local cloned = table.clone(p)
        local u1 = table.unpack(p, 1, 1)
        local ok, err = pcall(function() return table.concat(p, ",", 1, 1) end)
        assert(not ok, "concat on VirtualList must fail")
        return found, #cloned[1], #u1, tostring(err)
        "#,
    )
    .unwrap();
    assert_eq!(found, Some(1));
    assert_eq!(cloned_len, 100_000);
    assert_eq!(unpacked_len, 100_000);
    assert!(concat_err.contains("userdata"), "{concat_err}");
    assert_eq!(source.gets.load(Ordering::SeqCst), 0);

    // Data::read refuses a DataProxy that contains a Data::VirtualList,
    // matching plain tables containing a VirtualList.
    let lua = sandboxed_lua();
    let val = to_lua(&SharedData::new(data), &lua).unwrap();
    assert!(is_proxy(&val));
    let err = Data::read(&val).unwrap_err();
    assert!(err.to_string().contains("cannot leave its module"), "{err}");
    assert_eq!(source.gets.load(Ordering::SeqCst), 0);
}
