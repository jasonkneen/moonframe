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
    let lua = sandboxed_lua();
    let ud = lua.create_userdata(DataProxy::new(Arc::new(data)))?;
    let func: Function = lua.load(format!("return function(p) {code} end")).eval()?;
    func.call(ud)
}

fn eval_with_lazy<T: mlua::FromLuaMulti>(data: Data, code: &str) -> mlua::Result<T> {
    let lua = sandboxed_lua();
    let val = to_lua(&Arc::new(data), &lua)?;
    let func: Function = lua.load(format!("return function(p) {code} end")).eval()?;
    func.call(val)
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
    let root = Arc::new(Data::map([("a", big_child.clone()), ("b", big_child)]));
    let lua = sandboxed_lua();
    let p1 = lua
        .create_userdata(DataProxy::new(Arc::clone(&root)))
        .unwrap();
    let p2 = lua
        .create_userdata(DataProxy::new(Arc::clone(&root)))
        .unwrap();
    let other = lua
        .create_userdata(DataProxy::new(Arc::new((*root).clone())))
        .unwrap();
    let func: Function = lua
        .load(
            r#"
            return function(p1, p2, other)
                return p1 == p2, p1.a == p2.a, p1.a == p1.b, p1 == other
            end
            "#,
        )
        .eval()
        .unwrap();
    let (same_root, same_child, diff_child, diff_arc): (bool, bool, bool, bool) =
        func.call((p1, p2, other)).unwrap();
    assert!(same_root);
    assert!(same_child);
    assert!(!diff_child);
    assert!(!diff_arc);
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
    let (title, rows_type, rows_len, row_9999): (String, String, usize, i64) = eval_with_proxy(
        map,
        r#"
        local copy = table.clone(p)
        copy.title = "Edited"
        return copy.title, type(copy.rows), #copy.rows, copy.rows[9999]
        "#,
    )
    .unwrap();
    assert_eq!(title, "Edited");
    assert_eq!(rows_type, "userdata");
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
        lua.create_userdata(DataProxy::new(Arc::new(small.clone())))
            .unwrap(),
    );
    assert_eq!(Data::read(&ud).unwrap(), small);

    let list_ud = Value::UserData(
        lua.create_userdata(DataProxy::new(Arc::new(Data::List(vec![
            Data::Number(1.5),
            Data::Number(2.5),
        ]))))
        .unwrap(),
    );
    let vec = Vec::<f32>::read(&list_ud, &Cx::root(&NO_NAMES)).unwrap();
    assert_eq!(vec, vec![1.5, 2.5]);

    let map_ud = Value::UserData(
        lua.create_userdata(DataProxy::new(Arc::new(Data::map([
            ("a", Data::Integer(10)),
            ("b", Data::Integer(20)),
        ]))))
        .unwrap(),
    );
    let map = BTreeMap::<String, i64>::read(&map_ud, &Cx::root(&NO_NAMES)).unwrap();
    assert_eq!(
        map,
        BTreeMap::from([("a".to_owned(), 10), ("b".to_owned(), 20)])
    );

    // Oversized proxies must still be rejected by Data::read's budget.
    let huge = Data::List((0..20_000).map(Data::Integer).collect());
    let huge_ud = Value::UserData(lua.create_userdata(DataProxy::new(Arc::new(huge))).unwrap());
    let err = Data::read(&huge_ud).unwrap_err().to_string();
    assert!(err.contains("more than"), "unexpected error: {err}");
}

#[test]
fn to_lua_materializes_small_trees_and_proxies_large_ones() {
    // Small map stays a plain Luau table.
    let small = Data::map([("branch", Data::from("main"))]);
    let kind: String = eval_with_lazy(small, "return type(p)").unwrap();
    assert_eq!(kind, "table");

    // Large list is wrapped in a lazy proxy in O(1).
    let big_list = Data::List((1..=50_000).map(Data::Integer).collect());
    let (list_type, len, first, last): (String, usize, i64, i64) =
        eval_with_lazy(big_list, "return type(p), #p, p[1], p[50000]").unwrap();
    assert_eq!(list_type, "userdata");
    assert_eq!((len, first, last), (50_000, 1, 50_000));

    // Small outer map with a huge child stays a plain table (`type(mail) == "table"`),
    // while `mail.rows` is a lazy proxy and reading one small row materializes just that row.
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
    let (mail_type, folders_type, rows_type, row_type, row_subject): (
        String,
        String,
        String,
        String,
        String,
    ) = eval_with_lazy(
        mail,
        "return type(p), type(p.folder_tree), type(p.rows), type(p.rows[42000]), p.rows[42000].subject",
    )
    .unwrap();
    assert_eq!(mail_type, "table");
    assert_eq!(folders_type, "table");
    assert_eq!(rows_type, "userdata");
    assert_eq!(row_type, "table");
    assert_eq!(row_subject, "Row 42000");

    // Wide nested tree (40 x 40 = 1,600) stops materializing once EAGER_BUDGET is spent.
    let nested = Data::List(
        (0..40)
            .map(|i| Data::List((0..40).map(|j| Data::Integer(i * 40 + j)).collect()))
            .collect(),
    );
    let (outer_type, inner_type, sample): (String, String, i64) =
        eval_with_lazy(nested, "return type(p), type(p[1]), p[40][40]").unwrap();
    assert_eq!(outer_type, "table");
    assert_eq!(inner_type, "userdata");
    assert_eq!(sample, 39 * 40 + 39);
}
