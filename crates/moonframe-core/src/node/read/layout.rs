//! Containers and placement: stacks, panels, splits and their panes,
//! regions, popovers, overlays, lists, mounts and instances.

use super::*;

impl Build for Stack {
    const CHILDREN: bool = true;
    const KEYS: &'static [&'static [&'static str]] = &[
        TYPE,
        FRAME,
        LOOK,
        ACTION,
        EXTRAS,
        &[
            "align",
            "justify",
            "wrap",
            "spread",
            "selected",
            "drag",
            "key",
            "keys",
            "scroll_to",
            "measure",
            "outside",
        ],
        pointer::POINTER,
        ends::ENDS,
    ];

    fn build(kind: Element, fields: &Fields, tree: &mut Tree<'_>) -> Result<Self, Error> {
        let measure = match fields.get::<Data>("measure")? {
            Some(msg) => Some(Action::Send {
                to: fields.get("to")?,
                msg,
            }),
            None => None,
        };
        if measure.is_some() && Frame::from_fields(fields)?.scroll == Scroll::No {
            return Err(fields
                .cx()
                .key("measure")
                .fail("`measure` reports a scrolling row or column; give it `scroll`"));
        }
        if fields.raw("carry").is_some() && fields.get::<bool>("drag")?.unwrap_or(false) {
            return Err(fields
                .cx()
                .key("carry")
                .fail("a title bar (`drag = true`) moves the window; it can't be carried too"));
        }
        let mut stack = Self {
            look: Look::from_fields(fields)?,
            direction: match kind {
                Element::Row => Direction::Row,
                _ => Direction::Column,
            },
            frame: Frame::from_fields(fields)?,
            align: fields.get("align")?.unwrap_or(Align::Stretch),
            justify: fields.get("justify")?.unwrap_or(Justify::Start),
            wrap: fields.get("wrap")?.unwrap_or(false),
            spread: fields.get("spread")?.unwrap_or(false),
            selected: fields.get("selected")?.unwrap_or(false),
            scroll_to: fields.get("scroll_to")?,
            measure,
            outside: fields
                .get::<Data>("outside")?
                .map(|msg| -> Result<_, Error> {
                    Ok(Action::Send {
                        to: fields.get("to")?,
                        msg,
                    })
                })
                .transpose()?,
            action: Action::from_fields(fields)?,
            extras: Extras::from_fields(fields)?,
            drag: fields.get("drag")?.unwrap_or(false),
            key: fields.get::<PlainId>("key")?.map(|key| key.0),
            keys: fields.get("keys")?.unwrap_or_default(),
            pointer: Some(Pointer::from_fields(fields)?)
                .filter(|pointer| !pointer.is_empty())
                .map(Box::new),
            children: tree.children(fields)?,
            slots: fields.slots().to_vec(),
            ends: Ends::from_fields(fields)?,
        };
        scrolled::hold_along(
            &stack.frame,
            stack.direction,
            fields.items(),
            &mut stack.children,
        );
        Ok(stack)
    }
}

impl Build for Panel {
    const CHILDREN: bool = true;
    const KEYS: &'static [&'static [&'static str]] = &[TYPE, FRAME, LOOK, &["title", "actions"]];

    fn build(_: Element, fields: &Fields, tree: &mut Tree<'_>) -> Result<Self, Error> {
        let mut panel = Self {
            look: Look::from_fields(fields)?,
            title: fields.get("title")?,
            actions: tree.list(fields, "actions")?,
            frame: Frame::from_fields(fields)?,
            children: tree.children(fields)?,
        };
        scrolled::hold_along(
            &panel.frame,
            Direction::Column,
            fields.items(),
            &mut panel.children,
        );
        Ok(panel)
    }
}

impl Build for Split {
    const CHILDREN: bool = true;
    const KEYS: &'static [&'static [&'static str]] = &[TYPE, &["id", "divider", "resize", "to"]];

    fn build(kind: Element, fields: &Fields, tree: &mut Tree<'_>) -> Result<Self, Error> {
        let panes = fields
            .items()
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let cx = fields.cx().index(index + 1);
                tree.count(&cx)?;
                if kind_of(item) == Some(Element::Pane) {
                    tree.build::<Pane>(Element::Pane, item, &cx.key("pane"))
                } else {
                    Err(cx.fail("the children of a split are ui.pane"))
                }
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            direction: match kind {
                Element::Hsplit => Direction::Row,
                _ => Direction::Column,
            },
            id: fields.get("id")?,
            divider: fields.get("divider")?.unwrap_or(true),
            resize: match fields.get::<Data>("resize")? {
                Some(msg) => Some(Action::Send {
                    to: fields.get("to")?,
                    msg,
                }),
                None if fields.raw("to").is_some() => {
                    return Err(fields.cx().key("to").fail("`to` goes with `resize`"));
                },
                None => None,
            },
            panes,
        })
    }
}

