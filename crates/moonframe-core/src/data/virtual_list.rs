//! Read-only virtual lists backed by a host [`ListSource`], exposed to Luau
//! without serializing or cloning every row on publish.

use {
    crate::Data,
    mlua::{AnyUserData, Function, Lua, MetaMethod, UserData, UserDataMethods, Value},
    std::{fmt, sync::Arc},
};

/// A read-only, indexable row collection provided by native host code.
///
/// Wrapping an `Arc<dyn ListSource>` in [`SharedList`] and storing it in
/// [`Data::VirtualList`] lets a native provider publish large tables (tens or
/// hundreds of thousands of rows) without cloning or serializing every row into
/// `Data::List(Vec<Data::Map(...)>)` or eagerly allocating Luau tables.
pub trait ListSource: Send + Sync + fmt::Debug {
    fn len(&self) -> usize;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Stable monotonic revision so equality checks are O(1) without scanning rows.
    fn revision(&self) -> u64;

    /// Materialize a single row (0-based index) on demand.
    fn get(&self, index: usize) -> Option<Data>;

    /// Optional fast field lookup without building the whole row map.
    ///
    /// Override [`Self::row_is_lazy`] to return `true` alongside this method
    /// so indexing a row (`rows[i]`) returns a lightweight proxy without
    /// calling [`Self::get`].
    fn field(&self, index: usize, key: &str) -> Option<Data> {
        self.get(index)?.get(key).cloned()
    }

    /// Returns `true` when row `index` is a container (`Data::Map`,
    /// `Data::List`, or `Data::VirtualList`) that should be exposed as a lazy
    /// proxy without calling [`Self::get`] on index access.
    ///
    /// Defaults to `false`, in which case indexing calls [`Self::get`] once so
    /// scalar rows (`String`, `Integer`, `Number`, `Bool`, `Nil`) and nested
    /// lists are returned directly as Luau values and map/list rows become
    /// read-only Luau tables within the VM's memory limit.
    fn row_is_lazy(&self, _index: usize) -> bool {
        false
    }
}

/// A cheaply cloneable handle to a [`ListSource`] with O(1) equality.
///
/// # Equality semantics
///
/// [`PartialEq`] never scans rows. Two [`SharedList`] handles are equal if and
/// only if they refer to the same underlying [`ListSource`] allocation
/// ([`Arc::ptr_eq`]) and captured the same `(revision, len)` snapshot when
/// created:
///
/// - Cloning a [`SharedList`] keeps the captured `(revision, len)`, so
///   republishing an unchanged handle compares equal in O(1) and avoids
///   redrawing views.
/// - Replacing the [`Arc`] with a new [`ListSource`] instance always compares
///   unequal, even if the new source starts at the same revision or length.
/// - For interior-mutable sources that bump [`ListSource::revision`] in place,
///   re-wrap with [`SharedList::new`] or call [`SharedList::refresh`] so the
///   new `(revision, len)` snapshot compares unequal against the previous one.
#[derive(Clone, Debug)]
pub struct SharedList {
    source: Arc<dyn ListSource>,
    revision: u64,
    len: usize,
}

impl SharedList {
    /// Wraps `source`, capturing its current [`ListSource::revision`] and
    /// [`ListSource::len`] for O(1) equality checks.
    pub fn new(source: Arc<dyn ListSource>) -> Self {
        let revision = source.revision();
        let len = source.len();
        Self {
            source,
            revision,
            len,
        }
    }

    /// Re-captures `revision()` and `len()` from the underlying source.
    ///
    /// Use this when an interior-mutable [`ListSource`] has been updated in
    /// place and needs to be republished as a changed [`Data::VirtualList`].
    pub fn refresh(&self) -> Self {
        Self::new(Arc::clone(&self.source))
    }

    pub fn len(&self) -> usize {
        self.source.len()
    }

    pub fn is_empty(&self) -> bool {
        self.source.is_empty()
    }

