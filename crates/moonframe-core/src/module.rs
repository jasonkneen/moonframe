//! One loaded module: its own sealed Luau state, its definition, and its
//! state between calls.

mod list_rows;

pub(crate) use list_rows::{ListRefresh, find_list, find_list_mut};

use {
    crate::{
        About, AppMenu, Chrome, Data, Error, Keys, List, ListWindow, ModWindowSize, Node, Rules,
        SHELL, Stylesheet, TabKind,
        component::Library,
        data::SharedData,
        menus::Menus,
        node,
        peaks::Peaks,
        read::{Cx, Fields, NO_NAMES, Read},
        vm::{self, Meter},
    },
    mlua::{Function, Lua, Table, Value},
    std::{
        cell::RefCell,
        collections::{BTreeMap, BTreeSet},
        rc::Rc,
    },
};

/// What a view gets as `app`, by key. Each slice lives in a [`SharedData`] so
/// unchanged host data is cloned, compared, and size-cached in O(1) across
/// renders and VMs.
pub(crate) type AppData = BTreeMap<String, SharedData>;

/// The keys of `app` a view read: it is drawn again only when one of
/// them changes. Going through all of `app` reads every key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Reads {
    Keys(BTreeSet<String>),
    #[default]
    All,
}

/// How a view sees `app`: an empty table whose keys are filled in as the
/// view reads them, so only what it reads crosses into Luau, and the reads
/// are counted.
struct Lens {
    /// The `app` of the view being drawn.
    app: Rc<RefCell<Rc<AppData>>>,
    reads: Rc<RefCell<Reads>>,
    meta: Table,
}

impl Lens {
    fn new(lua: &Lua) -> mlua::Result<Self> {
        let app = Rc::new(RefCell::new(Rc::new(AppData::new())));
        let reads = Rc::new(RefCell::new(Reads::Keys(BTreeSet::new())));
        let meta = lua.create_table()?;
        let (from, seen) = (app.clone(), reads.clone());
        let index = lua.create_function(move |lua, (table, key): (Table, Value)| {
            let Value::String(name) = &key else {
                return Ok(Value::Nil);
            };
            let name = name.to_string_lossy();
            if let Reads::Keys(keys) = &mut *seen.borrow_mut() {
                keys.insert(name.clone());
            }
            let data = from.borrow().get(&name).cloned();
            let value = match data {
                Some(data) => crate::data::proxy::to_lua(&data, lua)?,
                None => Value::Nil,
            };
            // Read once per view: the next read finds it in place.
            table.raw_set(key, value.clone())?;
            Ok(value)
        })?;
        let (from, seen) = (app.clone(), reads.clone());
        let iter = lua.create_function(move |lua, table: Table| {
            *seen.borrow_mut() = Reads::All;
            let current = from.borrow().clone();
            for (name, data) in current.iter() {
                if table.raw_get::<Value>(name.as_str())?.is_nil() {
                    table.raw_set(name.as_str(), crate::data::proxy::to_lua(data, lua)?)?;
                }
            }
            let next = lua.globals().get::<Function>("next")?;
            Ok((next, table))
        })?;
        meta.raw_set("__index", index)?;
        meta.raw_set("__iter", iter)?;
        meta.set_readonly(true);
        Ok(Self { app, reads, meta })
    }

    /// A fresh `app` table showing `app`, with no reads yet.
    fn open(&self, lua: &Lua, app: &Rc<AppData>) -> mlua::Result<Table> {
        *self.app.borrow_mut() = app.clone();
        *self.reads.borrow_mut() = Reads::Keys(BTreeSet::new());
        let table = lua.create_table()?;
        table.set_metatable(Some(self.meta.clone()))?;
        Ok(table)
    }

    /// Updates the backing `app` for deferred list row calls without clearing
    /// the keys recorded so far.
    fn set_app(&self, app: &Rc<AppData>) {
        *self.app.borrow_mut() = app.clone();
    }

    /// What the view read since [`Lens::open`].
    fn reads(&self) -> Reads {
        self.reads.borrow().clone()
    }
}