/// The element type a table or [`DataProxy`] names, if it names a known one.
fn kind_of(value: &Value) -> Option<Element> {
    match value {
        Value::Table(table) => {
            let kind = table.raw_get::<String>("type").ok()?;
            Element::parse(&kind)
        },
        Value::UserData(ud) => {
            let proxy = ud.borrow::<DataProxy>().ok()?;
            match proxy.data().and_then(|data| data.get("type")) {
                Some(Data::String(kind)) => Element::parse(kind),
                _ => None,
            }
        },
        _ => None,
    }
}

impl Build for Pane {
    const CHILDREN: bool = true;
    const KEYS: &'static [&'static [&'static str]] = &[TYPE, LOOK, &[
        "size", "reset", "min", "max", "fixed", "visible", "lazy", "gap", "padding", "surface",
        "scroll",
    ]];

    fn build(_: Element, fields: &Fields, tree: &mut Tree<'_>) -> Result<Self, Error> {
        let size = fields.number("size", PIXELS)?;
        let fixed = fields.get("fixed")?.unwrap_or(false);
        if fixed && size.is_none() {
            return Err(fields.cx().key("fixed").fail("a fixed pane needs a `size`"));
        }
        Ok(Self {
            look: Look::from_fields(fields)?,
            size,
            reset: fields.number("reset", PIXELS)?,
            min: fields.number("min", PIXELS)?,
            max: fields.number("max", PIXELS)?,
            fixed,
            visible: fields.get("visible")?.unwrap_or(true),
            lazy: fields.get("lazy")?.unwrap_or(false),
            frame: Frame::from_fields(fields)?,
            children: tree.children(fields)?,
        })
    }
}

impl Build for Region {
    const KEYS: &'static [&'static [&'static str]] =
        &[TYPE, &["name", "direction", "gap", "justify"]];

    fn build(_: Element, fields: &Fields, _: &mut Tree<'_>) -> Result<Self, Error> {
        Ok(Self {
            name: fields.need("name")?,
            direction: fields.get("direction")?.unwrap_or(Direction::Column),
            gap: fields.get("gap")?.unwrap_or(Space::Normal),
            justify: fields.get("justify")?.unwrap_or(Justify::Start),
        })
    }
}

impl Build for Popover {
    const CHILDREN: bool = true;
    const KEYS: &'static [&'static [&'static str]] = &[TYPE, LOOK, &[
        "open",
        "dismiss",
        "to",
        "side",
        "align",
        "gap",
        "width",
        "keys",
        "anchor_clicks",
        "content",
    ]];

    fn build(_: Element, fields: &Fields, tree: &mut Tree<'_>) -> Result<Self, Error> {
        let content = content(fields)?;
        Ok(Self {
            look: Look::from_fields(fields)?,
            open: fields.get("open")?.unwrap_or(false),
            dismiss: fields.get("dismiss")?,
            to: fields.get("to")?,
            side: fields.get("side")?.unwrap_or(Side::Top),
            align: fields.get("align")?.unwrap_or(Anchor::Start),
            gap: fields.number("gap", 0.0..=1000.0)?.unwrap_or(6.0),
            width: fields.number("width", PIXELS)?,
            keys: fields
                .get::<crate::keys::LayerKeys>("keys")?
                .map(|keys| keys.0)
                .unwrap_or_default(),
            anchor_clicks: fields.get("anchor_clicks")?.unwrap_or(false),
            anchor: tree.children(fields)?,
            content: Box::new(tree.node(content, &fields.cx().nested("content"))?),
        })
    }
}

impl Build for Overlay {
    const KEYS: &'static [&'static [&'static str]] = &[TYPE, LOOK, &[
        "open", "dismiss", "to", "place", "backdrop", "width", "height", "keys", "content",
    ]];

    fn build(_: Element, fields: &Fields, tree: &mut Tree<'_>) -> Result<Self, Error> {
        let content = content(fields)?;
        Ok(Self {
            look: Look::from_fields(fields)?,
            open: fields.get("open")?.unwrap_or(false),
            dismiss: fields.get("dismiss")?,
            to: fields.get("to")?,
            place: fields.get("place")?.unwrap_or(Placement::Center),
            backdrop: fields.get("backdrop")?.unwrap_or(false),
            width: fields.number("width", PIXELS)?,
            height: fields.number("height", PIXELS)?,
            keys: fields
                .get::<crate::keys::LayerKeys>("keys")?
                .map(|keys| keys.0)
                .unwrap_or_default(),
            content: Box::new(tree.node(content, &fields.cx().nested("content"))?),
        })
    }
}

