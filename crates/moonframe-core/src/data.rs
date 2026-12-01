//! Plain values that cross between modules and the app: messages, and state
//! carried over a reload. Free of functions, userdata, and cycles, and
//! bounded, so a module cannot hand the host something it cannot keep.

// keep-sorted start
mod luau;
pub(crate) mod proxy;
mod virtual_list;
// keep-sorted end

pub use virtual_list::{ListSource, SharedList};

#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use {
    crate::{
        Error,
        read::{Cx, NO_NAMES, Read},
    },
    mlua::{Lua, Table, Value},
    std::{
        collections::BTreeMap,
        ops::Deref,
        sync::{Arc, OnceLock},
    },
};

const MAX_DEPTH: usize = 16;
const MAX_ENTRIES: usize = 10_000;
/// A string as long as a document, so a file's text can travel in a
/// message and live in state.
const MAX_STRING: usize = crate::read::MAX_DOCUMENT;
/// All the strings of one value together: a few documents at most.
const MAX_BYTES: usize = 4 * crate::read::MAX_DOCUMENT;

#[derive(Debug)]
struct SharedDataInner {
    data: Data,
    estimated_bytes: OnceLock<usize>,
    #[cfg(test)]
    estimate_scans: AtomicUsize,
}

/// Shared, reference-counted [`Data`] snapshot whose estimated heap footprint
/// is computed at most once and reused across all Luau VMs and GC cycles.
#[derive(Clone, Debug)]
pub(crate) struct SharedData(Arc<SharedDataInner>);

impl SharedData {
    /// Wraps `data` in O(1) without scanning its tree; the size estimate is
    /// computed lazily only if a [`proxy::DataProxy`] is ever created for it.
    pub(crate) fn new(data: Data) -> Self {
        Self(Arc::new(SharedDataInner {
            data,
            estimated_bytes: OnceLock::new(),
            #[cfg(test)]
            estimate_scans: AtomicUsize::new(0),
        }))
    }

    pub(crate) fn as_data(&self) -> &Data {
        &self.0.data
    }

    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn addr(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    /// Returns the cached estimated byte footprint of this snapshot, computing
    /// it once (bounded just past [`crate::vm::MEMORY`]) on first call.
    pub(crate) fn estimated_bytes(&self) -> usize {
        *self.0.estimated_bytes.get_or_init(|| {
            #[cfg(test)]
            self.0.estimate_scans.fetch_add(1, Ordering::SeqCst);
            proxy::budget::estimate_data_bytes(&self.0.data, crate::vm::MEMORY.saturating_add(1))
        })
    }

    #[cfg(test)]
    pub(crate) fn cached_estimated_bytes(&self) -> Option<usize> {
        self.0.estimated_bytes.get().copied()
    }

    #[cfg(test)]
    pub(crate) fn estimate_scans(&self) -> usize {
        self.0.estimate_scans.load(Ordering::SeqCst)
    }
}

impl Deref for SharedData {
    type Target = Data;