    /// The revision captured when this handle was created or refreshed.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn get(&self, index: usize) -> Option<Data> {
        self.source.get(index)
    }

    pub fn field(&self, index: usize, key: &str) -> Option<Data> {
        self.source.field(index, key)
    }

    fn row_is_lazy(&self, index: usize) -> bool {
        self.source.row_is_lazy(index)
    }

    pub(crate) fn to_lua(&self, lua: &Lua) -> mlua::Result<Value> {
        Ok(Value::UserData(
            lua.create_userdata(VirtualList(self.clone()))?,
        ))
    }
}

impl PartialEq for SharedList {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.source, &other.source)
            && self.revision == other.revision
            && self.len == other.len
    }
}

impl Eq for SharedList {}

impl From<Arc<dyn ListSource>> for SharedList {
    fn from(source: Arc<dyn ListSource>) -> Self {
        Self::new(source)
    }
}

impl From<SharedList> for Data {
    fn from(list: SharedList) -> Self {
        Self::VirtualList(list)
    }
}

/// Converts a 1-based Luau index to a 0-based Rust index; returns `None` for
/// non-integers, out-of-range values, and indices `< 1`.
fn lua_index(key: &Value) -> Option<usize> {
    let index = match key {
        Value::Integer(n) => *n,
        Value::Number(n)
            if n.is_finite() && n.fract() == 0.0 && *n >= 1.0 && *n <= 9_007_199_254_740_992.0 =>
        {
            *n as i64
        },
        _ => return None,
    };
    if index < 1 {
        return None;
    }
    usize::try_from(index - 1).ok()
}

/// Converts `data` to a Luau value, marking any created tables read-only so
/// non-lazy rows cannot be mutated and remain accounted for by Luau's memory
/// limit.
fn to_readonly_lua(data: &Data, lua: &Lua) -> mlua::Result<Value> {
    match data {
        Data::List(items) => {
            let table = lua.create_table_with_capacity(items.len(), 0)?;
            for (index, item) in items.iter().enumerate() {
                if !matches!(item, Data::Nil) {
                    table.raw_set(index + 1, to_readonly_lua(item, lua)?)?;
                }
            }
            table.set_readonly(true);
            Ok(Value::Table(table))
        },
        Data::Map(entries) => {
            let table = lua.create_table_with_capacity(0, entries.len())?;
            for (key, value) in entries {
                table.raw_set(key.as_str(), to_readonly_lua(value, lua)?)?;
            }
            table.set_readonly(true);
            Ok(Value::Table(table))
        },
        _ => data.to_lua(lua),
    }
}

/// Converts row `index` of `list` into its Luau representation.
///
/// Lazy rows (`ListSource::row_is_lazy`) return a lightweight [`VirtualRow`]
/// proxy without calling `get(index)`. Non-lazy rows call `get(index)` once
/// and return the Luau value directly (scalars, nested `VirtualList` handles,
/// or read-only Luau tables), keeping all materialized row data inside Luau's
/// memory limit.
fn row_to_lua(lua: &Lua, list: &SharedList, index: usize) -> mlua::Result<Value> {
    if index >= list.len() {
        return Ok(Value::Nil);
    }
    if list.row_is_lazy(index) {
        let row = lua.create_userdata(VirtualRow {
            list: list.clone(),
            index,
        })?;
        return Ok(Value::UserData(row));
    }
    match list.get(index) {
        Some(data) => to_readonly_lua(&data, lua),
        None => Ok(Value::Nil),
    }
}

/// Builds a lazy Luau iterator triple `(step, state, init)` over `list`.
fn list_iter(lua: &Lua, list: SharedList) -> mlua::Result<(Function, Value, Value)> {
    let step = lua.create_function(move |lua, (_, prev): (Value, Option<i64>)| {
        let Some(next) = prev.unwrap_or(0).checked_add(1) else {
            return Ok((Value::Nil, Value::Nil));
        };
        let Some(index) = next.checked_sub(1).and_then(|n| usize::try_from(n).ok()) else {
            return Ok((Value::Nil, Value::Nil));
        };
        if index >= list.len() {
            return Ok((Value::Nil, Value::Nil));
        }
        let value = row_to_lua(lua, &list, index)?;
        Ok((Value::Integer(next), value))
    })?;
    Ok((step, Value::Nil, Value::Integer(0)))
}

