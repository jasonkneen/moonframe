//! `app:pick-block` in a document. While a pick is under way each document
//! notes where it is drawn, and one that does not scroll lays its blocks out
//! as a list of the height it had, so where each top-level block is drawn is
//! known exactly. The pointer frames the top-level block under it; ↓ and ↑
//! step through the parts inside it (a list's items, a table's cells, a
//! quote's paragraphs), which the document highlights.

use {
    super::{outline, selection::Shown},
    ::markdown::{mdast::Node, to_mdast},
    gpui_kit::{
        component::text::{RenderedText, TextViewState},
        *,
    },
    std::{
        cell::RefCell,
        collections::HashMap,
        hash::{DefaultHasher, Hash, Hasher},
        ops::Range,
        rc::Rc,
    },
};

/// One block of a document's source, or a part inside one.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Piece {
    kind: &'static str,
    level: Option<u8>,
    /// Bytes of the source it is written in.
    source: Range<usize>,
    /// Its text, for when the view's text has no range for it.
    plain: String,
}

/// Each top-level block of a document: the block itself, then its parts.
type Pieces = Rc<Vec<Vec<Piece>>>;

/// How many sources stay split, for a pointer moving between documents.
const KEPT: usize = 8;
/// How deep ↓ steps: a list in a list in a quote is a few; a source nested
/// far deeper is a mod's mistake, or worse.
const DEEPEST: usize = 32;

/// A block pick under way in one window.
#[derive(Default)]
struct Picking {
    /// Each document drawn, by its element path.
    shown: HashMap<String, Shown>,
    /// The height each document that does not scroll had when the pick
    /// began, by its view state, while its blocks are a list.
    heights: HashMap<EntityId, Pixels>,
    /// The part highlighted, as a range of its document's rendered text.
    picked: Option<(WeakEntity<TextViewState>, Range<usize>)>,
}

/// Sources split into blocks, off the window's thread.
#[derive(Default)]
struct Split {
    /// The latest last.
    done: Vec<(String, Pieces)>,
    /// Being split, by the source's hash, with at most one callback waiting
    /// per window picking in that source.
    pending: HashMap<u64, HashMap<WindowId, Ready>>,
}

/// What runs once a source is split.
type Ready = Box<dyn FnOnce(&mut App)>;

thread_local! {
    static PICKS: RefCell<HashMap<WindowId, Picking>> = RefCell::default();
    static SPLIT: RefCell<Split> = RefCell::default();
}

/// A pick begins in `window`: its documents note where they are from the
/// next frame on.
pub(crate) fn begin(window: WindowId) {
    PICKS.with_borrow_mut(|picks| picks.insert(window, Picking::default()));
}

/// The pick in `window` ends: its documents go back to how they were drawn.
pub(crate) fn end(window: WindowId, cx: &mut App) {
    let picked = PICKS.with_borrow_mut(|picks| {
        let picked = picks.remove(&window).and_then(|picking| picking.picked);
        if picks.is_empty() {
            SPLIT.set(Split::default());
        } else {
            SPLIT.with_borrow_mut(|split| {
                for waiting in split.pending.values_mut() {
                    waiting.remove(&window);
                }
            });
        }
        picked
    });
    if let Some(state) = picked.and_then(|(state, _)| state.upgrade()) {
        state.update(cx, |_, cx| cx.notify());
    }
}

/// Notes the document at `path`, in a window picking.
pub(super) fn note(window: Option<WindowId>, path: &str, shown: &Shown) {
    let Some(window) = window else {
        return;
    };
    PICKS.with_borrow_mut(|picks| {
        if let Some(picking) = picks.get_mut(&window) {
            picking.shown.insert(path.to_owned(), shown.clone());
        }
    });
}

/// The range of `state`'s rendered text the pick in `window` highlights.
pub(super) fn highlighted(window: WindowId, state: EntityId) -> Option<Range<usize>> {
    PICKS.with_borrow(|picks| {
        let (shown, range) = picks.get(&window)?.picked.as_ref()?;
        (shown.entity_id() == state).then(|| range.clone())
    })
}

