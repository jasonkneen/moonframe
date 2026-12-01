//! Retained [`Arc<Data>`] root memory accounting for [`super::DataProxy`].
//!
//! Each `DataProxy` keeps an [`Arc<Data>`] alive outside Luau's allocator.
//! This module accounts for the estimated Rust heap footprint of every
//! distinct live `Arc<Data>` root per Luau VM against the VM's memory limit,
//! deduplicating shared roots via [`RootLease`] and reclaiming bytes as Luau
//! garbage-collects unreachable proxies.

use {
    crate::Data,
    mlua::Lua,
    std::{
        collections::HashMap,
        sync::{
            Arc, Mutex, Weak,
            atomic::{AtomicBool, Ordering},
        },
    },
};

#[derive(Debug)]
struct TrackerState {
    entries: HashMap<usize, Weak<RootLease>>,
    total_bytes: usize,
    next_id: u64,
    reap_ids: Vec<u64>,
}

#[derive(Debug)]
struct RootTracker {
    budget: usize,
    state: Mutex<TrackerState>,
}

impl RootTracker {
    fn new(budget: usize) -> Self {
        Self {
            budget,
            state: Mutex::new(TrackerState {
                entries: HashMap::new(),
                total_bytes: 0,
                next_id: 0,
                reap_ids: Vec::new(),
            }),
        }
    }
}

/// Per-`Lua` app-data handle tracking retained [`Arc<Data>`] roots.
#[derive(Debug)]
struct RetainedRoots(Arc<RootTracker>);

/// Lease accounting for one distinct [`Arc<Data>`] root retained in a VM.
///
/// Multiple [`super::DataProxy`] handles (including child proxies) referencing
/// the same `Arc<Data>` clone the same `Arc<RootLease>`, so a shared root is
/// never counted twice. Dropping the last handle subtracts the root's bytes
/// and queues its per-root child cache for cleanup.
#[derive(Debug)]
pub(super) struct RootLease {
    tracker: Arc<RootTracker>,
    ptr: usize,
    id: u64,
    bytes: usize,
    has_cache: AtomicBool,
}

impl RootLease {
    pub(super) fn id(&self) -> u64 {
        self.id
    }

    pub(super) fn is_cached(&self) -> bool {
        self.has_cache.load(Ordering::Relaxed)
    }

    pub(super) fn mark_cached(&self) {
        self.has_cache.store(true, Ordering::Relaxed);
    }
}

impl Drop for RootLease {
    fn drop(&mut self) {
        let mut state = self
            .tracker
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.total_bytes = state.total_bytes.saturating_sub(self.bytes);
        if state
            .entries
            .get(&self.ptr)
            .is_some_and(|weak| weak.strong_count() == 0)
        {
            state.entries.remove(&self.ptr);
        }
        if self.has_cache.load(Ordering::Relaxed) {
            state.reap_ids.push(self.id);
        }
    }
}

/// Installs the retained-root tracker for `lua` with the VM's `memory_limit`.
pub(super) fn install(lua: &Lua, memory_limit: usize) {
    lua.set_app_data(RetainedRoots(Arc::new(RootTracker::new(memory_limit))));
}

fn tracker(lua: &Lua) -> Arc<RootTracker> {
    if let Some(retained) = lua.app_data_ref::<RetainedRoots>() {
        return Arc::clone(&retained.0);
    }
    let tracker = Arc::new(RootTracker::new(crate::vm::MEMORY));
    lua.set_app_data(RetainedRoots(Arc::clone(&tracker)));
    tracker
}

/// Bytes currently accounted to live [`Arc<Data>`] roots in `lua`.
pub(super) fn retained_bytes(lua: &Lua) -> usize {
    let Some(retained) = lua.app_data_ref::<RetainedRoots>() else {
        return 0;
    };
    retained
        .0
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .total_bytes
}

/// Drains IDs of dropped roots whose child caches should be removed from the
/// registry.
pub(super) fn take_reaped_roots(lua: &Lua) -> Vec<u64> {
    let Some(retained) = lua.app_data_ref::<RetainedRoots>() else {
        return Vec::new();
    };
    let mut state = retained
        .0
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    std::mem::take(&mut state.reap_ids)
}