    fn deref(&self) -> &Self::Target {
        &self.0.data
    }
}

impl AsRef<Data> for SharedData {
    fn as_ref(&self) -> &Data {
        &self.0.data
    }
}

impl PartialEq for SharedData {
    fn eq(&self, other: &Self) -> bool {
        self.ptr_eq(other) || self.0.data == other.0.data
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Data {
    #[default]
    Nil,
    Bool(bool),
    Integer(i64),
    Number(f64),
    String(String),
    List(Vec<Data>),
    Map(BTreeMap<String, Data>),
    VirtualList(SharedList),
}

impl Data {
    /// Reads a Lua value, refusing what cannot cross: functions, userdata,
    /// mixed or sparse tables, and anything past the bounds.
    pub fn read(value: &Value) -> Result<Self, Error> {
        <Self as Read>::read(value, &Cx::root(&NO_NAMES))
    }

    pub fn to_lua(&self, lua: &Lua) -> mlua::Result<Value> {
        Ok(match self {
            Self::Nil => Value::Nil,
            Self::Bool(value) => Value::Boolean(*value),
            Self::Integer(value) => Value::Integer(*value),
            Self::Number(value) => Value::Number(*value),
            Self::String(value) => Value::String(lua.create_string(value)?),
            Self::List(items) => {
                let table = lua.create_table_with_capacity(items.len(), 0)?;
                for item in items {
                    table.raw_push(item.to_lua(lua)?)?;
                }
                Value::Table(table)
            },
            Self::Map(entries) => {
                let table = lua.create_table_with_capacity(0, entries.len())?;
                for (key, value) in entries {
                    table.raw_set(key.as_str(), value.to_lua(lua)?)?;
                }
                Value::Table(table)
            },
            Self::VirtualList(list) => list.to_lua(lua)?,
        })
    }
}

impl Data {
    /// A table of `entries`: `Data::map([("count", 3.into())])`.
    pub fn map<K: Into<String>>(entries: impl IntoIterator<Item = (K, Data)>) -> Self {
        Self::Map(
            entries
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
        )
    }

    /// The field `key` of a table; `None` for anything else.
    pub fn get(&self, key: &str) -> Option<&Data> {
        match self {
            Self::Map(map) => map.get(key),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    /// A number as an integer, when it is a whole one.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(number) => Some(*number),
            Self::Number(number) if number.fract() == 0.0 && number.abs() < 9.0e15 => {
                Some(*number as i64)
            },
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Integer(number) => Some(*number as f64),
            Self::Number(number) => Some(*number),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }
}

impl From<&str> for Data {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<String> for Data {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<bool> for Data {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for Data {
    fn from(value: i64) -> Self {
        Self::Integer(value)
    }
}

impl From<f64> for Data {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}

impl<T: Into<Data>> From<Vec<T>> for Data {
    fn from(values: Vec<T>) -> Self {
        Self::List(values.into_iter().map(Into::into).collect())
    }
}

impl Read for Data {
    fn read(value: &Value, cx: &Cx) -> Result<Self, Error> {
        Budget::default().data(value, cx, 0)
    }
}

/// What one value may still spend, so a module cannot hand over a huge or
/// deep table.
#[derive(Default)]
struct Budget {
    entries: usize,
    bytes: usize,
}

impl Budget {
    fn data(&mut self, value: &Value, cx: &Cx, depth: usize) -> Result<Data, Error> {
        self.entries += 1;
        if self.entries > MAX_ENTRIES {
            return Err(cx.fail(format!("more than {MAX_ENTRIES} values")));
        }
        match value {
            Value::Nil => Ok(Data::Nil),
            Value::Boolean(value) => Ok(Data::Bool(*value)),
            Value::Integer(value) => Ok(Data::Integer(*value)),
            Value::Number(value) => Ok(Data::Number(*value)),
            Value::String(value) => {
                let value = value.to_string_lossy();
                if value.len() > MAX_STRING {
                    return Err(cx.fail(format!("a string longer than {MAX_STRING} bytes")));
                }
                self.spend(value.len(), cx)?;
                Ok(Data::String(value))
            },
            Value::Table(_) if depth == MAX_DEPTH => {
                Err(cx.fail(format!("nested deeper than {MAX_DEPTH}")))
            },
            Value::Table(table) if table.raw_len() > 0 => self.list(table, cx, depth),
            Value::Table(table) => self.map(table, cx, depth),
            Value::UserData(ud) => {
                if let Ok(proxy) = ud.borrow::<proxy::DataProxy>() {
                    return match proxy.data() {
                        Some(data) => self.copy_data(data, cx, depth),
                        None => Ok(Data::Nil),
                    };
                }
                Err(cx.fail(format!("a {} cannot leave its module", value.type_name())))
            },
            other => Err(cx.fail(format!("a {} cannot leave its module", other.type_name()))),
        }
    }

    /// Reads an already-validated [`Data`] node (from a [`proxy::DataProxy`])
    /// while enforcing the same depth, entry, and byte budgets as Lua tables.
    fn copy_data(&mut self, data: &Data, cx: &Cx, depth: usize) -> Result<Data, Error> {
        match data {
            Data::Nil => Ok(Data::Nil),
            Data::Bool(value) => Ok(Data::Bool(*value)),
            Data::Integer(value) => Ok(Data::Integer(*value)),
            Data::Number(value) => Ok(Data::Number(*value)),
            Data::String(value) => {
                if value.len() > MAX_STRING {
                    return Err(cx.fail(format!("a string longer than {MAX_STRING} bytes")));
                }
                self.spend(value.len(), cx)?;
                Ok(Data::String(value.clone()))
            },
            Data::List(_) | Data::Map(_) if depth == MAX_DEPTH => {
                Err(cx.fail(format!("nested deeper than {MAX_DEPTH}")))
            },
            Data::List(items) => {
                let mut out = Vec::with_capacity(items.len().min(MAX_ENTRIES));
                for (index, item) in items.iter().enumerate() {
                    self.entries += 1;
                    if self.entries > MAX_ENTRIES {
                        return Err(cx.fail(format!("more than {MAX_ENTRIES} values")));
                    }
                    out.push(self.copy_data(item, &cx.index(index + 1), depth + 1)?);
                }
                Ok(Data::List(out))
            },
            Data::Map(entries) => {
                let mut out = BTreeMap::new();
                for (key, value) in entries {
                    if matches!(value, Data::Nil) {
                        continue;
                    }
                    if key.len() > MAX_STRING {
                        return Err(cx.fail(format!("a key longer than {MAX_STRING} bytes")));
                    }
                    self.spend(key.len(), cx)?;
                    self.entries += 1;
                    if self.entries > MAX_ENTRIES {
                        return Err(cx.fail(format!("more than {MAX_ENTRIES} values")));
                    }
                    let val = self.copy_data(value, &cx.key(key), depth + 1)?;
                    out.insert(key.clone(), val);
                }
                Ok(Data::Map(out))
            },
            Data::VirtualList(_) => Err(cx.fail("a userdata cannot leave its module")),
        }
    }

    fn spend(&mut self, bytes: usize, cx: &Cx) -> Result<(), Error> {
        self.bytes += bytes;
        if self.bytes > MAX_BYTES {
            return Err(cx.fail(format!("more than {MAX_BYTES} bytes of text")));
        }
        Ok(())
    }

    fn list(&mut self, table: &Table, cx: &Cx, depth: usize) -> Result<Data, Error> {
        let len = table.raw_len();
        if table.pairs::<Value, Value>().count() != len {
            return Err(cx.fail("a table is either a list without gaps or has only string keys"));
        }
        (1..=len)
            .map(|index| self.data(&table.raw_get(index)?, &cx.index(index), depth + 1))
            .collect::<Result<_, _>>()
            .map(Data::List)
    }

    fn map(&mut self, table: &Table, cx: &Cx, depth: usize) -> Result<Data, Error> {
        let mut map = BTreeMap::new();
        for pair in table.pairs::<Value, Value>() {
            match pair? {
                (Value::String(key), value) => {
                    let key = key.to_string_lossy();
                    if key.len() > MAX_STRING {
                        return Err(cx.fail(format!("a key longer than {MAX_STRING} bytes")));
                    }
                    self.spend(key.len(), cx)?;
                    let value = self.data(&value, &cx.key(&key), depth + 1)?;
                    map.insert(key, value);
                },
                _ => {
                    return Err(
                        cx.fail("a table is either a list without gaps or has only string keys")
                    );
                },
            }
        }
        Ok(Data::Map(map))
    }
}