/// Read-only 1-based sequence proxy exposed to Luau for [`Data::VirtualList`].
pub(super) struct VirtualList(pub(super) SharedList);

impl VirtualList {
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    /// Next non-nil `(key, value)` after `prev` for `pairs` and `next`.
    pub(super) fn next(&self, lua: &Lua, prev: Value) -> mlua::Result<(Value, Value)> {
        let mut index = match prev {
            Value::Nil => 0,
            other => match lua_index(&other) {
                Some(n) => match n.checked_add(1) {
                    Some(next) => next,
                    None => return Ok((Value::Nil, Value::Nil)),
                },
                None => {
                    return Err(mlua::Error::RuntimeError(
                        "invalid key to 'next'".to_owned(),
                    ));
                },
            },
        };
        let len = self.0.len();
        while index < len {
            let value = row_to_lua(lua, &self.0, index)?;
            if !value.is_nil() {
                let key = i64::try_from(index + 1)
                    .map(Value::Integer)
                    .unwrap_or(Value::Number((index + 1) as f64));
                return Ok((key, value));
            }
            index += 1;
        }
        Ok((Value::Nil, Value::Nil))
    }

    /// `pairs(list)` iterator: lazily yields non-nil `(index, row)` pairs.
    pub(super) fn pairs(&self, lua: &Lua) -> mlua::Result<(Function, Value, Value)> {
        let list = Self(self.0.clone());
        let next =
            lua.create_function(move |lua, (_state, prev): (Value, Value)| list.next(lua, prev))?;
        Ok((next, Value::Nil, Value::Nil))
    }

    /// `ipairs(list)` iterator: lazily yields 1-based `(index, row)` pairs,
    /// stopping at the first `nil` row.
    pub(super) fn ipairs(&self, lua: &Lua) -> mlua::Result<(Function, Value, Value)> {
        let list = self.0.clone();
        let step = lua.create_function(move |lua, (_state, prev): (Value, Value)| {
            let index = match prev {
                Value::Nil | Value::Integer(0) | Value::Number(0.0) => 0,
                other => match lua_index(&other) {
                    Some(n) => match n.checked_add(1) {
                        Some(next) => next,
                        None => return Ok((Value::Nil, Value::Nil)),
                    },
                    None => return Ok((Value::Nil, Value::Nil)),
                },
            };
            if index >= list.len() {
                return Ok((Value::Nil, Value::Nil));
            }
            let value = row_to_lua(lua, &list, index)?;
            if value.is_nil() {
                return Ok((Value::Nil, Value::Nil));
            }
            let key = i64::try_from(index + 1)
                .map(Value::Integer)
                .unwrap_or(Value::Number((index + 1) as f64));
            Ok((key, value))
        })?;
        Ok((step, Value::Nil, Value::Integer(0)))
    }
}

impl UserData for VirtualList {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Len, |_, this, ()| Ok(this.0.len()));

        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| {
            let Some(index) = lua_index(&key) else {
                return Ok(Value::Nil);
            };
            row_to_lua(lua, &this.0, index)
        });

        methods.add_meta_method(MetaMethod::Iter, |lua, this, ()| {
            list_iter(lua, this.0.clone())
        });

        methods.add_meta_method(
            MetaMethod::NewIndex,
            |_, _, (_key, _value): (Value, Value)| -> mlua::Result<()> {
                Err(mlua::Error::RuntimeError(
                    "virtual list is read-only".to_owned(),
                ))
            },
        );

        methods.add_meta_method(MetaMethod::Eq, |_, this, other: AnyUserData| {
            Ok(other.borrow::<Self>().is_ok_and(|other| this.0 == other.0))
        });

        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(format!("VirtualList({} rows)", this.0.len()))
        });
    }
}