/// Where a mod asks to be placed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    /// The region the shell draws this mod in, if any.
    pub region: Option<String>,
    /// Position within the region; lower comes first, then by name.
    pub order: i64,
    pub title: Option<String>,
    /// Offered as a kind of tab: tab bars mount an instance of it per tab.
    pub tab: Option<TabKind>,
    /// The size of its own window (`window = { size, min_size }`), when it
    /// opens in one.
    pub window: Option<ModWindowSize>,
}

/// What `main.luau` returns: `mod { init, update, view, ... }`; or, for a
/// component that keeps state, its `init`, `update` and `build`.
struct Definition {
    init: Option<Function>,
    update: Option<Function>,
    view: Function,
    /// A component's `build(props, state, app)`, called in place of a mod's
    /// `view(state, app, props)`.
    component: bool,
    /// Topics it hears: names, or prefixes ending in `*`.
    subscribe: Vec<String>,
    /// Rules for what this mod draws, read when it renders so color names
    /// follow the current stylesheet.
    styles: Option<Value>,
    /// The window the shell asks for; a mod's `window` is the size of its
    /// own, in [`Meta`].
    window: Option<Chrome>,
    /// The shell's menus and About panel; `main.luau` only, too.
    menus: Option<Menus>,
    about: Option<About>,
    /// Keys it takes anywhere in the window, while nothing nearer the
    /// keystroke (an overlay, a text field, a terminal) does.
    keys: Keys,
    /// Sent with the files or picture pasted while no text field or
    /// terminal has focus.
    paste: Option<Data>,
    meta: Meta,
}

impl Definition {
    /// `shell` says how `window` reads: the main window's chrome, or the
    /// size of a mod's own window.
    fn read(value: &Value, cx: &Cx, shell: bool) -> Result<Self, Error> {
        if !matches!(value, Value::Table(_)) {
            return Err(cx.fail("main.luau must return mod { ... }"));
        }
        let fields = Fields::read(value, cx, &[&[
            "init",
            "update",
            "view",
            "region",
            "order",
            "title",
            "styles",
            "window",
            "subscribe",
            "tab",
            "menus",
            "about",
            "keys",
            "paste",
        ]])?;
        Ok(Self {
            init: fields.get("init")?,
            update: fields.get("update")?,
            view: fields.need("view")?,
            component: false,
            subscribe: fields.get("subscribe")?.unwrap_or_default(),
            styles: fields.raw("styles").cloned(),
            window: if shell {
                fields.get("window")?
            } else {
                None
            },
            menus: fields.get("menus")?,
            about: fields.get("about")?,
            keys: fields.get("keys")?.unwrap_or_default(),
            paste: fields.get("paste")?,
            meta: Meta {
                region: fields.get("region")?,
                order: fields.get("order")?.unwrap_or(0),
                title: fields.get("title")?,
                tab: fields.get("tab")?,
                window: if shell {
                    None
                } else {
                    fields.get("window")?
                },
            },
        })
    }
}

/// A message `update` sends on: `{ to = "mod", msg = ... }`.
pub(crate) struct Send {
    pub(crate) to: String,
    pub(crate) msg: Data,
}

impl Read for Send {
    fn read(value: &Value, cx: &Cx) -> Result<Self, Error> {
        let fields = Fields::read(value, cx, &[&["to", "msg"]])?;
        Ok(Self {
            to: fields.need("to")?,
            msg: fields.get("msg")?.unwrap_or(Data::Nil),
        })
    }
}

pub(crate) struct Module {
    lua: Lua,
    meter: Meter,
    peaks: Peaks,
    lens: Lens,
    definition: Definition,
    state: Value,
    /// What an instance was mounted with; nil for a mod in its own place.
    props: Value,
    /// What `init` sent, for the workspace to deliver once it is loaded.
    pending: Vec<Send>,
    /// Set when a menu item's check mark followed the state; taken by
    /// [`Module::take_menus_changed`].
    menus_changed: bool,
    /// Retained `ui.list` row closures and bounded row cache from the last view.
    lists: list_rows::ListRows,
    /// Whether this module is a scratch mod or an instance owned by one.
    scratch: bool,
}