/// While `window` picks, the height a document that does not scroll lays
/// its blocks out in as a list: the height it had when the pick began.
pub(super) fn listed_height(
    window: WindowId,
    state: &Entity<TextViewState>,
    cx: &App,
) -> Option<Pixels> {
    PICKS.with_borrow_mut(|picks| {
        let heights = &mut picks.get_mut(&window)?.heights;
        if let Some(height) = heights.get(&state.entity_id()) {
            return Some(*height);
        }
        let height = state.read(cx).bounds().size.height;
        (height > px(0.)).then(|| *heights.entry(state.entity_id()).or_insert(height))
    })
}

/// A top-level block of a document, framed by the pointer.
pub(crate) struct Block {
    /// Where it is drawn, in window coordinates.
    pub(crate) bounds: Bounds<Pixels>,
    /// The block whole, then the parts inside it.
    pub(crate) parts: Vec<Part>,
    index: usize,
    state: WeakEntity<TextViewState>,
}

impl Block {
    /// Whether `other` is the same block of the same document.
    pub(crate) fn same(&self, other: &Block) -> bool {
        self.index == other.index && self.state.entity_id() == other.state.entity_id()
    }
}

/// A block, or a part inside one, as the pick hands it over.
pub(crate) struct Part {
    pub(crate) kind: &'static str,
    pub(crate) level: Option<u8>,
    /// Its whole text, as the view shows it.
    pub(crate) text: String,
    /// Its source.
    pub(crate) markdown: String,
    /// Where it is in the view's rendered text, to highlight.
    shown: Option<Range<usize>>,
}

impl Part {
    fn of(piece: &Piece, rendered: &RenderedText) -> Self {
        let shown = rendered.range_for_source(piece.source.clone());
        let text = shown
            .clone()
            .and_then(|range| rendered.as_str().get(range))
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map_or_else(|| piece.plain.clone(), str::to_owned);
        let markdown = rendered
            .source()
            .get(piece.source.clone())
            .unwrap_or_default()
            .trim_end()
            .to_owned();
        Self {
            kind: piece.kind,
            level: piece.level,
            text,
            markdown,
            shown,
        }
    }
}

/// The top-level block of the document at `path` in `window` drawn under
/// `point`. A source not split yet is split off the window's thread, and
/// `ready` runs once it is, to look again.
pub(crate) fn block_at(
    window: WindowId,
    path: &str,
    point: Point<Pixels>,
    cx: &App,
    ready: impl FnOnce(&mut App) + 'static,
) -> Option<Block> {
    let shown = PICKS.with_borrow(|picks| picks.get(&window)?.shown.get(path).cloned())?;
    let state = shown.borrow().clone()?;
    let view = state.upgrade()?;
    let view = view.read(cx);
    let rendered = view.rendered_text();
    let blocks = split(window, rendered.source(), cx, ready)?;
    let list = view.list_state();
    let top = list.logical_scroll_top().item_ix;
    let (index, bounds) = (top..blocks.len().min(list.item_count()))
        .map_while(|index| list.bounds_for_item(index).map(|bounds| (index, bounds)))
        .find(|(_, bounds)| bounds.top() <= point.y && point.y < bounds.bottom())?;
    let parts = blocks[index]
        .iter()
        .map(|piece| Part::of(piece, &rendered))
        .collect();
    Some(Block {
        bounds,
        parts,
        index,
        state,
    })
}

/// Highlights part `step` of `block` in `window` (none for the block
/// whole, which its frame shows), and takes the highlight off the part
/// shown before.
pub(crate) fn show(window: WindowId, block: Option<&Block>, step: usize, cx: &mut App) {
    let wanted = block.and_then(|block| {
        let part = block.parts.get(step).filter(|_| step > 0)?;
        Some((block.state.clone(), part.shown.clone()?))
    });
    let key = |picked: &Option<(WeakEntity<TextViewState>, Range<usize>)>| {
        picked
            .as_ref()
            .map(|(state, range)| (state.entity_id(), range.clone()))
    };
    let before = PICKS.with_borrow_mut(|picks| {
        let picking = picks.get_mut(&window)?;
        (key(&picking.picked) != key(&wanted))
            .then(|| std::mem::replace(&mut picking.picked, wanted.clone()))
    });
    let Some(before) = before else {
        return;
    };
    for (state, _) in before.into_iter().chain(wanted) {
        if let Some(state) = state.upgrade() {
            state.update(cx, |_, cx| cx.notify());
        }
    }
}

