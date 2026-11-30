//! Lazy read-only Luau proxy over an [`Arc<Data>`] subtree.
//!
//! Large `Data::List` and `Data::Map` values stay in Rust behind `Arc<Data>`
//! instead of being eagerly materialized into Luau tables on every render.
//! Small subtrees within [`EAGER_BUDGET`] materialize directly into plain Luau
//! tables; larger collections expose a read-only `UserData` proxy supporting
//! `__index`, `__newindex`, `__len`, `__iter`, `__eq`, `__tostring`, plus
//! `pairs`, `ipairs`, `next`, `table.clone`, and `table.concat`.

use {
    crate::Data,
    mlua::{
        AnyUserData, FromLua, Function, Lua, LuaString, MetaMethod, MultiValue, Table, UserData,
        UserDataMethods, Value,
    },
    std::{fmt::Write as _, ops::Bound, sync::Arc},
};

/// Maximum collection entries materialized eagerly in a single conversion
/// before switching to a lazy [`DataProxy`]. Small provider slices, built-in
/// `app` tables, and individual list rows stay plain Luau tables while large
/// collections (e.g. 50,000+ rows) are wrapped in O(1).
pub(crate) const EAGER_BUDGET: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Segment {
    Index(usize),
    Key(String),
}

/// A read-only handle to a `Data::List` or `Data::Map` inside an [`Arc<Data>`].
#[derive(Clone, Debug)]
pub(crate) struct DataProxy {
    root: Arc<Data>,
    path: Vec<Segment>,
}

impl DataProxy {
    /// Wraps `root` directly in a [`DataProxy`] without eager materialization.
    #[cfg(test)]
    pub(crate) fn new(root: Arc<Data>) -> Self {
        Self {
            root,
            path: Vec::new(),
        }
    }

    /// Resolves this proxy to the underlying [`Data`] node.
    pub(crate) fn data(&self) -> Option<&Data> {
        let mut current = self.root.as_ref();
        for segment in &self.path {
            current = match (current, segment) {
                (Data::List(items), Segment::Index(index)) => items.get(*index)?,
                (Data::Map(entries), Segment::Key(key)) => entries.get(key)?,
                _ => return None,
            };
        }
        Some(current)
    }

    fn child(&self, segment: Segment) -> Self {
        let mut path = Vec::with_capacity(self.path.len() + 1);
        path.extend_from_slice(&self.path);
        path.push(segment);
        Self {
            root: Arc::clone(&self.root),
            path,
        }
    }

    /// Converts a child `value` at `segment` into Luau using a fresh eager
    /// budget so reading one small row out of a huge list materializes only
    /// that row, while nested huge collections stay lazy proxies.
    fn child_to_lua(
        &self,
        lua: &Lua,
        value: &Data,
        segment: impl FnOnce() -> Segment,
    ) -> mlua::Result<Value> {
        match value {
            Data::List(_) | Data::Map(_) => {
                let child = self.child(segment());
                to_lua_budgeted(&child.root, &child.path, value, lua, EAGER_BUDGET)
            },
            scalar => scalar.to_lua(lua),
        }
    }

    /// Generalized / `pairs` iterator: `(next_fn, nil, nil)`.
    fn pairs(&self, lua: &Lua) -> mlua::Result<(Function, Value, Value)> {
        let proxy = self.clone();
        let next =
            lua.create_function(move |lua, (_state, prev): (Value, Value)| proxy.next(lua, prev))?;
        Ok((next, Value::Nil, Value::Nil))
    }

