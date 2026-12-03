//! Reads a `view`'s Lua tables into [`Node`]s. Each element type says which
//! keys it takes and reads them itself ([`Build`]); unknown elements and keys
//! are refused, so a typo is reported where it is.

// keep-sorted start
mod common;
mod content;
mod document;
mod embed;
mod ends;
mod input;
mod layout;
mod list_scroll;
mod map;
mod pointer;
mod revision_timeline;
mod scroll_to;
mod scrolled;
mod strict;
mod video;
// keep-sorted end

use {
    super::*,
    crate::{
        Error, Stylesheet,
        data::proxy::DataProxy,
        read::{Cx, Fields, Read, SavedCx},
    },
    common::PIXELS,
    embed::{BrowserId, plain_id},
    layout::{Bare, Mount, PlainId},
    mlua::{ObjectLike, Value},
    std::collections::{BTreeMap, BTreeSet},
};

const MAX_DEPTH: usize = 48;
pub(crate) const MAX_NODES: usize = 10_000;

/// Key groups elements share. `type` is the tag `ui` sets.
const TYPE: &[&str] = &["type"];
const FRAME: &[&str] = &[
    "gap",
    "padding",
    "grow",
    "width",
    "height",
    "surface",
    "border",
    "scroll",
    "follow",
    "scrollbar",
    "shrink",
    "self_align",
    "hug",
    "max_width",
    "max_height",
    "float",
    "area",
];
const LOOK: &[&str] = &["class", "style", "state"];
const ACTION: &[&str] = &["msg", "to", "command", "browser", "window"];
const EXTRAS: &[&str] = &["tooltip", "context", "copy"];
/// What elements without a click take of [`EXTRAS`]: the same, and the
/// `to` a `context` message goes to.
const ATTACHED: &[&str] = &["tooltip", "context", "copy", "to"];

/// A `ui.list`'s row builder captured during a full view read so scrolling
/// can evaluate only newly entering rows without re-running `view(state, app)`.
pub(crate) struct CapturedList {
    pub(crate) count: usize,
    pub(crate) row: mlua::Function,
    pub(crate) row_cx: SavedCx,
    /// Node count read for each initial row `(index, nodes)`.
    pub(crate) row_nodes: Vec<(usize, usize)>,
    /// Non-fatal problems recorded for each initial row that had any.
    pub(crate) row_problems: BTreeMap<usize, Vec<Error>>,
}

/// The full result of reading a module's view tree.
pub(crate) struct ReadView {
    pub(crate) node: Node,
    /// Non-fatal problems outside any retained `ui.list`.
    pub(crate) base_problems: Vec<Error>,
    /// Retained `ui.list` builders keyed by list `id`.
    pub(crate) lists: BTreeMap<String, CapturedList>,
    /// Total nodes read across the whole tree (including list rows).
    pub(crate) total_nodes: usize,
}

/// Reads a view and captures each `ui.list`'s `row` closure alongside
/// per-row problems so scrolling can refresh a single list in place.
pub(crate) fn read_view(
    value: &Value,
    sheet: &Stylesheet,
    windows: &BTreeMap<String, ListWindow>,
    strict: bool,
    scratch: bool,
) -> Result<ReadView, Error> {
    let mut tree = Tree {
        nodes: 0,
        problems: Vec::new(),
        halted: false,
        windows,
        lists: BTreeSet::new(),
        strict: strict.then(|| (sheet, Vec::new())),
        scratch,
        in_list_row: false,
        captured_lists: BTreeMap::new(),
    };
    let node = tree.node(value, &Cx::root(sheet.names()))?;
    tree.unstyled();
    Ok(ReadView {
        node,
        base_problems: tree.problems,
        lists: tree.captured_lists,
        total_nodes: tree.nodes,
    })
}

