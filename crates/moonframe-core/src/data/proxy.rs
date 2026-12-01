//! Lazy read-only Luau proxy over a [`SharedData`] subtree.
//!
//! Large `Data::List` and `Data::Map` values stay in Rust behind [`SharedData`]
//! instead of being eagerly materialized into Luau tables on every render.
//! Small subtrees within [`EAGER_BUDGET`] materialize directly into plain Luau
//! tables; larger collections expose a read-only `UserData` proxy supporting
//! `__index`, `__newindex`, `__len`, `__iter`, `__eq`, `__tostring`, plus
//! proxy-aware Luau stdlib wrappers installed via [`install`].

// keep-sorted start
pub(super) mod budget;
mod cache;
mod stdlib;
// keep-sorted end

pub(crate) use stdlib::install;

use {
    self::budget::RootLease,
    super::{SharedData, virtual_list::VirtualList},
    crate::Data,
    mlua::{
        AnyUserData, Function, Lua, LuaString, MetaMethod, MultiValue, Table, UserData,
        UserDataMethods, Value,
    },
    std::{fmt::Write as _, ops::Bound, sync::Arc},
};

/// Maximum collection entries materialized eagerly in a single conversion
/// before switching to a lazy [`DataProxy`]. Small provider slices, built-in
/// `app` tables, and individual list rows stay plain Luau tables while large
/// collections (e.g. 50,000+ rows) are wrapped in O(1).
pub(crate) const EAGER_BUDGET: usize = 64;

pub(super) const READ_ONLY_ERROR: &str = "cannot modify read-only app data";

/// Upper bound on values returned by `table.unpack` / `unpack` on a
/// [`DataProxy`], matching Luau's stack limit (`LUAI_MAXCSTACK = 8000`) and
/// preventing unbounded Rust allocations before returning to Luau.
const MAX_UNPACK: usize = 7999;

/// Maximum element span copied directly in `table.move`; wider sparse ranges
/// clear only matching keys in `dst` and copy only in-bounds entries of `self`.
const MOVE_DIRECT_LIMIT: i128 = 65_536;