    /// Next `(key, value)` after `prev` for `pairs`, `__iter`, and `next`.
    fn next(&self, lua: &Lua, prev: Value) -> mlua::Result<(Value, Value)> {
        let Some(data) = self.data() else {
            return Ok((Value::Nil, Value::Nil));
        };
        match data {
            Data::List(items) => {
                let mut index = match prev {
                    Value::Nil => 1,
                    other => match lua_index(&other) {
                        Some(n) => n.saturating_add(1),
                        None => {
                            return Err(mlua::Error::RuntimeError(
                                "invalid key to 'next'".to_owned(),
                            ));
                        },
                    },
                };
                // Skip nil entries as Lua's `next` does.
                while let Some(item) = items.get(index - 1) {
                    if !matches!(item, Data::Nil) {
                        let value = self.child_to_lua(lua, item, || Segment::Index(index - 1))?;
                        let key = i64::try_from(index)
                            .map(Value::Integer)
                            .unwrap_or(Value::Number(index as f64));
                        return Ok((key, value));
                    }
                    index += 1;
                }
                Ok((Value::Nil, Value::Nil))
            },
            Data::Map(entries) => {
                let pair = match prev {
                    Value::Nil => entries.iter().find(|(_, v)| !matches!(v, Data::Nil)),
                    Value::String(prev_key) => {
                        let prev_key = prev_key.to_string_lossy();
                        entries
                            .range::<str, _>((Bound::Excluded(prev_key.as_str()), Bound::Unbounded))
                            .find(|(_, v)| !matches!(v, Data::Nil))
                    },
                    _ => {
                        return Err(mlua::Error::RuntimeError(
                            "invalid key to 'next'".to_owned(),
                        ));
                    },
                };
                let Some((key, value)) = pair else {
                    return Ok((Value::Nil, Value::Nil));
                };
                let lua_key = Value::String(lua.create_string(key)?);
                let lua_val = self.child_to_lua(lua, value, || Segment::Key(key.clone()))?;
                Ok((lua_key, lua_val))
            },
            _ => Ok((Value::Nil, Value::Nil)),
        }
    }

    /// `ipairs` iterator: 1-based over a `Data::List`, stopping at the first `nil`.
    fn ipairs(&self, lua: &Lua) -> mlua::Result<(Function, Value, Value)> {
        let proxy = self.clone();
        let next = lua.create_function(move |lua, (_state, prev): (Value, Value)| {
            let Some(Data::List(items)) = proxy.data() else {
                return Ok((Value::Nil, Value::Nil));
            };
            let prev_index = match prev {
                Value::Nil | Value::Integer(0) | Value::Number(0.0) => 0,
                other => match lua_index(&other) {
                    Some(n) => n,
                    None => return Ok((Value::Nil, Value::Nil)),
                },
            };
            let next_index = prev_index + 1;
            let Some(item) = items.get(next_index - 1) else {
                return Ok((Value::Nil, Value::Nil));
            };
            if matches!(item, Data::Nil) {
                return Ok((Value::Nil, Value::Nil));
            }
            let value = proxy.child_to_lua(lua, item, || Segment::Index(next_index - 1))?;
            let key = i64::try_from(next_index)
                .map(Value::Integer)
                .unwrap_or(Value::Number(next_index as f64));
            Ok((key, value))
        })?;
        Ok((next, Value::Nil, Value::Integer(0)))
    }

    /// Shallow-clones this proxy into a fresh mutable Luau table (`table.clone`).
    /// Large nested children remain lazy [`DataProxy`] values so cloning an
    /// outer collection never eagerly materializes huge nested subtrees.
    fn shallow_clone(&self, lua: &Lua) -> mlua::Result<Table> {
        let Some(data) = self.data() else {
            return lua.create_table();
        };
        match data {
            Data::List(items) => {
                let table = lua.create_table_with_capacity(items.len(), 0)?;
                for (index, item) in items.iter().enumerate() {
                    if matches!(item, Data::Nil) {
                        continue;
                    }
                    let value = self.child_to_lua(lua, item, || Segment::Index(index))?;
                    table.raw_set(index + 1, value)?;
                }
                Ok(table)
            },
            Data::Map(entries) => {
                let non_nil = entries.values().filter(|v| !matches!(v, Data::Nil)).count();
                let table = lua.create_table_with_capacity(0, non_nil)?;
                for (key, value) in entries {
                    if matches!(value, Data::Nil) {
                        continue;
                    }
                    let lua_val = self.child_to_lua(lua, value, || Segment::Key(key.clone()))?;
                    table.raw_set(key.as_str(), lua_val)?;
                }
                Ok(table)
            },
            _ => lua.create_table(),
        }
    }