/// Calls `row(index + 1)` and reads the returned element for one list row,
/// enforcing the same node-count and depth limits as a full view read.
#[allow(clippy::too_many_arguments)]
pub(crate) fn read_list_row(
    row: &mlua::Function,
    index: usize,
    row_cx: &SavedCx,
    sheet: &Stylesheet,
    windows: &BTreeMap<String, ListWindow>,
    strict: bool,
    scratch: bool,
    nodes_used: &mut usize,
) -> Result<(Node, usize, Vec<Error>), Error> {
    let value = row
        .call::<Value>(index + 1)
        .map_err(|error| Error::from(error).context(format!("row({})", index + 1)))?;
    let mut tree = Tree {
        nodes: *nodes_used,
        problems: Vec::new(),
        halted: false,
        windows,
        lists: BTreeSet::new(),
        strict: strict.then(|| (sheet, Vec::new())),
        scratch,
        in_list_row: true,
        captured_lists: BTreeMap::new(),
    };
    let cx = row_cx.with_names(sheet.names()).index(index + 1);
    let node = tree.child(&value, &cx)?;
    tree.unstyled();
    let added = tree.nodes.saturating_sub(*nodes_used);
    *nodes_used = tree.nodes;
    Ok((node, added, tree.problems))
}

/// Reads a view; `sheet` resolves the color names in `style` keys. A broken
/// child becomes a [`Node::Problem`] in its place, so one mistake marks one
/// spot and the rest of the view still draws; its error is returned
/// alongside. The root, and the limits on size and depth,
/// still fail the whole view.
///
/// `windows` says which rows of each `ui.list` to build, by its `id`; a
/// list not in it builds its first rows.
///
/// With `strict`, the problems also hold [`ViewLevel::Strict`] notes: each
/// class and state no rule styles. Deprecated keys are always
/// noted, as [`ViewLevel::Deprecated`]; neither marks the view.
pub(crate) fn read(
    value: &Value,
    sheet: &Stylesheet,
    windows: &BTreeMap<String, ListWindow>,
    strict: bool,
    scratch: bool,
) -> Result<(Node, Vec<Error>), Error> {
    let view = read_view(value, sheet, windows, strict, scratch)?;
    let mut problems = view.base_problems;
    for list in view.lists.into_values() {
        for row_problems in list.row_problems.into_values() {
            problems.extend(row_problems);
        }
    }
    Ok((view.node, problems))
}

