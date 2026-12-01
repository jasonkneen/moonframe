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
        cell::{Cell, RefCell},
        collections::HashMap,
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

thread_local! {
    /// Whether a block pick is under way.
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    /// Each document drawn while picking, by its element path.
    static SHOWN: RefCell<HashMap<String, Shown>> = RefCell::default();
    /// The height each document that does not scroll had when the pick
    /// began, kept by its view state while its blocks are a list.
    static HEIGHTS: RefCell<HashMap<EntityId, Pixels>> = RefCell::default();
    /// The part highlighted, as a range of its document's rendered text.
    static PICKED: RefCell<Option<(WeakEntity<TextViewState>, Range<usize>)>> =
        const { RefCell::new(None) };
    /// The last source split into blocks, which the pointer moves over
    /// many times.
    static PARSED: RefCell<Option<(String, Pieces)>> = const { RefCell::new(None) };
}

/// A pick begins: documents note where they are from the next frame on.
pub(crate) fn begin() {
    ACTIVE.set(true);
    SHOWN.with_borrow_mut(HashMap::clear);
    HEIGHTS.with_borrow_mut(HashMap::clear);
}

/// A pick ends: documents go back to how they were drawn.
pub(crate) fn end(cx: &mut App) {
    ACTIVE.set(false);
    SHOWN.with_borrow_mut(HashMap::clear);
    HEIGHTS.with_borrow_mut(HashMap::clear);
    PARSED.set(None);
    show(None, 0, cx);
}

/// Notes the document at `path`, while picking.
pub(super) fn note(path: &str, shown: &Shown) {
    if ACTIVE.get() {
        SHOWN.with_borrow_mut(|documents| documents.insert(path.to_owned(), shown.clone()));
    }
}

/// The range of `state`'s rendered text the pick highlights.
pub(super) fn highlighted(state: EntityId) -> Option<Range<usize>> {
    PICKED.with_borrow(|picked| {
        picked
            .as_ref()
            .filter(|(shown, _)| shown.entity_id() == state)
            .map(|(_, range)| range.clone())
    })
}

/// While picking, the height a document that does not scroll lays its
/// blocks out in as a list: the height it had when the pick began.
pub(super) fn listed_height(state: &Entity<TextViewState>, cx: &App) -> Option<Pixels> {
    if !ACTIVE.get() {
        return None;
    }
    HEIGHTS.with_borrow_mut(|heights| {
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

/// The top-level block of the document at `path` drawn under `point`.
pub(crate) fn block_at(path: &str, point: Point<Pixels>, cx: &App) -> Option<Block> {
    let shown = SHOWN.with_borrow(|documents| documents.get(path).cloned())?;
    let state = shown.borrow().clone()?;
    let view = state.upgrade()?;
    let view = view.read(cx);
    let rendered = view.rendered_text();
    let blocks = parsed(rendered.source());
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

/// Highlights part `step` of `block` (none for the block whole, which its
/// frame shows), and takes the highlight off the part shown before.
pub(crate) fn show(block: Option<&Block>, step: usize, cx: &mut App) {
    let wanted = block.and_then(|block| {
        let part = block.parts.get(step).filter(|_| step > 0)?;
        Some((block.state.clone(), part.shown.clone()?))
    });
    let unchanged = PICKED.with_borrow(|picked| {
        picked
            .as_ref()
            .map(|(state, range)| (state.entity_id(), range))
            == wanted
                .as_ref()
                .map(|(state, range)| (state.entity_id(), range))
    });
    if unchanged {
        return;
    }
    let before = PICKED.replace(wanted.clone());
    for (state, _) in before.into_iter().chain(wanted) {
        if let Some(state) = state.upgrade() {
            state.update(cx, |_, cx| cx.notify());
        }
    }
}

/// `source`'s blocks, split once for as long as it stays the same.
fn parsed(source: &str) -> Pieces {
    PARSED.with_borrow_mut(|parsed| {
        if let Some((text, pieces)) = parsed.as_ref()
            && text == source
        {
            return pieces.clone();
        }
        let pieces = Rc::new(pieces(source));
        *parsed = Some((source.to_owned(), pieces.clone()));
        pieces
    })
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
            parts(node, &mut pieces);
            pieces
        })
        .collect()
}

/// The parts inside `node`: each list item and table cell at any depth,
/// and each block straight inside a quote or a footnote.
fn parts(node: &Node, into: &mut Vec<Piece>) {
    let quoting = matches!(node, Node::Blockquote(_) | Node::FootnoteDefinition(_));
    for child in node.children().into_iter().flatten() {
        let taken = quoting || matches!(child, Node::ListItem(_) | Node::TableCell(_));
        if taken && let Some((kind, level)) = kind(child) {
            into.extend(piece(child, kind, level));
        }
        parts(child, into);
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
}