    /// `table.concat(proxy, sep?, i?, j?)` for a proxied `Data::List`.
    fn concat(
        &self,
        lua: &Lua,
        sep: &[u8],
        start: Option<i64>,
        end: Option<i64>,
        memory_limit: usize,
    ) -> mlua::Result<LuaString> {
        let items: &[Data] = match self.data() {
            Some(Data::List(items)) => items,
            _ => &[],
        };
        let first = start.unwrap_or(1);
        let last = end.unwrap_or(items.len() as i64);
        if first > last {
            return lua.create_string([]);
        }
        // Pass 1: validate every element and compute the exact output byte
        // length with checked arithmetic before allocating, enforcing the VM's
        // remaining memory budget so concatenation cannot allocate outside
        // Luau's memory limit.
        let remaining = memory_limit.saturating_sub(lua.used_memory());
        let mut total_bytes: usize = 0;
        let mut num_buf = String::with_capacity(32);
        for index in first..=last {
            if index > first {
                total_bytes = total_bytes
                    .checked_add(sep.len())
                    .filter(|&n| n <= remaining)
                    .ok_or_else(|| mlua::Error::MemoryError("not enough memory".to_owned()))?;
            }
            let item = usize::try_from(index)
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|at| items.get(at));
            let elem_len = match item {
                Some(Data::String(text)) => text.len(),
                Some(Data::Integer(number)) => {
                    num_buf.clear();
                    let _ = write!(num_buf, "{number}");
                    num_buf.len()
                },
                Some(Data::Number(number)) => {
                    num_buf.clear();
                    let _ = write!(num_buf, "{number}");
                    num_buf.len()
                },
                other => {
                    let kind = match other {
                        None | Some(Data::Nil) => "nil",
                        Some(Data::Bool(_)) => "boolean",
                        Some(Data::List(_) | Data::Map(_)) => "table",
                        _ => "value",
                    };
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid value ({kind}) at index {index} in table for 'concat'"
                    )));
                },
            };
            total_bytes = total_bytes
                .checked_add(elem_len)
                .filter(|&n| n <= remaining)
                .ok_or_else(|| mlua::Error::MemoryError("not enough memory".to_owned()))?;
        }
        // Pass 2: assemble raw bytes so non-UTF-8 separators survive unchanged.
        let mut out = Vec::new();
        out.try_reserve_exact(total_bytes)
            .map_err(|_| mlua::Error::MemoryError("not enough memory".to_owned()))?;
        for index in first..=last {
            if index > first {
                out.extend_from_slice(sep);
            }
            let at = usize::try_from(index).unwrap_or(1) - 1;
            match &items[at] {
                Data::String(text) => out.extend_from_slice(text.as_bytes()),
                Data::Integer(number) => {
                    num_buf.clear();
                    let _ = write!(num_buf, "{number}");
                    out.extend_from_slice(num_buf.as_bytes());
                },
                Data::Number(number) => {
                    num_buf.clear();
                    let _ = write!(num_buf, "{number}");
                    out.extend_from_slice(num_buf.as_bytes());
                },
                _ => unreachable!("validated in pass 1"),
            }
        }
        lua.create_string(&out)
    }

    /// `table.find(proxy, needle, init?)` for a proxied `Data::List`.
    fn find(&self, needle: &Value, init: Option<i64>) -> Option<usize> {
        let Data::List(items) = self.data()? else {
            return None;
        };
        let start = usize::try_from(init.unwrap_or(1).max(1)).ok()?;
        let from = start.saturating_sub(1);
        for (offset, item) in items.get(from..)?.iter().enumerate() {
            if matches_lua(item, needle) {
                return Some(from + offset + 1);
            }
        }
        None
    }
}

fn matches_lua(data: &Data, value: &Value) -> bool {
    match (data, value) {
        (Data::Nil, Value::Nil) => true,
        (Data::Bool(a), Value::Boolean(b)) => a == b,
        (Data::Integer(a), Value::Integer(b)) => a == b,
        (Data::Integer(a), Value::Number(b)) => (*a as f64) == *b,
        (Data::Number(a), Value::Number(b)) => a == b,
        (Data::Number(a), Value::Integer(b)) => *a == (*b as f64),
        (Data::String(a), Value::String(b)) => a.as_bytes() == &b.as_bytes()[..],
        (Data::List(_) | Data::Map(_), Value::UserData(ud)) => ud
            .borrow::<DataProxy>()
            .ok()
            .and_then(|proxy| proxy.data().map(|target| std::ptr::eq(data, target)))
            .unwrap_or(false),
        _ => false,
    }
}