/// Estimates the inline + heap byte footprint of `data`, using saturating
/// arithmetic and returning early as soon as the total exceeds `limit`.
///
/// [`Data::VirtualList`] counts as [`size_of::<Data>()`] since its backing
/// store is host-owned rather than duplicated per snapshot.
pub(super) fn estimate_data_bytes(data: &Data, limit: usize) -> usize {
    const DATA_SIZE: usize = size_of::<Data>();
    const MAP_ENTRY_SIZE: usize = size_of::<String>() + DATA_SIZE + size_of::<usize>();

    let mut total = DATA_SIZE;
    let mut stack: Vec<&Data> = Vec::new();
    match data {
        Data::String(text) => return total.saturating_add(text.len()),
        Data::List(_) | Data::Map(_) => stack.push(data),
        Data::Nil | Data::Bool(_) | Data::Integer(_) | Data::Number(_) | Data::VirtualList(_) => {
            return total;
        },
    }

    while let Some(node) = stack.pop() {
        if total > limit {
            return total;
        }
        match node {
            Data::List(items) => {
                total = total.saturating_add(items.len().saturating_mul(DATA_SIZE));
                if total > limit {
                    return total;
                }
                for item in items {
                    match item {
                        Data::String(text) => {
                            total = total.saturating_add(text.len());
                            if total > limit {
                                return total;
                            }
                        },
                        Data::List(_) | Data::Map(_) => stack.push(item),
                        Data::Nil
                        | Data::Bool(_)
                        | Data::Integer(_)
                        | Data::Number(_)
                        | Data::VirtualList(_) => {},
                    }
                }
            },
            Data::Map(entries) => {
                total = total.saturating_add(entries.len().saturating_mul(MAP_ENTRY_SIZE));
                if total > limit {
                    return total;
                }
                for (key, value) in entries {
                    total = total.saturating_add(key.len());
                    match value {
                        Data::String(text) => {
                            total = total.saturating_add(text.len());
                        },
                        Data::List(_) | Data::Map(_) => stack.push(value),
                        Data::Nil
                        | Data::Bool(_)
                        | Data::Integer(_)
                        | Data::Number(_)
                        | Data::VirtualList(_) => {},
                    }
                    if total > limit {
                        return total;
                    }
                }
            },
            _ => {},
        }
    }
    total
}

/// Acquires (or shares) a [`RootLease`] for `root` in `lua`, running a single
/// GC cycle to reclaim unreachable proxies before rejecting with
/// [`mlua::Error::MemoryError`] if the VM's memory limit would be exceeded.
pub(super) fn acquire_root(lua: &Lua, root: &Arc<Data>) -> mlua::Result<Arc<RootLease>> {
    let tracker = tracker(lua);
    let ptr = Arc::as_ptr(root) as usize;

    {
        let state = tracker
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = state.entries.get(&ptr).and_then(Weak::upgrade) {
            return Ok(existing);
        }
    }

    let root_bytes = estimate_data_bytes(root.as_ref(), tracker.budget.saturating_add(1));

    for attempt in 0..2 {
        {
            let mut state = tracker
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(existing) = state.entries.get(&ptr).and_then(Weak::upgrade) {
                return Ok(existing);
            }
            let projected = lua
                .used_memory()
                .saturating_add(state.total_bytes)
                .saturating_add(root_bytes);
            if projected <= tracker.budget {
                state.next_id = state.next_id.wrapping_add(1);
                let id = state.next_id;
                let lease = Arc::new(RootLease {
                    tracker: Arc::clone(&tracker),
                    ptr,
                    id,
                    bytes: root_bytes,
                    has_cache: AtomicBool::new(false),
                });
                state.total_bytes = state.total_bytes.saturating_add(root_bytes);
                state.entries.insert(ptr, Arc::downgrade(&lease));
                return Ok(lease);
            }
        }
        if attempt == 0 {
            lua.gc_collect()?;
            super::cache::reap_dead_roots(lua)?;
            let still_over = {
                let state = tracker
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                lua.used_memory()
                    .saturating_add(state.total_bytes)
                    .saturating_add(root_bytes)
                    > tracker.budget
            };
            if still_over {
                lua.gc_collect()?;
            }
        }
    }

    Err(mlua::Error::MemoryError(
        "not enough memory: retained app data exceeds limit".to_owned(),
    ))
}

#[cfg(test)]
pub(super) fn tracked_root_count(lua: &Lua) -> usize {
    let Some(retained) = lua.app_data_ref::<RetainedRoots>() else {
        return 0;
    };
    retained
        .0
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .entries
        .values()
        .filter(|weak| weak.strong_count() > 0)
        .count()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "budget/tests.rs"]
mod tests;
