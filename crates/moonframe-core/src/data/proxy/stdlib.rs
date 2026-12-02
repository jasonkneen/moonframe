//! Luau standard-library wrappers that make [`DataProxy`] transparent to
//! table-expecting helpers (`pairs`, `ipairs`, `next`, `unpack`, `raw*`,
//! `type`/`typeof`, `getmetatable`/`setmetatable`, and `table.*`).

use {
    super::{
        super::virtual_list::{VirtualList, VirtualRow},
        DataProxy, READ_ONLY_ERROR, usize_to_lua,
    },
    mlua::{FromLua, Function, Lua, LuaString, MultiValue, Table, Value},
};

fn is_proxy(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::UserData(ud)) if ud.is::<DataProxy>())
}

fn proxy_clone(value: Option<&Value>) -> Option<DataProxy> {
    let Value::UserData(ud) = value? else {
        return None;
    };
    ud.borrow::<DataProxy>().ok().map(|proxy| proxy.clone())
}

fn wrap_unpack(lua: &Lua, raw: Function) -> mlua::Result<Function> {
    lua.create_function(move |lua, args: MultiValue| {
        if let Some(Value::UserData(ud)) = args.front()
            && let Ok(proxy) = ud.borrow::<DataProxy>()
        {
            let start = match args.get(1) {
                None | Some(Value::Nil) => None,
                Some(val) => Some(i64::from_lua(val.clone(), lua)?),
            };
            let end = match args.get(2) {
                None | Some(Value::Nil) => None,
                Some(val) => Some(i64::from_lua(val.clone(), lua)?),
            };
            return proxy.unpack(lua, start, end);
        }
        raw.call::<MultiValue>(args)
    })
}

fn wrap_type(lua: &Lua, raw: Function) -> mlua::Result<Function> {
    lua.create_function(move |lua, args: MultiValue| {
        if is_proxy(args.front()) {
            return lua.create_string("table").map(Value::String);
        }
        raw.call::<Value>(args)
    })
}

/// Wraps Luau's table-oriented global and `table.*` functions before
/// evaluating the prelude or sandboxing so they seamlessly accept
/// [`DataProxy`] values while delegating plain tables to the built-ins.
pub(crate) fn install(lua: &Lua, memory_limit: usize) -> mlua::Result<()> {
    super::budget::install(lua, memory_limit);
    let globals = lua.globals();
    install_globals(lua, &globals)?;
    install_table(lua, &globals, memory_limit)?;
    Ok(())
}