impl Build for List {
    const KEYS: &'static [&'static [&'static str]] = &[
        TYPE,
        FRAME,
        LOOK,
        &[
            "id",
            "count",
            "row_height",
            "row",
            "range",
            "to",
            "scroll_to",
        ],
        ends::ENDS,
    ];

    fn build(_: Element, fields: &Fields, tree: &mut Tree<'_>) -> Result<Self, Error> {
        let id = fields
            .get::<PlainId>("id")?
            .map_or_else(|| "list".to_owned(), |id| id.0);
        if !tree.lists.insert(id.clone()) {
            return Err(fields
                .cx()
                .key("id")
                .fail(format!("two lists with the id `{id}`; give each its own")));
        }
        let count = fields.need::<i64>("count")?;
        let count = usize::try_from(count)
            .ok()
            .filter(|count| *count <= MAX_ROWS)
            .ok_or_else(|| {
                fields
                    .cx()
                    .key("count")
                    .fail(format!("expected 0 to {MAX_ROWS} rows"))
            })?;
        let row_height = row_heights(fields, count)?;
        let row: mlua::Function = fields.need("row")?;
        let to: Option<String> = fields.get("to")?;
        if to.is_some() && fields.raw("range").is_none() {
            return Err(fields.cx().key("to").fail("`to` goes with a `range`"));
        }
        let window = tree.windows.get(&id).copied().unwrap_or(ListWindow::FIRST);
        let range = window.range(count);
        let cx = fields.cx().key("row");
        let mut rows = Vec::with_capacity(range.len());
        let capture = !tree.in_list_row;
        let mut row_nodes = Vec::with_capacity(if capture {
            range.len()
        } else {
            0
        });
        let mut row_problems = BTreeMap::new();
        let prev_in_list_row = tree.in_list_row;
        tree.in_list_row = true;
        let result = (|| -> Result<(), Error> {
            for index in range.clone() {
                let nodes_before = tree.nodes;
                let problems_before = tree.problems.len();
                let used_before = tree.strict.as_ref().map_or(0, |(_, used)| used.len());
                // Rows count from 1 in Lua.
                let value = row
                    .call::<Value>(index + 1)
                    .map_err(|error| Error::from(error).context(format!("row({})", index + 1)))?;
                let child = tree.child(&value, &cx.index(index + 1))?;
                if capture {
                    row_nodes.push((index, tree.nodes.saturating_sub(nodes_before)));
                    let problems = tree.drain_row_problems(problems_before, used_before);
                    if !problems.is_empty() {
                        row_problems.insert(index, problems);
                    }
                }
                rows.push(child);
            }
            Ok(())
        })();
        tree.in_list_row = prev_in_list_row;
        result?;
        if capture {
            tree.captured_lists.insert(id.clone(), CapturedList {
                count,
                row,
                row_cx: cx.save(),
                row_nodes,
                row_problems,
            });
        }
        let scrollbar = fields
            .get::<ListScrollbarKey>("scrollbar")?
            .map_or(ListScrollbar::Scrolling, |key| key.0);
        Ok(Self {
            look: Look::from_fields(fields)?,
            frame: Frame::from_fields_with_scrollbar(fields, scrollbar != ListScrollbar::Never)?,
            id,
            count,
            row_height,
            start: range.start,
            rows,
            range: fields
                .get::<Data>("range")?
                .map(|msg| Action::Send { to, msg }),
            scroll_to: fields.get("scroll_to")?,
            scrollbar,
            ends: Ends::from_scrolling_fields(fields)?,
        })
    }
}

/// `scrollbar` on `ui.list`: `"scrolling"`, `"always"`, `"hover"`, `"never"`,
/// or a boolean (`true` = `"scrolling"`, `false` = `"never"`).
struct ListScrollbarKey(ListScrollbar);

impl Read for ListScrollbarKey {
    fn read(value: &Value, cx: &Cx) -> Result<Self, Error> {
        match value {
            Value::Boolean(true) => Ok(Self(ListScrollbar::Scrolling)),
            Value::Boolean(false) => Ok(Self(ListScrollbar::Never)),
            _ => ListScrollbar::read(value, cx).map(Self),
        }
    }
}