impl Module {
    /// Runs `source` and its `init`. `previous` is the state the module had
    /// before a reload, so an edit does not lose what the user was doing,
    /// or, when `restored`, what an earlier run saved.
    pub(crate) fn load(
        name: &str,
        source: &str,
        previous: Option<&Data>,
        restored: bool,
        props: Option<&Data>,
        library: &Library,
    ) -> Result<Self, Error> {
        let meter = Meter::default();
        let lua = vm::open(name, &meter, library, vm::MEMORY)?;
        let value = vm::text(&lua, source, name).eval::<Value>()?;
        let definition = Definition::read(&value, &Cx::root(&NO_NAMES), name == SHELL)?;
        if (definition.menus.is_some() || definition.about.is_some()) && name != SHELL {
            return Err(Error::new(
                "menus and about: only the shell (main.luau) sets them",
            ));
        }
        let peaks = Peaks::new(name, vm::MEMORY, vm::INTERRUPTS);
        Self::start(
            lua,
            meter,
            peaks,
            definition,
            previous,
            restored,
            props,
            crate::entries::is_scratch(name),
        )
    }

    /// An instance of the component `component`, which keeps state: it has
    /// `update`, and its `build` takes `(props, state, app)`.
    pub(crate) fn load_component(
        name: &str,
        component: &str,
        previous: Option<&Data>,
        restored: bool,
        props: Option<&Data>,
        library: &Library,
    ) -> Result<Self, Error> {
        let meter = Meter::default();
        let lua = vm::open(name, &meter, library, vm::SMALL_MEMORY)?;
        let table = library.definition(&lua, component)?;
        let update = table.get::<Option<Function>>("update")?;
        if update.is_none() {
            return Err(Error::new(format!(
                "component `{component}` keeps no state (it has no `update`), so it is not mounted with an id"
            )));
        }
        let definition = Definition {
            init: table.get("init")?,
            update,
            view: table.get("build")?,
            component: true,
            subscribe: table
                .get::<Option<Vec<String>>>("subscribe")?
                .unwrap_or_default(),
            styles: table.get::<Option<Value>>("styles")?,
            window: None,
            menus: None,
            about: None,
            keys: Keys::default(),
            paste: None,
            meta: Meta::default(),
        };
        let peaks = Peaks::new(name, vm::SMALL_MEMORY, vm::INTERRUPTS);
        Self::start(
            lua,
            meter,
            peaks,
            definition,
            previous,
            restored,
            props,
            crate::entries::is_scratch(name),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn start(
        lua: Lua,
        meter: Meter,
        peaks: Peaks,
        definition: Definition,
        previous: Option<&Data>,
        restored: bool,
        props: Option<&Data>,
        scratch: bool,
    ) -> Result<Self, Error> {
        let read_peaks = || peaks.read(lua.used_memory(), meter.used());
        // Loading ran its top level, on a count `init` starts over.
        read_peaks();
        let previous = match previous {
            Some(previous) => previous.to_lua(&lua)?,
            None => Value::Nil,
        };
        let props = match props {
            Some(props) => props.to_lua(&lua)?,
            None => Value::Nil,
        };
        // `init` returns the state, and optionally sends, as `update` does:
        // a tab bar announces its tabs as it starts.
        let (state, pending) = match &definition.init {
            Some(init) => {
                meter.reset();
                let (state, sends) = init
                    .call::<(Value, Value)>((previous, props.clone(), restored))
                    .inspect(|_| read_peaks())
                    .map_err(|error| Error::from(error).context("init"))?;
                let sends = Option::<Vec<Send>>::read(&sends, &Cx::root(&NO_NAMES).key("sends"))
                    .map_err(|error| error.context("init"))?;
                (state, sends.unwrap_or_default())
            },
            None => (previous, Vec::new()),
        };
        let mut module = Self {
            pending,
            lens: Lens::new(&lua)?,
            lua,
            meter,
            peaks,
            definition,
            state,
            props,
            menus_changed: false,
            lists: list_rows::ListRows::default(),
            scratch,
        };
        module.mark_menus();
        module.menus_changed = false;
        Ok(module)
    }

    /// Ticks each menu item whose `checked` values the state now has.
    fn mark_menus(&mut self) {
        let Some(menus) = &mut self.definition.menus else {
            return;
        };
        for menu in &mut menus.0 {
            for entry in &mut menu.items {
                let crate::MenuEntry::Item(item) = entry else {
                    continue;
                };
                let Some(check) = &item.check else {
                    continue;
                };
                let on = match &self.state {
                    Value::Table(state) => check.iter().all(|(key, want)| {
                        state
                            .raw_get::<Value>(key.as_str())
                            .ok()
                            .and_then(|value| Data::read(&value).ok())
                            .is_some_and(|value| &value == want)
                    }),
                    Value::UserData(ud) => ud
                        .borrow::<crate::data::proxy::DataProxy>()
                        .ok()
                        .is_some_and(|proxy| {
                            check.iter().all(|(key, want)| {
                                proxy.data().and_then(|d| d.get(key)) == Some(want)
                            })
                        }),
                    _ => false,
                };
                if on != item.checked {
                    item.checked = on;
                    self.menus_changed = true;
                }
            }
        }
    }

    /// Whether a check mark changed since the last call.
    pub(crate) fn take_menus_changed(&mut self) -> bool {
        std::mem::take(&mut self.menus_changed)
    }

    /// The topic patterns it hears, as written: names, or prefixes ending
    /// in `*`.
    pub(crate) fn subscriptions(&self) -> &[String] {
        &self.definition.subscribe
    }

    /// Whether it hears the topic `name`: listed by name, or under a prefix
    /// ending in `*` (`tabs/*`).
    pub(crate) fn subscribes(&self, name: &str) -> bool {
        self.definition
            .subscribe
            .iter()
            .any(|pattern| match pattern.strip_suffix('*') {
                Some(prefix) => name.starts_with(prefix),
                None => pattern == name,
            })
    }

    /// What `init` sent and is not yet delivered.
    pub(crate) fn take_pending(&mut self) -> Vec<Send> {
        std::mem::take(&mut self.pending)
    }

    /// What the instance is drawn with now, for its next `update` and view.
    pub(crate) fn set_props(&mut self, props: &Data) -> Result<(), Error> {
        self.props = props.to_lua(&self.lua)?;
        Ok(())
    }

    pub(crate) fn meta(&self) -> &Meta {
        &self.definition.meta
    }

    /// The window the shell asks for, if it says.
    pub(crate) fn window(&self) -> Option<Chrome> {
        self.definition.window
    }

    /// The menus the shell asks for.
    pub(crate) fn menus(&self) -> &[AppMenu] {
        self.definition.menus.as_ref().map_or(&[], |menus| &menus.0)
    }

    /// The keys it takes anywhere in the window.
    pub(crate) fn keys(&self) -> &Keys {
        &self.definition.keys
    }

    /// What it hears a paste of files or a picture as.
    pub(crate) fn paste(&self) -> Option<&Data> {
        self.definition.paste.as_ref()
    }

    /// What the shell's About panel says.
    pub(crate) fn about(&self) -> Option<&About> {
        self.definition.about.as_ref()
    }

    /// Runs `update(state, msg)`. It returns the new state, or nothing to
    /// keep the state it changed in place, and optionally a list of sends.
    pub(crate) fn update(&mut self, msg: &Data) -> Result<Vec<Send>, Error> {
        let Some(update) = &self.definition.update else {
            return Ok(Vec::new());
        };
        self.meter.reset();
        let (state, sends) = update
            .call::<(Value, Value)>((
                self.state.clone(),
                msg.to_lua(&self.lua)?,
                self.props.clone(),
            ))
            .inspect(|_| self.read_peaks())
            .map_err(|error| Error::from(error).context("update"))?;
        if !state.is_nil() {
            self.state = state;
        }
        self.mark_menus();
        let sends = Option::<Vec<Send>>::read(&sends, &Cx::root(&NO_NAMES).key("sends"))
            .map_err(|error| error.context("update"))?;
        Ok(sends.unwrap_or_default())
    }

    /// Runs `view(state, app)`, retains each `ui.list`'s row closure for
    /// scoped scroll refreshes, and returns the checked tree, non-fatal
    /// problems, and the keys of `app` read.
    pub(crate) fn render_view(
        &mut self,
        app: &Rc<AppData>,
        sheet: &Stylesheet,
        windows: &BTreeMap<String, ListWindow>,
        strict: bool,
    ) -> Result<(Node, Vec<Error>, Reads), Error> {
        self.lists.clear();
        let tree = self.run_view(app)?;
        // A list's rows are built as it is read, and may read `app` too.
        let read = node::read_view(&tree, sheet, windows, strict, self.scratch)
            .map_err(|error| error.context("view"))?;
        self.read_peaks();
        let problems = self
            .lists
            .replace(read.base_problems, read.lists, read.total_nodes);
        Ok((read.node, problems, self.lens.reads()))
    }

    /// Evaluates only newly entering rows for `list` (`id`) in `window` and
    /// splices them into `list` in place, without re-running `view(state, app)`.
    /// Returns `None` when `id` is not retained so the caller can fall back to
    /// a full view render.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update_list_window(
        &mut self,
        id: &str,
        window: ListWindow,
        windows: &BTreeMap<String, ListWindow>,
        list: &mut List,
        app: &Rc<AppData>,
        sheet: &Stylesheet,
        strict: bool,
    ) -> Option<Result<(ListRefresh, Reads), Error>> {
        let lua = &self.lua;
        let meter = &self.meter;
        let peaks = &self.peaks;
        let lens = &self.lens;
        let result = self.lists.update(
            id,
            window,
            windows,
            list,
            sheet,
            strict,
            self.scratch,
            || {
                meter.reset();
                lens.set_app(app);
            },
            || peaks.read(lua.used_memory(), meter.used()),
        )?;
        Some(result.map(|refresh| (refresh, lens.reads())))
    }

    /// Combined non-fatal view problems across non-list nodes and active list
    /// windows, after a scoped list refresh changed diagnostics.
    pub(crate) fn list_problems(&self) -> Vec<Error> {
        self.lists.all_problems()
    }

    /// Runs `view(state, app)` and checks the tree it returns without altering
    /// retained list closures, for conformance tests.
    #[cfg(test)]
    pub(crate) fn view(
        &self,
        app: &Rc<AppData>,
        sheet: &Stylesheet,
        windows: &BTreeMap<String, ListWindow>,
        strict: bool,
    ) -> Result<(Node, Vec<Error>, Reads), Error> {
        let tree = self.run_view(app)?;
        // A list's rows are built as it is read, and may read `app` too.
        let (node, problems) = node::read(&tree, sheet, windows, strict, self.scratch)
            .map_err(|error| error.context("view"))?;
        self.read_peaks();
        Ok((
            node,
            problems
                .into_iter()
                .map(|problem| problem.context("view"))
                .collect(),
            self.lens.reads(),
        ))
    }

    /// Runs `view(state, app)`, or a component's `build`, and returns the
    /// table as it built it, unread.
    fn run_view(&self, app: &Rc<AppData>) -> Result<Value, Error> {
        self.meter.reset();
        let app = self.lens.open(&self.lua, app)?;
        let call = if self.definition.component {
            self.definition
                .view
                .call::<Value>((self.props.clone(), self.state.clone(), app))
        } else {
            self.definition
                .view
                .call::<Value>((self.state.clone(), app, self.props.clone()))
        };
        call.map_err(|error| Error::from(error).context("view"))
    }

    /// The view's table as it built it, for the conformance tests, which
    /// compare it with what another host's view builds.
    #[cfg(test)]
    pub(crate) fn raw_view(&self, app: &Rc<AppData>) -> Result<Value, Error> {
        self.run_view(app)
    }

    /// Notes how much of its limits the call that just ended came to use.
    fn read_peaks(&self) {
        self.peaks.read(self.lua.used_memory(), self.meter.used());
    }

    /// The mod's own `styles`, read against the stylesheet's names.
    pub(crate) fn rules(&self, sheet: &Stylesheet) -> Result<Rules, Error> {
        let cx = Cx::root(sheet.names()).key("styles");
        Ok(
            Option::<Rules>::read(self.definition.styles.as_ref().unwrap_or(&Value::Nil), &cx)?
                .unwrap_or_default(),
        )
    }

    /// The state as plain data, to carry over a reload; an error when it
    /// holds something that cannot cross, such as a function.
    pub(crate) fn state(&self) -> Result<Data, Error> {
        Data::read(&self.state)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "module/tests.rs"]
mod tests;