fn install_globals(lua: &Lua, globals: &Table) -> mlua::Result<()> {
    let raw_pairs: Function = globals.get("pairs")?;
    let pairs = lua.create_function(move |lua, value: Value| {
        if let Value::UserData(ud) = &value {
            if let Ok(proxy) = ud.borrow::<DataProxy>() {
                return proxy.pairs(lua);
            }
            if let Ok(list) = ud.borrow::<VirtualList>() {
                return list.pairs(lua);
            }
            if let Ok(row) = ud.borrow::<VirtualRow>() {
                return row.pairs(lua);
            }
        }
        raw_pairs.call::<(Function, Value, Value)>(value)
    })?;
    globals.raw_set("pairs", pairs)?;

    let raw_ipairs: Function = globals.get("ipairs")?;
    let ipairs = lua.create_function(move |lua, value: Value| {
        if let Value::UserData(ud) = &value {
            if let Ok(proxy) = ud.borrow::<DataProxy>() {
                return proxy.ipairs(lua);
            }
            if let Ok(list) = ud.borrow::<VirtualList>() {
                return list.ipairs(lua);
            }
            if let Ok(row) = ud.borrow::<VirtualRow>() {
                return row.ipairs(lua);
            }
        }
        raw_ipairs.call::<(Function, Value, Value)>(value)
    })?;
    globals.raw_set("ipairs", ipairs)?;

    let raw_next: Function = globals.get("next")?;
    let next = lua.create_function(move |lua, (value, key): (Value, Value)| {
        if let Value::UserData(ud) = &value {
            if let Ok(proxy) = ud.borrow::<DataProxy>() {
                return proxy.next(lua, key);
            }
            if let Ok(list) = ud.borrow::<VirtualList>() {
                return list.next(lua, key);
            }
        }
        raw_next.call::<(Value, Value)>((value, key))
    })?;
    globals.raw_set("next", next)?;

    if let Some(raw_unpack) = globals.get::<Option<Function>>("unpack")? {
        globals.raw_set("unpack", wrap_unpack(lua, raw_unpack)?)?;
    }

    if let Some(raw_rawget) = globals.get::<Option<Function>>("rawget")? {
        let rawget = lua.create_function(move |lua, args: MultiValue| {
            if let Some(Value::UserData(ud)) = args.front()
                && let Ok(proxy) = ud.borrow::<DataProxy>()
            {
                let Some(key) = args.get(1) else {
                    return Err(mlua::Error::RuntimeError(
                        "missing argument #2 to 'rawget'".to_owned(),
                    ));
                };
                return proxy.index(lua, key);
            }
            raw_rawget.call::<Value>(args)
        })?;
        globals.raw_set("rawget", rawget)?;
    }

    if let Some(raw_rawlen) = globals.get::<Option<Function>>("rawlen")? {
        let rawlen = lua.create_function(move |_, args: MultiValue| {
            if let Some(Value::UserData(ud)) = args.front() {
                if let Ok(proxy) = ud.borrow::<DataProxy>() {
                    return Ok(usize_to_lua(proxy.len()));
                }
                if let Ok(list) = ud.borrow::<VirtualList>() {
                    return Ok(usize_to_lua(list.len()));
                }
            }
            raw_rawlen.call::<Value>(args)
        })?;
        globals.raw_set("rawlen", rawlen)?;
    }

    if let Some(raw_rawset) = globals.get::<Option<Function>>("rawset")? {
        let rawset = lua.create_function(move |_, args: MultiValue| {
            if is_proxy(args.front()) {
                return Err(mlua::Error::RuntimeError(READ_ONLY_ERROR.to_owned()));
            }
            raw_rawset.call::<Value>(args)
        })?;
        globals.raw_set("rawset", rawset)?;
    }

    if let Some(raw_rawequal) = globals.get::<Option<Function>>("rawequal")? {
        let rawequal = lua.create_function(move |_, args: MultiValue| {
            if let (Some(Value::UserData(a)), Some(Value::UserData(b))) =
                (args.front(), args.get(1))
                && let (Ok(pa), Ok(pb)) = (a.borrow::<DataProxy>(), b.borrow::<DataProxy>())
            {
                return Ok(Value::Boolean(pa.ptr_eq(&pb)));
            }
            raw_rawequal.call::<Value>(args)
        })?;
        globals.raw_set("rawequal", rawequal)?;
    }

    if let Some(raw_getmt) = globals.get::<Option<Function>>("getmetatable")? {
        let getmt = lua.create_function(move |_, args: MultiValue| {
            if is_proxy(args.front()) {
                return Ok(Value::Nil);
            }
            raw_getmt.call::<Value>(args)
        })?;
        globals.raw_set("getmetatable", getmt)?;
    }

    if let Some(raw_setmt) = globals.get::<Option<Function>>("setmetatable")? {
        let setmt = lua.create_function(move |_, args: MultiValue| {
            if is_proxy(args.front()) {
                return Err(mlua::Error::RuntimeError(READ_ONLY_ERROR.to_owned()));
            }
            raw_setmt.call::<Value>(args)
        })?;
        globals.raw_set("setmetatable", setmt)?;
    }

    if let Some(raw_type) = globals.get::<Option<Function>>("type")? {
        globals.raw_set("type", wrap_type(lua, raw_type)?)?;
    }

    if let Some(raw_typeof) = globals.get::<Option<Function>>("typeof")? {
        globals.raw_set("typeof", wrap_type(lua, raw_typeof)?)?;
    }

    Ok(())
}

