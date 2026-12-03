//! Retained `ui.list` row builders and bounded per-list row cache so scrolling
//! evaluates only newly entering rows without re-running the owner's `view`.

use {
    crate::{
        Error, List, ListWindow, Node, Stylesheet,
        node::{CapturedList, MAX_NODES, read_list_row},
        read::SavedCx,
    },
    mlua::Function,
    std::collections::{BTreeMap, HashMap, VecDeque},
};

/// Maximum evicted rows kept per list for zero-eval scroll-back.
const ROW_CACHE_CAP: usize = 512;

/// Outcome of a scoped list window refresh.
pub(crate) enum ListRefresh {
    /// The clamped row range did not change; nothing in the tree moved.
    Unchanged,
    /// `list.start` and `list.rows` were updated in place.
    Updated {
        /// Whether any entering or leaving row held a `Node::Instance`.
        instances_changed: bool,
        /// Whether the list's active row diagnostics changed.
        problems_changed: bool,
        /// Whether any Lua `row(i)` call ran (so `Lens` reads may have grown).
        evaluated_lua: bool,
    },
}

/// One built list row kept in the bounded cache while scrolled out of view.
struct CachedRow {
    node: Node,
    nodes: usize,
    problems: Vec<Error>,
}

/// Bounded LRU cache of evicted rows keyed by zero-based row index.
#[derive(Default)]
struct RowCache {
    entries: HashMap<usize, (CachedRow, u64)>,
    order: VecDeque<(usize, u64)>,
    tick: u64,
}

impl RowCache {
    fn peek(&self, index: usize) -> Option<&CachedRow> {
        self.entries.get(&index).map(|(row, _)| row)
    }

    fn take(&mut self, index: usize) -> Option<CachedRow> {
        self.entries.remove(&index).map(|(row, _)| row)
    }

    fn insert(&mut self, index: usize, row: CachedRow) {
        self.tick = self.tick.wrapping_add(1);
        let stamp = self.tick;
        self.entries.insert(index, (row, stamp));
        self.order.push_back((index, stamp));
        while self.entries.len() > ROW_CACHE_CAP {
            let Some((old_index, old_stamp)) = self.order.pop_front() else {
                break;
            };
            if self
                .entries
                .get(&old_index)
                .is_some_and(|(_, current)| *current == old_stamp)
            {
                self.entries.remove(&old_index);
            }
        }
        // Keep the order queue bounded if indices are repeatedly updated.
        if self.order.len() > ROW_CACHE_CAP * 4 {
            let entries = &self.entries;
            self.order.retain(|(idx, stamp)| {
                entries
                    .get(idx)
                    .is_some_and(|(_, current)| *current == *stamp)
            });
        }
    }
}

/// Retained state for one `ui.list` from a module's last full `view` run.
struct RetainedList {
    count: usize,
    row: Function,
    row_cx: SavedCx,
    /// Node count for each row currently in `list.rows`, aligned with `list.start`.
    active_nodes: Vec<usize>,
    /// Non-fatal problems (already with `"view"` context) for active rows.
    active_problems: BTreeMap<usize, Vec<Error>>,
    /// Evicted rows kept for quick scroll-back without calling Luau again.
    cache: RowCache,
}

/// All `ui.list` closures retained from a module's last full `view` run.
#[derive(Default)]
pub(crate) struct ListRows {
    /// Non-fatal problems outside any retained `ui.list` (with `"view"` context).
    base_problems: Vec<Error>,
    /// Live total nodes across the entire view (non-list nodes plus every
    /// retained list's active rows), updated on each scoped list refresh.
    total_nodes: usize,
    lists: BTreeMap<String, RetainedList>,
}

impl ListRows {
    /// Drops all retained list closures and cached rows before a full `view`
    /// run so any captured [`crate::data::proxy::DataProxy`] roots can be
    /// reclaimed by GC before the new view acquires fresh roots.
    pub(crate) fn clear(&mut self) {
        self.base_problems.clear();
        self.total_nodes = 0;
        self.lists.clear();
    }