/// Exposes `data` to Luau, eagerly materializing small subtrees up to
/// [`EAGER_BUDGET`] entries and wrapping anything larger in a lazy read-only
/// [`DataProxy`] in O(1).
pub(crate) fn to_lua(data: &Arc<Data>, lua: &Lua) -> mlua::Result<Value> {
    to_lua_budgeted(data, &[], data.as_ref(), lua, EAGER_BUDGET)
}

fn collection_len(data: &Data) -> Option<usize> {
    match data {
        Data::List(items) => Some(items.len()),
        Data::Map(entries) => Some(entries.len()),
        _ => None,
    }
}

/// Splits `remaining` evenly across child collections that could fit within
/// `remaining`, so an earlier large sibling never starves a later small
/// sibling and materialization is independent of key order while staying
/// bounded by [`EAGER_BUDGET`] in total.
fn per_child_budget<'a>(children: impl IntoIterator<Item = &'a Data>, remaining: usize) -> usize {
    let eligible = children
        .into_iter()
        .filter(|child| collection_len(child).is_some_and(|len| len <= remaining))
        .count();
    remaining.checked_div(eligible).unwrap_or(0)
}

fn to_lua_budgeted(
    root: &Arc<Data>,
    path: &[Segment],
    data: &Data,
    lua: &Lua,
    budget: usize,
) -> mlua::Result<Value> {
    match data {
        Data::Nil => Ok(Value::Nil),
        Data::Bool(value) => Ok(Value::Boolean(*value)),
        Data::Integer(value) => Ok(Value::Integer(*value)),
        Data::Number(value) => Ok(Value::Number(*value)),
        Data::String(value) => Ok(Value::String(lua.create_string(value)?)),
        Data::List(items) => {
            if items.len() > budget {
                return Ok(Value::UserData(lua.create_userdata(DataProxy {
                    root: Arc::clone(root),
                    path: path.to_vec(),
                })?));
            }
            let remaining = budget - items.len();
            let child_budget = per_child_budget(items.iter(), remaining);
            let table = lua.create_table_with_capacity(items.len(), 0)?;
            let mut child_path = Vec::with_capacity(path.len() + 1);
            child_path.extend_from_slice(path);
            for (index, item) in items.iter().enumerate() {
                if matches!(item, Data::Nil) {
                    continue;
                }
                child_path.push(Segment::Index(index));
                let value = to_lua_budgeted(root, &child_path, item, lua, child_budget)?;
                child_path.pop();
                table.raw_set(index + 1, value)?;
            }
            Ok(Value::Table(table))
        },
        Data::Map(entries) => {
            if entries.len() > budget {
                return Ok(Value::UserData(lua.create_userdata(DataProxy {
                    root: Arc::clone(root),
                    path: path.to_vec(),
                })?));
            }
            let remaining = budget - entries.len();
            let child_budget = per_child_budget(entries.values(), remaining);
            let non_nil = entries.values().filter(|v| !matches!(v, Data::Nil)).count();
            let table = lua.create_table_with_capacity(0, non_nil)?;
            let mut child_path = Vec::with_capacity(path.len() + 1);
            child_path.extend_from_slice(path);
            for (key, value) in entries {
                if matches!(value, Data::Nil) {
                    continue;
                }
                child_path.push(Segment::Key(key.clone()));
                let lua_val = to_lua_budgeted(root, &child_path, value, lua, child_budget)?;
                child_path.pop();
                table.raw_set(key.as_str(), lua_val)?;
            }
            Ok(Value::Table(table))
        },
    }
}

/// Converts a Luau numeric index (`>= 1`, whole) into a 1-based `usize`.
fn lua_index(key: &Value) -> Option<usize> {
    match key {
        Value::Integer(index) => usize::try_from(*index).ok().filter(|&n| n >= 1),
        Value::Number(number)
            if number.is_finite()
                && number.fract() == 0.0
                && *number >= 1.0
                && *number <= usize::MAX as f64 =>
        {
            Some(*number as usize)
        },
        _ => None,
    }
}