fn install_table(lua: &Lua, globals: &Table, memory_limit: usize) -> mlua::Result<()> {
    let orig_table: Table = globals.get("table")?;
    let table = lua.create_table()?;
    for pair in orig_table.pairs::<Value, Value>() {
        let (key, value) = pair?;
        table.raw_set(key, value)?;
    }

    let raw_clone: Function = orig_table.get("clone")?;
    let clone = lua.create_function(move |lua, value: Value| {
        if let Value::UserData(ud) = &value
            && let Ok(proxy) = ud.borrow::<DataProxy>()
        {
            return proxy.shallow_clone(lua).map(Value::Table);
        }
        raw_clone.call::<Value>(value)
    })?;
    table.raw_set("clone", clone)?;

    let raw_concat: Function = orig_table.get("concat")?;
    let concat = lua.create_function(move |lua, args: MultiValue| {
        if let Some(Value::UserData(ud)) = args.front()
            && let Ok(proxy) = ud.borrow::<DataProxy>()
        {
            let sep = match args.get(1) {
                None | Some(Value::Nil) => None,
                Some(val) => Some(LuaString::from_lua(val.clone(), lua)?),
            };
            let start = match args.get(2) {
                None | Some(Value::Nil) => None,
                Some(val) => Some(i64::from_lua(val.clone(), lua)?),
            };
            let end = match args.get(3) {
                None | Some(Value::Nil) => None,
                Some(val) => Some(i64::from_lua(val.clone(), lua)?),
            };
            let sep_bytes = sep.as_ref().map(LuaString::as_bytes);
            return proxy
                .concat(
                    lua,
                    sep_bytes.as_deref().unwrap_or(&[]),
                    start,
                    end,
                    memory_limit,
                )
                .map(Value::String);
        }
        raw_concat.call::<Value>(args)
    })?;
    table.raw_set("concat", concat)?;

    let raw_find: Function = orig_table.get("find")?;
    let find = lua.create_function(
        move |lua, (value, needle, init): (Value, Value, Option<i64>)| {
            if let Value::UserData(ud) = &value
                && let Ok(proxy) = ud.borrow::<DataProxy>()
            {
                return Ok(proxy
                    .find(lua, &needle, init)?
                    .map(usize_to_lua)
                    .unwrap_or(Value::Nil));
            }
            raw_find.call::<Value>((value, needle, init))
        },
    )?;
    table.raw_set("find", find)?;

    if let Some(raw_unpack) = orig_table.get::<Option<Function>>("unpack")? {
        table.raw_set("unpack", wrap_unpack(lua, raw_unpack)?)?;
    }

    if let Some(raw_move) = orig_table.get::<Option<Function>>("move")? {
        let move_fn = lua.create_function(move |lua, args: MultiValue| {
            if let Some(Value::UserData(ud)) = args.front()
                && let Ok(proxy) = ud.borrow::<DataProxy>()
            {
                let first = i64::from_lua(args.get(1).cloned().unwrap_or(Value::Nil), lua)?;
                let last = i64::from_lua(args.get(2).cloned().unwrap_or(Value::Nil), lua)?;
                let dest_start = i64::from_lua(args.get(3).cloned().unwrap_or(Value::Nil), lua)?;
                let dst = match args.get(4) {
                    None | Some(Value::Nil) => {
                        return Err(mlua::Error::RuntimeError(READ_ONLY_ERROR.to_owned()));
                    },
                    Some(val) if is_proxy(Some(val)) => {
                        return Err(mlua::Error::RuntimeError(READ_ONLY_ERROR.to_owned()));
                    },
                    Some(val) => Table::from_lua(val.clone(), lua)?,
                };
                proxy.move_to(lua, first, last, dest_start, &dst)?;
                return Ok(Value::Table(dst));
            }
            if is_proxy(args.get(4)) {
                return Err(mlua::Error::RuntimeError(READ_ONLY_ERROR.to_owned()));
            }
            raw_move.call::<Value>(args)
        })?;
        table.raw_set("move", move_fn)?;
    }

    if let Some(raw_isfrozen) = orig_table.get::<Option<Function>>("isfrozen")? {
        let isfrozen = lua.create_function(move |_, args: MultiValue| {
            if is_proxy(args.front()) {
                return Ok(Value::Boolean(true));
            }
            raw_isfrozen.call::<Value>(args)
        })?;
        table.raw_set("isfrozen", isfrozen)?;
    }

    if let Some(raw_freeze) = orig_table.get::<Option<Function>>("freeze")? {
        let freeze = lua.create_function(move |_, args: MultiValue| {
            if is_proxy(args.front()) {
                return Ok(args.front().cloned().unwrap_or(Value::Nil));
            }
            raw_freeze.call::<Value>(args)
        })?;
        table.raw_set("freeze", freeze)?;
    }

    if let Some(raw_getn) = orig_table.get::<Option<Function>>("getn")? {
        let getn = lua.create_function(move |_, args: MultiValue| {
            if let Some(Value::UserData(ud)) = args.front() {
                if let Ok(proxy) = ud.borrow::<DataProxy>() {
                    return Ok(usize_to_lua(proxy.len()));
                }
                if let Ok(list) = ud.borrow::<VirtualList>() {
                    return Ok(usize_to_lua(list.len()));
                }
            }
            raw_getn.call::<Value>(args)
        })?;
        table.raw_set("getn", getn)?;
    }

    if let Some(raw_maxn) = orig_table.get::<Option<Function>>("maxn")? {
        let maxn = lua.create_function(move |_, args: MultiValue| {
            if let Some(Value::UserData(ud)) = args.front()
                && let Ok(proxy) = ud.borrow::<DataProxy>()
            {
                return Ok(usize_to_lua(proxy.maxn()));
            }
            raw_maxn.call::<Value>(args)
        })?;
        table.raw_set("maxn", maxn)?;
    }

    if let Some(raw_foreach) = orig_table.get::<Option<Function>>("foreach")? {
        let foreach = lua.create_function(move |lua, args: MultiValue| {
            if let Some(proxy) = proxy_clone(args.front()) {
                let func = Function::from_lua(args.get(1).cloned().unwrap_or(Value::Nil), lua)?;
                return proxy.foreach(lua, &func);
            }
            raw_foreach.call::<Value>(args)
        })?;
        table.raw_set("foreach", foreach)?;
    }

    if let Some(raw_foreachi) = orig_table.get::<Option<Function>>("foreachi")? {
        let foreachi = lua.create_function(move |lua, args: MultiValue| {
            if let Some(proxy) = proxy_clone(args.front()) {
                let func = Function::from_lua(args.get(1).cloned().unwrap_or(Value::Nil), lua)?;
                return proxy.foreachi(lua, &func);
            }
            raw_foreachi.call::<Value>(args)
        })?;
        table.raw_set("foreachi", foreachi)?;
    }

    for name in ["insert", "remove", "sort", "clear"] {
        if let Some(raw_mut) = orig_table.get::<Option<Function>>(name)? {
            let wrapped = lua.create_function(move |_, args: MultiValue| {
                if is_proxy(args.front()) {
                    return Err(mlua::Error::RuntimeError(READ_ONLY_ERROR.to_owned()));
                }
                raw_mut.call::<MultiValue>(args)
            })?;
            table.raw_set(name, wrapped)?;
        }
    }

    globals.raw_set("table", table)?;
    Ok(())
}