    /// Replaces all retained lists after a full `view` run and returns the
    /// combined non-fatal problems (with `"view"` context) for the whole view.
    pub(crate) fn replace(
        &mut self,
        base_problems: Vec<Error>,
        captured: BTreeMap<String, CapturedList>,
        total_nodes: usize,
    ) -> Vec<Error> {
        let base_problems: Vec<Error> = base_problems
            .into_iter()
            .map(|problem| problem.context("view"))
            .collect();
        let mut all_problems = base_problems.clone();
        self.base_problems = base_problems;
        self.total_nodes = total_nodes;
        self.lists.clear();
        for (id, list) in captured {
            let active_nodes = list.row_nodes.into_iter().map(|(_, n)| n).collect();
            let mut active_problems = BTreeMap::new();
            for (index, problems) in list.row_problems {
                let problems: Vec<Error> = problems
                    .into_iter()
                    .map(|problem| problem.context("view"))
                    .collect();
                all_problems.extend(problems.iter().cloned());
                active_problems.insert(index, problems);
            }
            self.lists.insert(id, RetainedList {
                count: list.count,
                row: list.row,
                row_cx: list.row_cx,
                active_nodes,
                active_problems,
                cache: RowCache::default(),
            });
        }
        all_problems
    }

    /// Rebuilds the combined view problems from `base_problems` and all active
    /// list windows after a scoped list refresh whose diagnostics changed.
    pub(crate) fn all_problems(&self) -> Vec<Error> {
        let mut problems = self.base_problems.clone();
        for list in self.lists.values() {
            for row_problems in list.active_problems.values() {
                problems.extend(row_problems.iter().cloned());
            }
        }
        problems
    }

    /// Updates `list` in place for `window`, calling `row(i)` only for indices
    /// absent from the previous window and bounded cache. Returns `None` when
    /// `id` is not retained or its count no longer matches (caller falls back
    /// to a full `view` render).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update(
        &mut self,
        id: &str,
        window: ListWindow,
        windows: &BTreeMap<String, ListWindow>,
        list: &mut List,
        sheet: &Stylesheet,
        strict: bool,
        scratch: bool,
        prepare_lua: impl FnOnce(),
        finish_lua: impl FnOnce(),
    ) -> Option<Result<ListRefresh, Error>> {
        let retained = self.lists.get_mut(id)?;
        if retained.count != list.count || retained.active_nodes.len() != list.rows.len() {
            return None;
        }
        let old_start = list.start;
        let old_end = old_start + list.rows.len();
        let old_range = old_start..old_end;
        let new_range = window.range(list.count);
        if new_range == old_range {
            return Some(Ok(ListRefresh::Unchanged));
        }

        // First identify cache misses and evaluate them before mutating `list`,
        // so any Lua or node-limit error leaves the previous rows intact.
        let old_list_nodes: usize = retained.active_nodes.iter().sum();
        let other_nodes = self.total_nodes.saturating_sub(old_list_nodes);
        let mut reused_nodes = 0usize;
        let mut missing = Vec::new();
        let mut overflow_index = None;
        for index in new_range.clone() {
            if old_range.contains(&index) {
                reused_nodes += retained.active_nodes[index - old_start];
            } else if let Some(cached) = retained.cache.peek(index) {
                reused_nodes += cached.nodes;
            } else {
                missing.push(index);
                continue;
            }
            if other_nodes + reused_nodes > MAX_NODES && overflow_index.is_none() {
                overflow_index = Some(index);
            }
        }
        if let Some(index) = overflow_index {
            return Some(Err(retained
                .row_cx
                .with_names(sheet.names())
                .index(index + 1)
                .fail(format!("more than {MAX_NODES} elements"))
                .context("view")));
        }

        let evaluated_lua = !missing.is_empty();
        let mut built = HashMap::with_capacity(missing.len());
        if evaluated_lua {
            prepare_lua();
            let mut nodes_used = other_nodes + reused_nodes;
            for index in missing {
                match read_list_row(
                    &retained.row,
                    index,
                    &retained.row_cx,
                    sheet,
                    windows,
                    strict,
                    scratch,
                    &mut nodes_used,
                ) {
                    Ok((node, nodes, problems)) => {
                        let problems = problems
                            .into_iter()
                            .map(|problem| problem.context("view"))
                            .collect();
                        built.insert(index, CachedRow {
                            node,
                            nodes,
                            problems,
                        });
                    },
                    Err(error) => {
                        finish_lua();
                        return Some(Err(error.context("view")));
                    },
                }
            }
            finish_lua();
        }

        // All newly entering rows succeeded; splice them atomically.
        let had_problems = !retained.active_problems.is_empty();
        let mut old_rows: Vec<Option<Node>> = std::mem::take(&mut list.rows)
            .into_iter()
            .map(Some)
            .collect();
        let old_nodes = std::mem::take(&mut retained.active_nodes);
        let mut old_problems = std::mem::take(&mut retained.active_problems);

        let mut new_rows = Vec::with_capacity(new_range.len());
        let mut new_nodes = Vec::with_capacity(new_range.len());
        let mut new_problems = BTreeMap::new();
        let mut instances_changed = false;

        for index in new_range.clone() {
            if old_range.contains(&index) {
                let offset = index - old_start;
                if let Some(node) = old_rows[offset].take() {
                    new_rows.push(node);
                    new_nodes.push(old_nodes[offset]);
                    if let Some(problems) = old_problems.remove(&index) {
                        new_problems.insert(index, problems);
                    }
                    continue;
                }
            }
            let entry = retained.cache.take(index).or_else(|| built.remove(&index));
            if let Some(CachedRow {
                node,
                nodes,
                problems,
            }) = entry
            {
                instances_changed |= node_has_instance(&node);
                new_rows.push(node);
                new_nodes.push(nodes);
                if !problems.is_empty() {
                    new_problems.insert(index, problems);
                }
            }
        }

        // Move rows that left the window into the bounded cache.
        for (offset, maybe_node) in old_rows.into_iter().enumerate() {
            let Some(node) = maybe_node else {
                continue;
            };
            let index = old_start + offset;
            instances_changed |= node_has_instance(&node);
            let problems = old_problems.remove(&index).unwrap_or_default();
            retained.cache.insert(index, CachedRow {
                node,
                nodes: old_nodes[offset],
                problems,
            });
        }

        let problems_changed = had_problems || !new_problems.is_empty();
        let new_list_nodes: usize = new_nodes.iter().sum();
        list.start = new_range.start;
        list.rows = new_rows;
        retained.active_nodes = new_nodes;
        retained.active_problems = new_problems;
        self.total_nodes = other_nodes + new_list_nodes;

        Some(Ok(ListRefresh::Updated {
            instances_changed,
            problems_changed,
            evaluated_lua,
        }))
    }
}