impl UserData for DataProxy {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| {
            let Some(data) = this.data() else {
                return Ok(Value::Nil);
            };
            match (data, &key) {
                (Data::List(items), key) => {
                    let Some(index) = lua_index(key) else {
                        return Ok(Value::Nil);
                    };
                    let Some(item) = index.checked_sub(1).and_then(|at| items.get(at)) else {
                        return Ok(Value::Nil);
                    };
                    this.child_to_lua(lua, item, || Segment::Index(index - 1))
                },
                (Data::Map(entries), Value::String(name)) => {
                    let name = name.to_string_lossy();
                    let Some(value) = entries.get(&name) else {
                        return Ok(Value::Nil);
                    };
                    this.child_to_lua(lua, value, || Segment::Key(name))
                },
                _ => Ok(Value::Nil),
            }
        });

        methods.add_meta_method(
            MetaMethod::NewIndex,
            |_, _, (_key, _value): (Value, Value)| -> mlua::Result<()> {
                Err(mlua::Error::RuntimeError(
                    "cannot modify read-only app data".to_owned(),
                ))
            },
        );

        methods.add_meta_method(MetaMethod::Len, |_, this, ()| {
            Ok(match this.data() {
                Some(Data::List(items)) => items.len(),
                _ => 0,
            })
        });

        methods.add_meta_method(MetaMethod::Iter, |lua, this, ()| this.pairs(lua));

        methods.add_meta_method(MetaMethod::Eq, |_, this, other: AnyUserData| {
            let Ok(other) = other.borrow::<Self>() else {
                return Ok(false);
            };
            Ok(match (this.data(), other.data()) {
                (Some(a), Some(b)) => std::ptr::eq(a, b),
                _ => false,
            })
        });

        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(match this.data() {
                Some(Data::List(items)) => format!("app.list[{}]", items.len()),
                Some(Data::Map(entries)) => format!("app.map{{{}}}", entries.len()),
                _ => "app.data".to_owned(),
            })
        });
    }
}

/// Wraps Luau's `pairs`, `ipairs`, `next`, `table.clone`, and `table.concat`
/// before sandboxing so they seamlessly accept [`DataProxy`] userdata while
/// delegating plain tables to the built-in functions.
pub(crate) fn install(lua: &Lua, memory_limit: usize) -> mlua::Result<()> {
    let globals = lua.globals();

    let raw_pairs: Function = globals.get("pairs")?;
    let pairs = lua.create_function(move |lua, value: Value| {
        if let Value::UserData(ud) = &value
            && let Ok(proxy) = ud.borrow::<DataProxy>()
        {
            return proxy.pairs(lua);
        }
        raw_pairs.call::<(Function, Value, Value)>(value)
    })?;
    globals.raw_set("pairs", pairs)?;

    let raw_ipairs: Function = globals.get("ipairs")?;
    let ipairs = lua.create_function(move |lua, value: Value| {
        if let Value::UserData(ud) = &value
            && let Ok(proxy) = ud.borrow::<DataProxy>()
        {
            return proxy.ipairs(lua);
        }
        raw_ipairs.call::<(Function, Value, Value)>(value)
    })?;
    globals.raw_set("ipairs", ipairs)?;

    let raw_next: Function = globals.get("next")?;
    let next = lua.create_function(move |lua, (value, key): (Value, Value)| {
        if let Value::UserData(ud) = &value
            && let Ok(proxy) = ud.borrow::<DataProxy>()
        {
            return proxy.next(lua, key);
        }
        raw_next.call::<(Value, Value)>((value, key))
    })?;
    globals.raw_set("next", next)?;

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
        move |_, (value, needle, init): (Value, Value, Option<i64>)| {
            if let Value::UserData(ud) = &value
                && let Ok(proxy) = ud.borrow::<DataProxy>()
            {
                return Ok(proxy
                    .find(&needle, init)
                    .map(|idx| {
                        i64::try_from(idx)
                            .map(Value::Integer)
                            .unwrap_or(Value::Number(idx as f64))
                    })
                    .unwrap_or(Value::Nil));
            }
            raw_find.call::<Value>((value, needle, init))
        },
    )?;
    table.raw_set("find", find)?;

    globals.raw_set("table", table)?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "proxy/tests.rs"]
mod tests;
