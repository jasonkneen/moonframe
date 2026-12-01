//! Per-root weak child cache keeping materialized rows and child proxies
//! reference-stable within a [`super::DataProxy`] without retaining scrolled
//! rows across garbage collection.
//!
//! Each live [`super::budget::RootLease`] gets a lazily created pair of weak
//! Luau tables in the VM registry:
//! - a forward table (`__mode = "vs"`, weak values + shrinkable) mapping a
//!   [`Data`] node's pointer (`LightUserData`) to its materialized Luau table
//!   or child userdata;
//! - a reverse table (`__mode = "ks"`, weak keys + shrinkable) mapping the
//!   materialized Luau value back to its [`Data`] pointer for O(1)
//!   `table.find` without materializing uncached rows.
//!
//! Because keys in the forward table and values in the reverse table are
//! non-collectable `LightUserData` pointers, neither table can form a GC cycle
//! with the cached values or proxies. Entries live inside Luau's heap (so live
//! rows count against the VM's memory limit) and are automatically cleared and
//! shrunk when unreferenced.

use {
    super::budget::{self, RootLease},
    crate::Data,
    mlua::{LightUserData, Lua, Table, Value},
};

const CACHES_KEY: &str = "__moonframe_proxy_caches";
const WEAK_VAL_MT_KEY: &str = "__moonframe_proxy_weak_v_mt";
const WEAK_KEY_MT_KEY: &str = "__moonframe_proxy_weak_k_mt";

fn data_ptr_value(node: &Data) -> Value {
    Value::LightUserData(LightUserData(std::ptr::from_ref(node).cast_mut().cast()))
}

fn caches_table(lua: &Lua, create: bool) -> mlua::Result<Option<Table>> {
    if let Value::Table(table) = lua.named_registry_value::<Value>(CACHES_KEY)? {
        return Ok(Some(table));
    }
    if !create {
        return Ok(None);
    }
    let table = lua.create_table()?;
    lua.set_named_registry_value(CACHES_KEY, table.clone())?;
    Ok(Some(table))
}

fn weak_metatable(lua: &Lua, registry_key: &str, mode: &str) -> mlua::Result<Table> {
    if let Value::Table(mt) = lua.named_registry_value::<Value>(registry_key)? {
        return Ok(mt);
    }
    let mt = lua.create_table()?;
    mt.raw_set("__mode", mode)?;
    mt.set_readonly(true);
    lua.set_named_registry_value(registry_key, mt.clone())?;
    Ok(mt)
}

/// Removes registry cache entries for any [`RootLease`]s dropped since the
/// last cache access.
pub(super) fn reap_dead_roots(lua: &Lua) -> mlua::Result<()> {
    let dead = budget::take_reaped_roots(lua);
    if dead.is_empty() {
        return Ok(());
    }
    let Some(caches) = caches_table(lua, false)? else {
        return Ok(());
    };
    for id in dead {
        caches.raw_set(id as i64, Value::Nil)?;
    }
    Ok(())
}

fn root_pair(lua: &Lua, lease: &RootLease, create: bool) -> mlua::Result<Option<(Table, Table)>> {
    reap_dead_roots(lua)?;
    if !create && !lease.is_cached() {
        return Ok(None);
    }
    let Some(caches) = caches_table(lua, create)? else {
        return Ok(None);
    };
    let root_key = lease.id() as i64;
    if let Value::Table(pair) = caches.raw_get::<Value>(root_key)? {
        let forward: Table = pair.raw_get(1)?;
        let reverse: Table = pair.raw_get(2)?;
        return Ok(Some((forward, reverse)));
    }
    if !create {
        return Ok(None);
    }
    let forward = lua.create_table()?;
    forward.set_metatable(Some(weak_metatable(lua, WEAK_VAL_MT_KEY, "vs")?))?;
    let reverse = lua.create_table()?;
    reverse.set_metatable(Some(weak_metatable(lua, WEAK_KEY_MT_KEY, "ks")?))?;
    let pair = lua.create_table_with_capacity(2, 0)?;
    pair.raw_set(1, forward.clone())?;
    pair.raw_set(2, reverse.clone())?;
    caches.raw_set(root_key, pair)?;
    lease.mark_cached();
    Ok(Some((forward, reverse)))
}

/// Returns the cached Luau value for `node` within `lease`'s root, if still live.
pub(super) fn get(lua: &Lua, lease: &RootLease, node: &Data) -> mlua::Result<Option<Value>> {
    let Some((forward, _)) = root_pair(lua, lease, false)? else {
        return Ok(None);
    };
    let value: Value = forward.raw_get(data_ptr_value(node))?;
    Ok((!value.is_nil()).then_some(value))
}

/// Caches `value` for `node` in both the forward and reverse weak tables.
pub(super) fn put(lua: &Lua, lease: &RootLease, node: &Data, value: &Value) -> mlua::Result<()> {
    let Some((forward, reverse)) = root_pair(lua, lease, true)? else {
        return Ok(());
    };
    let ptr = data_ptr_value(node);
    forward.raw_set(ptr.clone(), value.clone())?;
    reverse.raw_set(value.clone(), ptr)?;
    Ok(())
}

/// Looks up the [`Data`] pointer that `value` was materialized from within
/// `lease`'s root, returning `None` in O(1) for uncached or foreign tables.
pub(super) fn lookup_ptr(
    lua: &Lua,
    lease: &RootLease,
    value: &Value,
) -> mlua::Result<Option<*const Data>> {
    let Some((_, reverse)) = root_pair(lua, lease, false)? else {
        return Ok(None);
    };
    match reverse.raw_get::<Value>(value.clone())? {
        Value::LightUserData(ptr) => Ok(Some(ptr.0.cast::<Data>().cast_const())),
        _ => Ok(None),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "cache/tests.rs"]
mod tests;
