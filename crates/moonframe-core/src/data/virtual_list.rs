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
    /// scalar rows (`String`, `Integer`, `Number`, `Bool`, `Nil`) are returned
    /// directly as Luau values and container rows are wrapped in a read-only
    /// proxy without a second [`Self::get`] call.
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

/// Converts row `index` of `list` into its Luau representation.
///
/// Lazy rows (`ListSource::row_is_lazy`) return a lightweight proxy without
/// calling `get(index)`. Non-lazy rows call `get(index)` once: scalars and
/// nested `Data::VirtualList` values are returned directly via `Data::to_lua`,
/// while `Data::Map` and `Data::List` rows are wrapped in a read-only
/// [`VirtualRow`] carrying the fetched value so subsequent field accesses do
/// not call `get(index)` again.
fn row_to_lua(lua: &Lua, list: &SharedList, index: usize) -> mlua::Result<Value> {
    if index >= list.len() {
        return Ok(Value::Nil);
    }
    if list.row_is_lazy(index) {
        let row = lua.create_userdata(VirtualRow {
            list: list.clone(),
            index,
            source: RowSource::Lazy,
        })?;
        return Ok(Value::UserData(row));
    }
    match list.get(index) {
        None => Ok(Value::Nil),
        Some(data @ (Data::Map(_) | Data::List(_))) => {
            let row = lua.create_userdata(VirtualRow {
                list: list.clone(),
                index,
                source: RowSource::Materialized(data),
            })?;
            Ok(Value::UserData(row))
        },
        Some(data) => data.to_lua(lua),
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

fn row_index_data(lua: &Lua, data: &Data, offset: usize) -> mlua::Result<Value> {
    match data {
        Data::List(items) => match items.get(offset) {
            Some(item) => item.to_lua(lua),
            None => Ok(Value::Nil),
        },
        Data::VirtualList(inner) => row_to_lua(lua, inner, offset),
        _ => Ok(Value::Nil),
    }
}

fn row_iter(lua: &Lua, data: Option<&Data>) -> mlua::Result<(Function, Value, Value)> {
    match data {
        Some(Data::VirtualList(inner)) => list_iter(lua, inner.clone()),
        Some(data @ (Data::Map(_) | Data::List(_))) => {
            let next = lua.globals().get::<Function>("next")?;
            Ok((next, data.to_lua(lua)?, Value::Nil))
        },
        _ => {
            let next = lua.globals().get::<Function>("next")?;
            Ok((next, Value::Table(lua.create_table()?), Value::Nil))
        },
    }
}

fn row_len(data: Option<&Data>) -> usize {
    match data {
        Some(Data::List(items)) => items.len(),
        Some(Data::VirtualList(inner)) => inner.len(),
        Some(Data::String(text)) => text.len(),
        _ => 0,
    }
}

fn row_to_string(data: Option<&Data>) -> String {
    match data {
        Some(Data::String(text)) => text.clone(),
        Some(data) => data.to_luau_line(160),
        None => "nil".to_owned(),
    }
}

/// Read-only 1-based sequence proxy exposed to Luau for [`Data::VirtualList`].
struct VirtualList(SharedList);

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

enum RowSource {
    /// Defers to `list.field(index, key)` and `list.get(index)` on demand.
    Lazy,
    /// Holds a `Data::Map` or `Data::List` already fetched by `list.get(index)`.
    Materialized(Data),
}

/// Lightweight per-row proxy so `list[i].field` only materializes the accessed
/// field via [`ListSource::field`] without building the whole row map.
struct VirtualRow {
    list: SharedList,
    index: usize,
    source: RowSource,
}

impl UserData for VirtualRow {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| match &key {
            Value::String(name) => {
                let name = name.to_string_lossy();
                match &this.source {
                    RowSource::Lazy => match this.list.field(this.index, &name) {
                        Some(data) => data.to_lua(lua),
                        None => Ok(Value::Nil),
                    },
                    RowSource::Materialized(data) => match data.get(&name) {
                        Some(value) => value.to_lua(lua),
                        None => Ok(Value::Nil),
                    },
                }
            },
            _ => {
                let Some(offset) = lua_index(&key) else {
                    return Ok(Value::Nil);
                };
                match &this.source {
                    RowSource::Lazy => match this.list.get(this.index) {
                        Some(data) => row_index_data(lua, &data, offset),
                        None => Ok(Value::Nil),
                    },
                    RowSource::Materialized(data) => row_index_data(lua, data, offset),
                }
            },
        });

        methods.add_meta_method(MetaMethod::Iter, |lua, this, ()| match &this.source {
            RowSource::Lazy => {
                let data = this.list.get(this.index);
                row_iter(lua, data.as_ref())
            },
            RowSource::Materialized(data) => row_iter(lua, Some(data)),
        });

        methods.add_meta_method(MetaMethod::Len, |_, this, ()| {
            Ok(match &this.source {
                RowSource::Lazy => row_len(this.list.get(this.index).as_ref()),
                RowSource::Materialized(data) => row_len(Some(data)),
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
            Ok(match &this.source {
                RowSource::Lazy => row_to_string(this.list.get(this.index).as_ref()),
                RowSource::Materialized(data) => row_to_string(Some(data)),
            })
        });
    }
}
