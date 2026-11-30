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
    fn field(&self, index: usize, key: &str) -> Option<Data> {
        self.get(index)?.get(key).cloned()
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

/// Read-only 1-based sequence proxy exposed to Luau for [`Data::VirtualList`].
struct VirtualList(SharedList);

impl UserData for VirtualList {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Len, |_, this, ()| Ok(this.0.len()));

        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| {
            let Some(index) = lua_index(&key) else {
                return Ok(Value::Nil);
            };
            if index >= this.0.len() {
                return Ok(Value::Nil);
            }
            let row = lua.create_userdata(VirtualRow {
                list: this.0.clone(),
                index,
            })?;
            Ok(Value::UserData(row))
        });

        methods.add_meta_method(MetaMethod::Iter, |lua, this, ()| {
            let list = this.0.clone();
            let step = lua.create_function(move |lua, (_, prev): (Value, Option<i64>)| {
                let next = prev.unwrap_or(0).saturating_add(1);
                let Some(index) = next.checked_sub(1).and_then(|n| usize::try_from(n).ok()) else {
                    return Ok((Value::Nil, Value::Nil));
                };
                if index >= list.len() {
                    return Ok((Value::Nil, Value::Nil));
                }
                let row = lua.create_userdata(VirtualRow {
                    list: list.clone(),
                    index,
                })?;
                Ok((Value::Integer(next), Value::UserData(row)))
            })?;
            Ok((step, Value::Nil, Value::Integer(0)))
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
struct VirtualRow {
    list: SharedList,
    index: usize,
}

impl UserData for VirtualRow {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| match &key {
            Value::String(name) => {
                let name = name.to_string_lossy();
                match this.list.field(this.index, &name) {
                    Some(data) => data.to_lua(lua),
                    None => Ok(Value::Nil),
                }
            },
            _ => {
                let Some(offset) = lua_index(&key) else {
                    return Ok(Value::Nil);
                };
                match this.list.get(this.index) {
                    Some(Data::List(items)) => match items.get(offset) {
                        Some(data) => data.to_lua(lua),
                        None => Ok(Value::Nil),
                    },
                    Some(Data::VirtualList(inner)) if offset < inner.len() => {
                        let row = lua.create_userdata(VirtualRow {
                            list: inner,
                            index: offset,
                        })?;
                        Ok(Value::UserData(row))
                    },
                    _ => Ok(Value::Nil),
                }
            },
        });

        methods.add_meta_method(MetaMethod::Iter, |lua, this, ()| {
            let next = lua.globals().get::<Function>("next")?;
            let table = match this.list.get(this.index) {
                Some(data @ (Data::Map(_) | Data::List(_))) => data.to_lua(lua)?,
                _ => Value::Table(lua.create_table()?),
            };
            Ok((next, table))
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