pub(super) fn usize_to_lua(value: usize) -> Value {
    i64::try_from(value)
        .map(Value::Integer)
        .unwrap_or(Value::Number(value as f64))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Segment {
    Index(usize),
    Key(String),
}

/// A read-only handle to a `Data::List` or `Data::Map` inside a [`SharedData`].
#[derive(Clone, Debug)]
pub(crate) struct DataProxy {
    // Declared before `root` so dropping a proxy removes its lease entry while
    // `root`'s address is still live and pinned.
    lease: Arc<RootLease>,
    root: SharedData,
    path: Vec<Segment>,
}

impl DataProxy {
    /// Wraps `root` directly in a [`DataProxy`] without eager materialization.
    #[cfg(test)]
    pub(crate) fn new(lua: &Lua, root: SharedData) -> mlua::Result<Self> {
        let lease = budget::acquire_root(lua, &root)?;
        Ok(Self {
            lease,
            root,
            path: Vec::new(),
        })
    }

    /// Resolves this proxy to the underlying [`Data`] node.
    pub(crate) fn data(&self) -> Option<&Data> {
        let mut current = self.root.as_data();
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
            lease: Arc::clone(&self.lease),
            root: self.root.clone(),
            path,
        }
    }

    /// Converts a child `value` at `segment` into Luau using a fresh eager
    /// budget so reading one small row out of a huge list materializes only
    /// that row, while nested huge collections stay lazy proxies. Non-scalar
    /// children are weakly cached per root so repeated reads return the exact
    /// same Luau reference while still letting GC collect unreferenced rows.
    /// Materialized tables are recursively frozen before caching so no render
    /// can mutate a shared cached row across renders.
    fn child_to_lua(
        &self,
        lua: &Lua,
        value: &Data,
        segment: impl FnOnce() -> Segment,
    ) -> mlua::Result<Value> {
        match value {
            Data::List(_) | Data::Map(_) => {
                if let Some(cached) = cache::get(lua, &self.lease, value)? {
                    return Ok(cached);
                }
                let child = self.child(segment());
                let converted = to_lua_budgeted(
                    &child.root,
                    Some(&child.lease),
                    &child.path,
                    value,
                    lua,
                    EAGER_BUDGET,
                )?;
                if let Value::Table(table) = &converted {
                    freeze_table_recursive(table)?;
                }
                cache::put(lua, &self.lease, value, &converted)?;
                Ok(converted)
            },
            Data::VirtualList(list) => {
                if let Some(cached) = cache::get(lua, &self.lease, value)? {
                    return Ok(cached);
                }
                let converted = list.to_lua(lua)?;
                cache::put(lua, &self.lease, value, &converted)?;
                Ok(converted)
            },
            scalar => scalar.to_lua(lua),
        }
    }

    /// Reads `key` out of this proxy (`__index` and `rawget`).
    pub(super) fn index(&self, lua: &Lua, key: &Value) -> mlua::Result<Value> {
        let Some(data) = self.data() else {
            return Ok(Value::Nil);
        };
        match (data, key) {
            (Data::List(items), key) => {
                let Some(index) = lua_index(key) else {
                    return Ok(Value::Nil);
                };
                let Some(item) = index.checked_sub(1).and_then(|at| items.get(at)) else {
                    return Ok(Value::Nil);
                };
                self.child_to_lua(lua, item, || Segment::Index(index - 1))
            },
            (Data::Map(entries), Value::String(name)) => {
                let name = name.to_string_lossy();
                let Some(value) = entries.get(&name) else {
                    return Ok(Value::Nil);
                };
                self.child_to_lua(lua, value, || Segment::Key(name))
            },
            _ => Ok(Value::Nil),
        }
    }

    /// List length for `__len`, `rawlen`, and `table.getn` (`0` for maps).
    pub(super) fn len(&self) -> usize {
        match self.data() {
            Some(Data::List(items)) => items.len(),
            _ => 0,
        }
    }

    /// Highest positive integer key with a non-nil value (`table.maxn`).
    pub(super) fn maxn(&self) -> usize {
        match self.data() {
            Some(Data::List(items)) => items
                .iter()
                .rposition(|item| !matches!(item, Data::Nil))
                .map_or(0, |index| index + 1),
            _ => 0,
        }
    }

    /// Whether two proxies point to the exact same [`Data`] node in memory.
    pub(super) fn ptr_eq(&self, other: &Self) -> bool {
        match (self.data(), other.data()) {
            (Some(a), Some(b)) => std::ptr::eq(a, b),
            _ => false,
        }
    }

    /// Generalized / `pairs` iterator: `(next_fn, nil, nil)`.
    pub(super) fn pairs(&self, lua: &Lua) -> mlua::Result<(Function, Value, Value)> {
        let proxy = self.clone();
        let next =
            lua.create_function(move |lua, (_state, prev): (Value, Value)| proxy.next(lua, prev))?;
        Ok((next, Value::Nil, Value::Nil))
    }

    /// Next `(key, value)` after `prev` for `pairs`, `__iter`, and `next`.
    pub(super) fn next(&self, lua: &Lua, prev: Value) -> mlua::Result<(Value, Value)> {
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
    pub(super) fn ipairs(&self, lua: &Lua) -> mlua::Result<(Function, Value, Value)> {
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
    pub(super) fn shallow_clone(&self, lua: &Lua) -> mlua::Result<Table> {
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
    pub(super) fn concat(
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
        let used = lua
            .used_memory()
            .saturating_add(budget::retained_bytes(lua));
        let remaining = memory_limit.saturating_sub(used);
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
                        Some(Data::VirtualList(_)) => "userdata",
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
    pub(super) fn find(
        &self,
        lua: &Lua,
        needle: &Value,
        init: Option<i64>,
    ) -> mlua::Result<Option<usize>> {
        let Some(Data::List(items)) = self.data() else {
            return Ok(None);
        };
        let Some(start) = usize::try_from(init.unwrap_or(1).max(1)).ok() else {
            return Ok(None);
        };
        let from = start.saturating_sub(1);
        if from >= items.len() {
            return Ok(None);
        }
        match needle {
            Value::Table(_) => {
                let Some(target) = cache::lookup_ptr(lua, &self.lease, needle)? else {
                    return Ok(None);
                };
                Ok(index_in_slice(items, target, from))
            },
            Value::UserData(ud) => {
                if let Ok(other) = ud.borrow::<Self>() {
                    let Some(target) = other.data() else {
                        return Ok(None);
                    };
                    return Ok(index_in_slice(items, target, from));
                }
                if let Ok(other) = ud.borrow::<VirtualList>() {
                    for (offset, item) in items[from..].iter().enumerate() {
                        if matches!(item, Data::VirtualList(list) if list == &other.0) {
                            return Ok(Some(from + offset + 1));
                        }
                    }
                }
                Ok(None)
            },
            Value::Nil
            | Value::Boolean(_)
            | Value::Integer(_)
            | Value::Number(_)
            | Value::String(_) => {
                for (offset, item) in items[from..].iter().enumerate() {
                    if matches_lua(item, needle) {
                        return Ok(Some(from + offset + 1));
                    }
                }
                Ok(None)
            },
            _ => Ok(None),
        }
    }

    /// `table.unpack(proxy, i?, j?)` and global `unpack(proxy, i?, j?)`.
    pub(super) fn unpack(
        &self,
        lua: &Lua,
        start: Option<i64>,
        end: Option<i64>,
    ) -> mlua::Result<MultiValue> {
        let items: &[Data] = match self.data() {
            Some(Data::List(items)) => items,
            _ => &[],
        };
        let first = start.unwrap_or(1);
        let last = end.unwrap_or(items.len() as i64);
        if first > last {
            return Ok(MultiValue::new());
        }
        let count = (last as i128) - (first as i128) + 1;
        if count > MAX_UNPACK as i128 {
            return Err(mlua::Error::RuntimeError(
                "too many results to unpack".to_owned(),
            ));
        }
        let mut out = MultiValue::with_capacity(count as usize);
        for index in first..=last {
            let value = match usize::try_from(index)
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|at| items.get(at).map(|item| (at, item)))
            {
                Some((at, item)) => self.child_to_lua(lua, item, || Segment::Index(at))?,
                None => Value::Nil,
            };
            out.push_back(value);
        }
        Ok(out)
    }

    /// Copies entries `first..=last` into `dst` starting at `dest_start`
    /// (`table.move(proxy, a, b, t, dst)`).
    pub(super) fn move_to(
        &self,
        lua: &Lua,
        first: i64,
        last: i64,
        dest_start: i64,
        dst: &Table,
    ) -> mlua::Result<()> {
        if dst.is_readonly() {
            return Err(mlua::Error::RuntimeError(
                "attempt to modify a readonly table".to_owned(),
            ));
        }
        if first > last {
            return Ok(());
        }
        let count = (last as i128) - (first as i128) + 1;
        if count > i32::MAX as i128 {
            return Err(mlua::Error::RuntimeError(
                "too many elements to move".to_owned(),
            ));
        }
        let Some(dest_end) = (dest_start as i128)
            .checked_add(count - 1)
            .and_then(|n| i64::try_from(n).ok())
        else {
            return Err(mlua::Error::RuntimeError(
                "destination wrap around".to_owned(),
            ));
        };
        let items: &[Data] = match self.data() {
            Some(Data::List(items)) => items,
            _ => &[],
        };
        if count <= MOVE_DIRECT_LIMIT {
            for offset in 0..count {
                let src_idx = first + offset as i64;
                let dst_idx = dest_start + offset as i64;
                let value = match usize::try_from(src_idx)
                    .ok()
                    .and_then(|n| n.checked_sub(1))
                    .and_then(|at| items.get(at).map(|item| (at, item)))
                {
                    Some((at, item)) => self.child_to_lua(lua, item, || Segment::Index(at))?,
                    None => Value::Nil,
                };
                dst.raw_set(dst_idx, value)?;
            }
            return Ok(());
        }
        // Wide sparse range: clear only existing integer keys in `dst` within
        // `dest_start..=dest_end`, then copy only in-bounds entries of `items`.
        let mut to_clear = Vec::new();
        for pair in dst.pairs::<Value, Value>() {
            let (key, _) = pair?;
            let int_key = match key {
                Value::Integer(n) => Some(n),
                Value::Number(f)
                    if f.is_finite()
                        && f.fract() == 0.0
                        && f >= i64::MIN as f64
                        && f < -(i64::MIN as f64) =>
                {
                    Some(f as i64)
                },
                _ => None,
            };
            if let Some(k) = int_key
                && k >= dest_start
                && k <= dest_end
            {
                to_clear.push(key);
            }
        }
        for key in to_clear {
            dst.raw_set(key, Value::Nil)?;
        }
        let lo = first.max(1);
        let hi = last.min(items.len() as i64);
        if lo <= hi {
            for src_idx in lo..=hi {
                let at = (src_idx - 1) as usize;
                let item = &items[at];
                if matches!(item, Data::Nil) {
                    continue;
                }
                let dst_idx = dest_start + (src_idx - first);
                let value = self.child_to_lua(lua, item, || Segment::Index(at))?;
                dst.raw_set(dst_idx, value)?;
            }
        }
        Ok(())
    }

    /// `table.foreach(proxy, f)` over all non-nil entries.
    pub(super) fn foreach(&self, lua: &Lua, func: &Function) -> mlua::Result<Value> {
        let Some(data) = self.data() else {
            return Ok(Value::Nil);
        };
        match data {
            Data::List(items) => {
                for (index, item) in items.iter().enumerate() {
                    if matches!(item, Data::Nil) {
                        continue;
                    }
                    let key = usize_to_lua(index + 1);
                    let value = self.child_to_lua(lua, item, || Segment::Index(index))?;
                    let result: Value = func.call((key, value))?;
                    if !result.is_nil() {
                        return Ok(result);
                    }
                }
                Ok(Value::Nil)
            },
            Data::Map(entries) => {
                for (key, value) in entries {
                    if matches!(value, Data::Nil) {
                        continue;
                    }
                    let lua_key = Value::String(lua.create_string(key)?);
                    let lua_val = self.child_to_lua(lua, value, || Segment::Key(key.clone()))?;
                    let result: Value = func.call((lua_key, lua_val))?;
                    if !result.is_nil() {
                        return Ok(result);
                    }
                }
                Ok(Value::Nil)
            },
            _ => Ok(Value::Nil),
        }
    }

    /// `table.foreachi(proxy, f)` over 1-based non-nil list entries.
    pub(super) fn foreachi(&self, lua: &Lua, func: &Function) -> mlua::Result<Value> {
        let Some(Data::List(items)) = self.data() else {
            return Ok(Value::Nil);
        };
        for (index, item) in items.iter().enumerate() {
            if matches!(item, Data::Nil) {
                continue;
            }
            let key = usize_to_lua(index + 1);
            let value = self.child_to_lua(lua, item, || Segment::Index(index))?;
            let result: Value = func.call((key, value))?;
            if !result.is_nil() {
                return Ok(result);
            }
        }
        Ok(Value::Nil)
    }
}

/// Recursively marks `root` and every nested plain Luau table inside it
/// read-only before caching so no caller can mutate a shared cached row.
fn freeze_table_recursive(root: &Table) -> mlua::Result<()> {
    let mut stack = vec![root.clone()];
    while let Some(table) = stack.pop() {
        if table.is_readonly() {
            continue;
        }
        for pair in table.pairs::<Value, Value>() {
            let (_, value) = pair?;
            if let Value::Table(child) = value
                && !child.is_readonly()
            {
                stack.push(child);
            }
        }
        table.set_readonly(true);
    }
    Ok(())
}

fn index_in_slice(items: &[Data], target: *const Data, from: usize) -> Option<usize> {
    let elem_size = size_of::<Data>();
    let base = items.as_ptr() as usize;
    let addr = target as usize;
    let offset = addr.checked_sub(base)?;
    if !offset.is_multiple_of(elem_size) {
        return None;
    }
    let idx = offset / elem_size;
    if idx >= from && idx < items.len() && std::ptr::eq(&items[idx], target) {
        Some(idx + 1)
    } else {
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
        _ => false,
    }
}

/// Exposes `data` to Luau, eagerly materializing small subtrees up to
/// [`EAGER_BUDGET`] entries and wrapping anything larger in a lazy read-only
/// [`DataProxy`] in O(1).
pub(crate) fn to_lua(data: &SharedData, lua: &Lua) -> mlua::Result<Value> {
    to_lua_budgeted(data, None, &[], data.as_data(), lua, EAGER_BUDGET)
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

fn create_proxy_value(
    root: &SharedData,
    lease: Option<&Arc<RootLease>>,
    path: &[Segment],
    lua: &Lua,
) -> mlua::Result<Value> {
    let lease = match lease {
        Some(existing) => Arc::clone(existing),
        None => budget::acquire_root(lua, root)?,
    };
    Ok(Value::UserData(lua.create_userdata(DataProxy {
        lease,
        root: root.clone(),
        path: path.to_vec(),
    })?))
}

fn to_lua_budgeted(
    root: &SharedData,
    lease: Option<&Arc<RootLease>>,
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
        Data::VirtualList(list) => list.to_lua(lua),
        Data::List(items) => {
            if items.len() > budget {
                return create_proxy_value(root, lease, path, lua);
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
                let value = to_lua_budgeted(root, lease, &child_path, item, lua, child_budget)?;
                child_path.pop();
                table.raw_set(index + 1, value)?;
            }
            Ok(Value::Table(table))
        },
        Data::Map(entries) => {
            if entries.len() > budget {
                return create_proxy_value(root, lease, path, lua);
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
                let lua_val = to_lua_budgeted(root, lease, &child_path, value, lua, child_budget)?;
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
            this.index(lua, &key)
        });

        methods.add_meta_method(
            MetaMethod::NewIndex,
            |_, _, (_key, _value): (Value, Value)| -> mlua::Result<()> {
                Err(mlua::Error::RuntimeError(READ_ONLY_ERROR.to_owned()))
            },
        );

        methods.add_meta_method(MetaMethod::Len, |_, this, ()| Ok(this.len()));

        methods.add_meta_method(MetaMethod::Iter, |lua, this, ()| this.pairs(lua));

        methods.add_meta_method(MetaMethod::Eq, |_, this, other: AnyUserData| {
            let Ok(other) = other.borrow::<Self>() else {
                return Ok(false);
            };
            Ok(this.ptr_eq(&other))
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "proxy/tests.rs"]
mod tests;