/// `source`'s blocks, if it is split; else it is split off the window's
/// thread, as a mod's source may take long to, and `ready` runs once it is.
/// At most one callback is kept per window, so pointer moves while a split
/// runs do not queue duplicate work.
fn split(
    window: WindowId,
    source: &str,
    cx: &App,
    ready: impl FnOnce(&mut App) + 'static,
) -> Option<Pieces> {
    let found = SPLIT.with_borrow(|split| {
        split
            .done
            .iter()
            .find(|(text, _)| text == source)
            .map(|(_, pieces)| pieces.clone())
    });
    if found.is_some() {
        return found;
    }
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    let key = hasher.finish();
    let started = SPLIT.with_borrow_mut(|split| {
        let already = split.pending.contains_key(&key);
        split
            .pending
            .entry(key)
            .or_default()
            .insert(window, Box::new(ready));
        already
    });
    if started {
        return None;
    }
    let source = source.to_owned();
    let task = cx.background_spawn(async move {
        let pieces = pieces(&source);
        (source, pieces)
    });
    cx.spawn(async move |cx| {
        let (source, pieces) = task.await;
        let waiting = SPLIT.with_borrow_mut(|split| {
            if split.done.len() >= KEPT {
                split.done.remove(0);
            }
            split.done.push((source, Rc::new(pieces)));
            split.pending.remove(&key).unwrap_or_default()
        });
        cx.update(|cx| {
            for ready in waiting.into_values() {
                ready(cx);
            }
        });
    })
    .detach();
    None
}

/// Each top-level block of `source`, with the parts inside it ↓ steps
/// through, in reading order.
fn pieces(source: &str) -> Vec<Vec<Piece>> {
    let Ok(Node::Root(root)) = to_mdast(source, &outline::options()) else {
        return Vec::new();
    };
    root.children
        .iter()
        .map(|node| {
            let (kind, level) = kind(node).unwrap_or(("block", None));
            let mut pieces = Vec::from_iter(piece(node, kind, level));
            parts(node, &mut pieces, 0);
            pieces
        })
        .collect()
}

/// The parts inside `node`: each list item and table cell, down to
/// [`DEEPEST`], and each block straight inside a quote or a footnote.
fn parts(node: &Node, into: &mut Vec<Piece>, depth: usize) {
    if depth > DEEPEST {
        return;
    }
    let quoting = matches!(node, Node::Blockquote(_) | Node::FootnoteDefinition(_));
    for child in node.children().into_iter().flatten() {
        let taken = quoting || matches!(child, Node::ListItem(_) | Node::TableCell(_));
        if taken && let Some((kind, level)) = kind(child) {
            into.extend(piece(child, kind, level));
        }
        parts(child, into, depth + 1);
    }
}

fn piece(node: &Node, kind: &'static str, level: Option<u8>) -> Option<Piece> {
    let position = node.position()?;
    Some(Piece {
        kind,
        level,
        source: position.start.offset..position.end.offset,
        plain: node.to_string(),
    })
}

