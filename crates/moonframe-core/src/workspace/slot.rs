//! Loading a module into its [`Slot`] and drawing its view.

use {super::*, std::fs};

impl Slot {
    pub fn view(&self) -> Option<&Node> {
        self.view.as_ref()
    }

    pub fn error(&self) -> Option<&Error> {
        self.load_error
            .as_ref()
            .or(self.update_error.as_ref())
            .or(self.view_error.as_ref())
    }

    /// What is wrong with the children marked broken in the view.
    pub fn broken(&self) -> &[Error] {
        &self.broken
    }

    /// What its last view drew that still works but is noted: deprecated
    /// keys, and in a strict check, unstyled classes and states.
    pub fn notes(&self) -> &[Error] {
        &self.notes
    }

    /// Each problem of its last view as a diagnostic, broken first.
    pub fn view_diagnostics(&self, module: &str) -> Vec<crate::ViewDiagnostic> {
        self.broken
            .iter()
            .chain(&self.notes)
            .map(|error| crate::ViewDiagnostic::new(module, error))
            .collect()
    }

    pub fn rules(&self) -> &Rules {
        &self.rules
    }

    pub fn meta(&self) -> Option<&Meta> {
        self.module.as_ref().map(Module::meta)
    }

    /// The keys its mod takes anywhere in the window (`keys` in `mod {}`).
    pub fn keys(&self) -> Option<&crate::Keys> {
        self.module.as_ref().map(Module::keys)
    }

    /// What its mod hears a paste of files or a picture as (`paste` in
    /// `mod {}`).
    pub fn paste(&self) -> Option<&Data> {
        self.module.as_ref().and_then(Module::paste)
    }

    /// The file the module comes from.
    pub fn source(&self) -> Option<&Path> {
        self.source.as_deref()
    }

    /// Its state as data, for the Developer tools; none before it loads,
    /// and an error when the state holds what data cannot (a function).
    pub fn state(&self) -> Option<Result<Data, Error>> {
        self.module.as_ref().map(Module::state)
    }

    /// Loads the first of `paths` (highest layer first) that works. A module
    /// that never loaded falls back to the same file in a lower layer, the
    /// app's own, so a broken copy in the user's folder shows the built-in
    /// version under its error rather than nothing. One that loaded before
    /// keeps its last good version, as always.
    pub(super) fn load_layered(&mut self, name: &str, paths: &[PathBuf], library: &Library) {
        let Some((top, lower)) = paths.split_first() else {
            return;
        };
        self.load(name, top, library);
        if self.module.is_some() || self.load_error.is_none() {
            return;
        }
        let Some(error) = self.load_error.take() else {
            return;
        };
        for path in lower {
            self.load(name, path, library);
            if self.module.is_some() {
                self.load_error = Some(Error::new(format!(
                    "{}: {error} (showing {} until it loads)",
                    top.display(),
                    path.display()
                )));
                return;
            }
        }
        self.load_error = Some(error);
    }

    fn load(&mut self, name: &str, path: &Path, library: &Library) {
        match fs::read_to_string(path) {
            Ok(source) => self.load_source(name, &source, Some(path), library),
            Err(error) => {
                if self.module.is_none() {
                    self.source = Some(path.to_owned());
                }
                self.load_error = Some(Error::new(format!(
                    "cannot read {}: {error}",
                    path.display()
                )));
            },
        }
    }

    /// Loads `source`, which came from `path` if it is a file's.
    pub(super) fn load_source(
        &mut self,
        name: &str,
        source: &str,
        path: Option<&Path>,
        library: &Library,
    ) {
        let (previous, restored, lost) = self.previous();
        let props = (self.props != Data::Nil).then_some(&self.props);
        let loaded = Module::load(name, source, previous.as_ref(), restored, props, library);
        self.loaded(loaded, path.map(Path::to_owned), lost);
    }

    /// Loads an instance of the component `component`, keeping its state
    /// across reloads like a mod's.
    pub(super) fn load_component(&mut self, key: &str, component: &str, library: &Library) {
        let (previous, restored, lost) = self.previous();
        let props = (self.props != Data::Nil).then_some(&self.props);
        let loaded =
            Module::load_component(key, component, previous.as_ref(), restored, props, library);
        self.loaded(loaded, library.path(component), lost);
    }

    /// The state a load starts from: a reload keeps the running state, a
    /// first load borrows the saved one (kept until a load succeeds so a
    /// broken top layer or first edit does not drop persisted state).
    fn previous(&self) -> (Option<Data>, bool, Option<Error>) {
        match self.module.as_ref().map(Module::state) {
            Some(Ok(state)) => (Some(state), false, None),
            Some(Err(error)) => (None, false, Some(lost_state(error))),
            None => {
                let saved = self.restored.clone();
                let restored = saved.is_some();
                (saved, restored, None)
            },
        }
    }

    fn loaded(
        &mut self,
        loaded: Result<Module, Error>,
        source: Option<PathBuf>,
        lost: Option<Error>,
    ) {
        match loaded {
            Ok(module) => {
                let previous_source = self.source.take();
                self.source = source;
                self.rollback = self
                    .module
                    .replace(module)
                    .map(|previous| (previous, previous_source));
                self.restored = None;
                self.loads += 1;
                self.fresh = true;
                self.dirty = true;
                self.load_error = None;
                self.update_error = lost;
            },
            Err(error) => {
                if self.module.is_none() {
                    self.source = source;
                }
                self.load_error = Some(error);
            },
        }
    }