/// Lightweight per-row proxy so `list[i].field` only materializes the accessed
/// field via [`ListSource::field`] without building the whole row map.
pub(super) struct VirtualRow {
    list: SharedList,
    index: usize,
}

impl VirtualRow {
    /// `pairs(row)` iterator over a lazy row's entries.
    pub(super) fn pairs(&self, lua: &Lua) -> mlua::Result<(Function, Value, Value)> {
        match self.list.get(self.index) {
            Some(Data::VirtualList(inner)) => VirtualList(inner).pairs(lua),
            Some(data @ (Data::Map(_) | Data::List(_))) => {
                let next = lua.globals().get::<Function>("next")?;
                Ok((next, to_readonly_lua(&data, lua)?, Value::Nil))
            },
            _ => {
                let next = lua.globals().get::<Function>("next")?;
                Ok((next, Value::Table(lua.create_table()?), Value::Nil))
            },
        }
    }

    /// `ipairs(row)` iterator over a lazy row when it holds a list or nested
    /// [`Data::VirtualList`].
    pub(super) fn ipairs(&self, lua: &Lua) -> mlua::Result<(Function, Value, Value)> {
        match self.list.get(self.index) {
            Some(Data::VirtualList(inner)) => VirtualList(inner).ipairs(lua),
            Some(data @ Data::List(_)) => {
                let ipairs = lua.globals().get::<Function>("ipairs")?;
                ipairs.call(to_readonly_lua(&data, lua)?)
            },
            _ => {
                let ipairs = lua.globals().get::<Function>("ipairs")?;
                ipairs.call(lua.create_table()?)
            },
        }
    }
}

impl UserData for VirtualRow {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| match &key {
            Value::String(name) => {
                let name = name.to_string_lossy();
                match this.list.field(this.index, &name) {
                    Some(data) => to_readonly_lua(&data, lua),
                    None => Ok(Value::Nil),
                }
            },
            _ => {
                let Some(offset) = lua_index(&key) else {
                    return Ok(Value::Nil);
                };
                match this.list.get(this.index) {
                    Some(Data::List(items)) => match items.get(offset) {
                        Some(item) => to_readonly_lua(item, lua),
                        None => Ok(Value::Nil),
                    },
                    Some(Data::VirtualList(inner)) => row_to_lua(lua, &inner, offset),
                    _ => Ok(Value::Nil),
                }
            },
        });

        methods.add_meta_method(MetaMethod::Iter, |lua, this, ()| {
            match this.list.get(this.index) {
                Some(Data::VirtualList(inner)) => list_iter(lua, inner),
                Some(data @ (Data::Map(_) | Data::List(_))) => {
                    let next = lua.globals().get::<Function>("next")?;
                    Ok((next, to_readonly_lua(&data, lua)?, Value::Nil))
                },
                _ => {
                    let next = lua.globals().get::<Function>("next")?;
                    Ok((next, Value::Table(lua.create_table()?), Value::Nil))
                },
            }
        });

        methods.add_meta_method(MetaMethod::Len, |_, this, ()| {
            Ok(match this.list.get(this.index) {
                Some(Data::List(items)) => items.len(),
                Some(Data::VirtualList(inner)) => inner.len(),
                Some(Data::String(text)) => text.len(),
                _ => 0,
            })
        });

        methods.add_meta_method(
            MetaMethod::NewIndex,
            |_, _, (_key, _value): (Value, Value)| -> mlua::Result<()> {
                Err(mlua::Error::RuntimeError(
                    "virtual list row is read-only".to_owned(),
                ))
            },
        );

        methods.add_meta_method(MetaMethod::Eq, |_, this, other: AnyUserData| {
            Ok(other
                .borrow::<Self>()
                .is_ok_and(|other| this.index == other.index && this.list == other.list))
        });

        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(match this.list.get(this.index) {
                Some(Data::String(text)) => text,
                Some(data) => data.to_luau_line(160),
                None => "nil".to_owned(),
            })
        });
    }
}