/// Each element type `ui` builds, by name, with the key groups its reader
/// takes and whether it takes children: what [`crate::schema`] describes,
/// so the schema cannot drift from the reader.
pub(crate) fn element_keys() -> Vec<(&'static str, &'static [&'static [&'static str]], bool)> {
    fn of<T: Build>() -> (&'static [&'static [&'static str]], bool) {
        (T::KEYS, T::CHILDREN)
    }
    Element::NAMES
        .iter()
        .filter_map(|name| Element::parse(name))
        .map(|kind| {
            let (keys, children) = match kind {
                Element::Row | Element::Column => of::<Stack>(),
                Element::Panel => of::<Panel>(),
                Element::Hsplit | Element::Vsplit => of::<Split>(),
                Element::Pane => of::<Pane>(),
                Element::Text => of::<Text>(),
                Element::Button => of::<Button>(),
                Element::Item => of::<Item>(),
                Element::Badge => of::<Badge>(),
                Element::Icon => of::<Icon>(),
                Element::Image => of::<Image>(),
                Element::Line => of::<Line>(),
                Element::Paths => of::<Paths>(),
                Element::RevisionTimeline => of::<RevisionTimeline>(),
                Element::Hatch => of::<Hatch>(),
                Element::Map => of::<Map>(),
                Element::Terminal => of::<Terminal>(),
                Element::Browser => of::<Browser>(),
                Element::Document => of::<Document>(),
                Element::Video => of::<Video>(),
                Element::View => of::<View>(),
                Element::Input => of::<Input>(),
                Element::Markdown => of::<Markdown>(),
                Element::Divider | Element::Spacer => of::<Bare>(),
                Element::Region => of::<Region>(),
                Element::Mount => of::<Mount>(),
                Element::Instance => of::<Instance>(),
                Element::Popover => of::<Popover>(),
                Element::Overlay => of::<Overlay>(),
                Element::List => of::<List>(),
            };
            (kind.name(), keys, children)
        })
        .collect()
}

/// An element type: the keys it takes, and how it reads them.
trait Build: Sized {
    const KEYS: &'static [&'static [&'static str]];
    /// Whether its list part holds child elements.
    const CHILDREN: bool = false;

    fn build(kind: Element, fields: &Fields, tree: &mut Tree<'_>) -> Result<Self, Error>;
}

/// The reader's state across a tree: how many elements it has read, and
/// the children it could not.
struct Tree<'w> {
    nodes: usize,
    problems: Vec<Error>,
    /// Past a limit: the whole view fails rather than marking a spot.
    halted: bool,
    /// The rows of each list to build, by id.
    windows: &'w BTreeMap<String, ListWindow>,
    /// The ids of the lists read so far, which must differ.
    lists: BTreeSet<String>,
    /// In a strict read, the stylesheet, and each class and state used.
    strict: Option<(&'w Stylesheet, Vec<strict::Used>)>,
    /// Reading a scratch mod (or an instance owned by one): plain mounts and
    /// regions would draw and mutate the app's own saved slots.
    scratch: bool,
    /// Currently reading inside a `ui.list`'s row builder.
    in_list_row: bool,
    /// Captured `ui.list` row builders for scoped scroll refresh.
    captured_lists: BTreeMap<String, CapturedList>,
}

impl Tree<'_> {
    fn node(&mut self, value: &Value, cx: &Cx) -> Result<Node, Error> {
        self.count(cx)?;
        if matches!(value, Value::String(_)) {
            return Ok(Node::Text(Text::plain(String::read(value, cx)?)));
        }
        if !crate::read::is_table_like(value) {
            return Err(cx.fail("expected an element from `ui`, or a string"));
        }
        let kind = kind(value, cx)?;
        let cx = cx.element(kind.name());
        Ok(match kind {
            Element::Row | Element::Column => Node::Stack(self.build(kind, value, &cx)?),
            Element::Panel => Node::Panel(self.build(kind, value, &cx)?),
            Element::Hsplit | Element::Vsplit => Node::Split(self.build(kind, value, &cx)?),
            Element::Pane => return Err(cx.fail("a pane goes inside ui.hsplit or ui.vsplit")),
            Element::Text => Node::Text(self.build(kind, value, &cx)?),
            Element::Button => Node::Button(self.build(kind, value, &cx)?),
            Element::Item => Node::Item(self.build(kind, value, &cx)?),
            Element::Badge => Node::Badge(self.build(kind, value, &cx)?),
            Element::Icon => Node::Icon(self.build(kind, value, &cx)?),
            Element::Image => Node::Image(self.build(kind, value, &cx)?),
            Element::Line => Node::Line(self.build(kind, value, &cx)?),
            Element::Paths => Node::Paths(self.build(kind, value, &cx)?),
            Element::RevisionTimeline => Node::RevisionTimeline(self.build(kind, value, &cx)?),
            Element::Hatch => Node::Hatch(self.build(kind, value, &cx)?),
            Element::Map => Node::Map(self.build(kind, value, &cx)?),
            Element::Terminal => Node::Terminal(self.build(kind, value, &cx)?),
            Element::Browser => Node::Browser(self.build(kind, value, &cx)?),
            Element::Document => Node::Document(self.build(kind, value, &cx)?),
            Element::Video => Node::Video(self.build(kind, value, &cx)?),
            Element::View => Node::View(self.build(kind, value, &cx)?),
            Element::Input => Node::Input(self.build(kind, value, &cx)?),
            Element::Markdown => Node::Markdown(self.build(kind, value, &cx)?),
            Element::Divider => self
                .build::<Bare>(kind, value, &cx)
                .map(|_| Node::Divider)?,
            Element::Spacer => self.build::<Bare>(kind, value, &cx).map(|_| Node::Spacer)?,
            Element::Region if self.scratch => {
                return Err(cx.fail("a scratch mod cannot draw a `ui.region`"));
            },
            Element::Region => Node::Region(self.build(kind, value, &cx)?),
            Element::Mount => match self.build::<Mount>(kind, value, &cx)? {
                Mount::Place(_) if self.scratch => {
                    return Err(cx.fail(
                        "a scratch mod's `ui.mount` needs an `id` so its state stays separate",
                    ));
                },
                Mount::Place(name) => Node::Mount(name),
                Mount::Instance(instance) => Node::Instance(instance),
            },
            Element::Instance => Node::Instance(self.build(kind, value, &cx)?),
            Element::Popover => Node::Popover(self.build(kind, value, &cx)?),
            Element::Overlay => Node::Overlay(self.build(kind, value, &cx)?),
            Element::List => Node::List(self.build(kind, value, &cx)?),
        })
    }

    fn build<T: Build>(&mut self, kind: Element, value: &Value, cx: &Cx) -> Result<T, Error> {
        let fields = Fields::read(value, cx, T::KEYS)?;
        let line = fields.line();
        let stamp = |error: Error| {
            error.with(|detail| {
                if detail.line.is_none() {
                    detail.line = line;
                }
            })
        };
        if !T::CHILDREN && !fields.items().is_empty() {
            return Err(stamp(cx.fail("takes no children")));
        }
        self.deprecated(kind, &fields);
        self.used(&fields);
        T::build(kind, &fields, self).map_err(stamp)
    }

    fn children(&mut self, fields: &Fields) -> Result<Vec<Node>, Error> {
        self.nodes(fields.items(), fields.cx())
    }

    /// A list key of elements, such as a panel's `actions`.
    fn list(&mut self, fields: &Fields, key: &str) -> Result<Vec<Node>, Error> {
        let items = fields.get::<Vec<Value>>(key)?.unwrap_or_default();
        self.nodes(&items, &fields.cx().key(key))
    }

    fn nodes(&mut self, items: &[Value], cx: &Cx) -> Result<Vec<Node>, Error> {
        let mut nodes = items
            .iter()
            .enumerate()
            .map(|(index, item)| self.child(item, &cx.index(index + 1)))
            .collect::<Result<Vec<_>, _>>()?;
        // A key names one child among its siblings: two with the same one
        // would share a place, and so its size and animations.
        let mut keys = BTreeSet::new();
        for (index, node) in nodes.iter_mut().enumerate() {
            if let Node::Stack(Stack { key: Some(key), .. }) = node
                && !keys.insert(key.clone())
            {
                let error = cx.index(index + 1).key("key").fail(format!(
                    "a sibling already has the key `{key}`; keys differ among siblings"
                ));
                *node = Node::Problem(error.to_string());
                self.problems.push(error);
            }
        }
        Ok(nodes)
    }

    /// A child element; one that fails to read becomes a [`Node::Problem`]
    /// in its place, unless a limit halted the whole view.
    fn child(&mut self, value: &Value, cx: &Cx) -> Result<Node, Error> {
        match self.node(value, cx) {
            Err(error) if !self.halted => {
                let error = error.with(crate::diagnostic::suggest);
                let problem = Node::Problem(error.explained());
                self.problems.push(error);
                Ok(problem)
            },
            read => read,
        }
    }

    fn count(&mut self, cx: &Cx) -> Result<(), Error> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            self.halted = true;
            return Err(cx.fail(format!("more than {MAX_NODES} elements")));
        }
        if cx.depth() >= MAX_DEPTH {
            self.halted = true;
            return Err(cx.fail(format!("nested deeper than {MAX_DEPTH}")));
        }
        Ok(())
    }
}

/// The element type a table's or [`DataProxy`]'s `type` names.
fn kind(value: &Value, cx: &Cx) -> Result<Element, Error> {
    let raw = match value {
        Value::Table(table) => table.raw_get::<Value>("type")?,
        Value::UserData(ud) if ud.is::<DataProxy>() => ud.get::<Value>("type")?,
        _ => Value::Nil,
    };
    match raw {
        Value::Nil => Err(cx.fail("a table without `type`; build elements with `ui`")),
        kind => Element::read(&kind, &cx.key("type")),
    }
}