    /// Draws it with `props` from now on.
    pub(super) fn set_props(&mut self, props: &Data) {
        if self.props == *props {
            return;
        }
        self.props = props.clone();
        self.dirty = true;
        if let Some(module) = &mut self.module
            && let Err(error) = module.set_props(props)
        {
            self.view_error = Some(error);
        }
    }

    /// Whether this slot's cached view is still current with `style`,
    /// `versions` and `window`.
    pub(super) fn is_current(
        &self,
        style: u64,
        versions: &Versions,
        window: Option<WindowState>,
    ) -> bool {
        !self.dirty
            && self.drawn.as_ref().is_some_and(|drawn| {
                drawn.style_generation == style
                    && versions.current(&drawn.stamp)
                    && (drawn.window == window || !drawn.stamp.reads("window"))
            })
    }

    /// Splits non-fatal view problems into `broken` and filtered `notes`.
    pub(super) fn apply_problems(&mut self, problems: Vec<Error>) {
        let (broken, notes): (Vec<Error>, Vec<Error>) =
            problems.into_iter().partition(Error::is_broken);
        self.broken = broken;
        // A class or state the mod's own rules style is styled.
        let own = &self.rules;
        self.notes = notes
            .into_iter()
            .filter(|note| {
                let Some(detail) = note.detail() else {
                    return true;
                };
                let value = detail.value.as_deref().unwrap_or_default();
                match detail.key.as_deref() {
                    Some("class") if detail.level == crate::ViewLevel::Strict => {
                        !own.styles_class(value)
                    },
                    Some("state") if detail.level == crate::ViewLevel::Strict => {
                        !own.styles_state(value)
                    },
                    _ => true,
                }
            })
            .collect();
    }

    /// Attempts a scoped in-place refresh of list `id` for `window` without
    /// re-running `view(state, app)`. Returns `None` when a full view render
    /// is needed instead.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn update_list_window(
        &mut self,
        id: &str,
        window: ListWindow,
        app: &Rc<AppData>,
        versions: &Versions,
        sheet: &Stylesheet,
        style: u64,
        mod_window: Option<WindowState>,
        strict: bool,
    ) -> Option<Result<crate::module::ListRefresh, Error>> {
        if self.view_error.is_some()
            || self.strict != strict
            || !self.is_current(style, versions, mod_window)
        {
            return None;
        }
        let module = self.module.as_mut()?;
        let view = self.view.as_mut()?;
        let list = crate::module::find_list_mut(view, id)?;
        let scoped;
        let app = if let Some(mod_window) = mod_window {
            let mut data = (**app).clone();
            data.insert("window".to_owned(), SharedData::new(mod_window.data()));
            scoped = Rc::new(data);
            &scoped
        } else {
            app
        };
        let result =
            module.update_list_window(id, window, &self.lists, list, app, sheet, strict)?;
        match result {
            Ok((refresh, reads)) => {
                if let crate::module::ListRefresh::Updated {
                    problems_changed,
                    evaluated_lua,
                    ..
                } = &refresh
                {
                    self.draws += 1;
                    if *evaluated_lua && reads != self.reads {
                        self.reads = reads.clone();
                        if let Some(drawn) = &mut self.drawn {
                            drawn.stamp = versions.stamp(&reads);
                        }
                    }
                    if *problems_changed {
                        let problems = module.list_problems();
                        self.apply_problems(problems);
                    }
                }
                Some(Ok(refresh))
            },
            Err(error) => {
                self.draws += 1;
                self.view_error = Some(error.clone());
                self.drawn = None;
                Some(Err(error))
            },
        }
    }

    /// Runs its view, unless nothing it was drawn from has changed;
    /// whether it ran.
    pub(super) fn render(
        &mut self,
        app: &Rc<AppData>,
        versions: &Versions,
        sheet: &Stylesheet,
        style: u64,
        window: Option<WindowState>,
    ) -> bool {
        if self.module.is_none() || self.is_current(style, versions, window) {
            return false;
        }
        self.dirty = false;
        let scoped;
        let app = if let Some(window) = window {
            let mut data = (**app).clone();
            data.insert("window".to_owned(), SharedData::new(window.data()));
            scoped = Rc::new(data);
            &scoped
        } else {
            app
        };
        let Some(module) = &mut self.module else {
            return false;
        };
        match module.rules(sheet).and_then(|rules| {
            Ok((
                rules,
                module.render_view(app, sheet, &self.lists, self.strict)?,
            ))
        }) {
            Ok((rules, (view, problems, reads))) => {
                self.rollback = None;
                self.draws += 1;
                self.reads = reads.clone();
                self.rules = self.scoped.clone();
                self.rules.layer(&rules);
                self.view = Some(view);
                self.apply_problems(problems);
                self.view_error = None;
                self.drawn = Some(Drawn {
                    style_generation: style,
                    stamp: versions.stamp(&reads),
                    window,
                });
            },
            Err(error) => {
                if let Some((mut previous, previous_source)) = self.rollback.take() {
                    if self.props != Data::Nil {
                        let _ = previous.set_props(&self.props);
                    }
                    self.module = Some(previous);
                    self.source = previous_source;
                    self.load_error = Some(error.clone());
                    self.fresh = false;
                }
                self.view_error = Some(error);
                // Tried again on the next render, whatever changes.
                self.drawn = None;
            },
        }
        true
    }
}