/// The most rows a list may have; it builds only those that show.
const MAX_ROWS: usize = 10_000_000;
/// The most rows a list whose rows each have their own height may have:
/// it asks for every row's height each time the view runs.
const MAX_SIZED_ROWS: usize = 100_000;
const ROW_HEIGHT: std::ops::RangeInclusive<f32> = 1.0..=10_000.0;

/// `row_height`: a number for every row, or a function giving row `i`'s.
fn row_heights(fields: &Fields, count: usize) -> Result<RowHeights, Error> {
    let cx = fields.cx().key("row_height");
    let Some(Value::Function(height)) = fields.raw("row_height") else {
        return fields
            .number("row_height", ROW_HEIGHT)?
            .map(RowHeights::Same)
            .ok_or_else(|| cx.fail("missing: each row's height in pixels"));
    };
    if count > MAX_SIZED_ROWS {
        return Err(cx.fail(format!(
            "a function only for up to {MAX_SIZED_ROWS} rows; give one height for more"
        )));
    }
    let mut heights = Vec::with_capacity(count);
    for index in 1..=count {
        let row = height
            .call::<f32>(index)
            .map_err(|error| Error::from(error).context(format!("row_height({index})")))?;
        heights.push(crate::read::within(row, ROW_HEIGHT, &cx.index(index))?);
    }
    Ok(RowHeights::each(heights))
}

/// The element a popover or overlay floats.
fn content<'f>(fields: &'f Fields) -> Result<&'f Value, Error> {
    fields
        .raw("content")
        .ok_or_else(|| fields.cx().key("content").fail("missing"))
}

/// `ui.mount "name"` draws a mod where it is; with an `id`, it mounts an
/// instance of the mod with state of its own.
pub(super) enum Mount {
    Place(String),
    Instance(Instance),
}

impl Build for Mount {
    const KEYS: &'static [&'static [&'static str]] = &[TYPE, &["mod", "id", "props"]];

    fn build(_: Element, fields: &Fields, _: &mut Tree<'_>) -> Result<Self, Error> {
        let name: String = fields.need("mod")?;
        // A mod's name is its folder's, never a path: an instance loads
        // `mods/<name>/main.luau`.
        if !crate::entries::module_name(&name) {
            return Err(fields
                .cx()
                .key("mod")
                .fail(format!("`{name}` is not a mod name: use a-z, 0-9, - and _")));
        }
        if crate::entries::is_scratch(&name) {
            return Err(fields
                .cx()
                .key("mod")
                .fail("a scratch window's mod cannot be mounted"));
        }
        match fields.get::<PlainId>("id")? {
            Some(PlainId(id)) => Ok(Self::Instance(Instance {
                of: InstanceOf::Mod(name),
                id,
                props: fields.get("props")?.unwrap_or(Data::Nil),
            })),
            None if fields.raw("props").is_some() => Err(fields
                .cx()
                .key("props")
                .fail("props go to an instance: give it an `id`")),
            None => Ok(Self::Place(name)),
        }
    }
}

/// What `use` returns for a component that keeps state builds: an instance
/// of it.
impl Build for Instance {
    const KEYS: &'static [&'static [&'static str]] = &[TYPE, &["component", "id", "props"]];

    fn build(_: Element, fields: &Fields, _: &mut Tree<'_>) -> Result<Self, Error> {
        Ok(Self {
            of: InstanceOf::Component(fields.need("component")?),
            id: fields.need::<PlainId>("id")?.0,
            props: fields.get("props")?.unwrap_or(Data::Nil),
        })
    }
}

impl Read for TabKind {
    fn read(value: &Value, cx: &Cx) -> Result<Self, Error> {
        let fields = Fields::read(value, cx, &[&["title", "icon", "props", "report"]])?;
        Ok(Self {
            title: fields.get("title")?,
            icon: fields.get("icon")?,
            props: fields.get("props")?.unwrap_or(Data::Nil),
            report: fields.get("report")?,
        })
    }
}

/// An instance's `id`, as plain as a terminal's.
pub(super) struct PlainId(pub(super) String);

impl Read for PlainId {
    fn read(value: &Value, cx: &Cx) -> Result<Self, Error> {
        plain_id(value, cx).map(Self)
    }
}

/// An element with nothing to read: dividers and spacers.
pub(super) struct Bare;

impl Build for Bare {
    const KEYS: &'static [&'static [&'static str]] = &[TYPE];

    fn build(_: Element, _: &Fields, _: &mut Tree<'_>) -> Result<Self, Error> {
        Ok(Self)
    }
}