/// Finds the unique `ui.list` with `id` in `node`.
pub(crate) fn find_list<'a>(node: &'a Node, id: &str) -> Option<&'a List> {
    match node {
        Node::List(list) if list.id == id => Some(list),
        Node::List(list) => list.rows.iter().find_map(|child| find_list(child, id)),
        Node::Stack(stack) => stack.children.iter().find_map(|child| find_list(child, id)),
        Node::Panel(panel) => panel
            .actions
            .iter()
            .chain(&panel.children)
            .find_map(|child| find_list(child, id)),
        Node::Split(split) => split
            .panes
            .iter()
            .flat_map(|pane| &pane.children)
            .find_map(|child| find_list(child, id)),
        Node::Popover(popover) => popover
            .anchor
            .iter()
            .find_map(|child| find_list(child, id))
            .or_else(|| find_list(&popover.content, id)),
        Node::Overlay(overlay) => find_list(&overlay.content, id),
        Node::Image(image) => image.overlay.iter().find_map(|child| find_list(child, id)),
        _ => None,
    }
}

/// Finds the unique `ui.list` with `id` in `node`, mutably, to splice rows in place.
pub(crate) fn find_list_mut<'a>(node: &'a mut Node, id: &str) -> Option<&'a mut List> {
    match node {
        Node::List(list) => {
            if list.id == id {
                Some(list)
            } else {
                list.rows
                    .iter_mut()
                    .find_map(|child| find_list_mut(child, id))
            }
        },
        Node::Stack(stack) => stack
            .children
            .iter_mut()
            .find_map(|child| find_list_mut(child, id)),
        Node::Panel(panel) => panel
            .actions
            .iter_mut()
            .chain(&mut panel.children)
            .find_map(|child| find_list_mut(child, id)),
        Node::Split(split) => split
            .panes
            .iter_mut()
            .flat_map(|pane| &mut pane.children)
            .find_map(|child| find_list_mut(child, id)),
        Node::Popover(popover) => popover
            .anchor
            .iter_mut()
            .find_map(|child| find_list_mut(child, id))
            .or_else(|| find_list_mut(&mut popover.content, id)),
        Node::Overlay(overlay) => find_list_mut(&mut overlay.content, id),
        Node::Image(image) => image
            .overlay
            .iter_mut()
            .find_map(|child| find_list_mut(child, id)),
        _ => None,
    }
}

fn node_has_instance(node: &Node) -> bool {
    let mut found = false;
    node.instances(&mut |_| found = true);
    if !found {
        node.asleep(&mut |_| found = true);
    }
    found
}