/// What `app:pick-block` calls a block of this type.
fn kind(node: &Node) -> Option<(&'static str, Option<u8>)> {
    Some(match node {
        Node::Paragraph(_) => ("paragraph", None),
        Node::Heading(heading) => ("heading", Some(heading.depth)),
        Node::List(_) => ("list", None),
        Node::ListItem(_) => ("list-item", None),
        Node::Blockquote(_) => ("quote", None),
        Node::Table(_) => ("table", None),
        Node::TableCell(_) => ("table-cell", None),
        Node::Code(_) => ("code", None),
        Node::Definition(_) | Node::FootnoteDefinition(_) => ("definition", None),
        Node::Math(_) => ("math", None),
        Node::Html(_) => ("html", None),
        Node::ThematicBreak(_) => ("break", None),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::pieces;

    /// Each block's pieces, as kind, level and source.
    fn split(source: &str) -> Vec<Vec<(&'static str, Option<u8>, &str)>> {
        pieces(source)
            .into_iter()
            .map(|block| {
                block
                    .into_iter()
                    .map(|piece| (piece.kind, piece.level, &source[piece.source]))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn each_top_level_block_is_one_with_its_source() {
        let source = "# Acme\n\nShips **today**.\n\n```sh\nmake\n```\n\n---\n";
        assert_eq!(split(source), [
            vec![("heading", Some(1), "# Acme")],
            vec![("paragraph", None, "Ships **today**.")],
            vec![("code", None, "```sh\nmake\n```")],
            vec![("break", None, "---")],
        ]);
    }

    #[test]
    fn a_list_steps_through_its_items_nested_ones_in_reading_order() {
        let source = "- one\n- two\n  - two a\n- three\n";
        let blocks = split(source);
        assert_eq!(blocks.len(), 1);
        let kinds: Vec<_> = blocks[0]
            .iter()
            .map(|(kind, _, text)| (*kind, *text))
            .collect();
        assert_eq!(kinds, [
            ("list", source.trim_end()),
            ("list-item", "- one"),
            ("list-item", "- two\n  - two a"),
            ("list-item", "- two a"),
            ("list-item", "- three"),
        ]);
    }

    #[test]
    fn a_table_steps_through_its_cells_row_by_row() {
        let source = "| Item | Cost |\n| --- | --- |\n| Bolt | 2 |\n";
        let cells: Vec<_> = split(source)[0]
            .iter()
            .skip(1)
            .map(|(kind, _, text)| (*kind, text.trim().trim_matches('|').trim().to_owned()))
            .collect();
        assert_eq!(cells, [
            ("table-cell", "Item".to_owned()),
            ("table-cell", "Cost".to_owned()),
            ("table-cell", "Bolt".to_owned()),
            ("table-cell", "2".to_owned()),
        ]);
    }

    #[test]
    fn a_quote_steps_through_the_blocks_in_it() {
        let source = "> First thought.\n>\n> - a point\n";
        let blocks = split(source);
        let kinds: Vec<_> = blocks[0].iter().map(|(kind, ..)| *kind).collect();
        assert_eq!(kinds, ["quote", "paragraph", "list", "list-item"]);
    }

    #[test]
    fn a_definition_is_a_block_and_frontmatter_one_too() {
        let source = "---\ntitle: acme\n---\n\n[acme]: https://example.com\n";
        let kinds: Vec<_> = split(source).iter().map(|block| block[0].0).collect();
        assert_eq!(kinds, ["block", "definition"]);
    }

    #[gpui_kit::test]
    fn a_pending_split_runs_at_most_one_callback_per_window(cx: &mut gpui_kit::TestAppContext) {
        let source = "# Shared\n\nOne paragraph.\n";
        let (first, second) = (gpui_kit::WindowId::from(1), gpui_kit::WindowId::from(2));
        let ran = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update(|cx| {
            // Multiple pointer moves in one window replace its callback instead of queuing work.
            let log = ran.clone();
            assert!(
                super::split(first, source, cx, move |_| log.borrow_mut().push((1, 1))).is_none()
            );
            let log = ran.clone();
            assert!(
                super::split(first, source, cx, move |_| log.borrow_mut().push((1, 2))).is_none()
            );
            // Another window picking the same source still hears it once.
            let log = ran.clone();
            assert!(
                super::split(second, source, cx, move |_| log.borrow_mut().push((2, 1))).is_none()
            );
        });
        cx.run_until_parked();
        let mut got = ran.borrow().clone();
        got.sort_unstable();
        assert_eq!(got, vec![(1, 2), (2, 1)]);
        super::SPLIT.set(super::Split::default());
    }
}
