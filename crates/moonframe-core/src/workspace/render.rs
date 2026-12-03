//! Drawing: what views get as `app`, running the views that need to run,
//! and keeping the instances they draw.

use super::{messages::topic_message, *};

/// The keys of `app` it sets itself, over any the host shares by that name.
pub(super) const BUILT: &[&str] = &[
    "appearance",
    "capabilities",
    "dark",
    "kinds",
    "looks",
    "mods",
    "regions",
    "window",
    "zoom",
];

impl Workspace {
    /// Draws everything, hands each module loaded since the last time the
    /// current value of the topics it hears (so one that joins late starts
    /// in step), draws again if that changed anything, and saves state.
    /// Draws the views again, as [`Workspace::settle`] does without running
    /// what modules sent: only telling an instance now drawn in another
    /// window (`app/window`), and settling after that.
    pub(super) fn redraw(&mut self) {
        self.render();
        let moved: VecDeque<_> = self.rehomed().into();
        if !moved.is_empty() {
            self.process(moved);
            self.settle();
        }
    }

    pub(super) fn settle(&mut self) {
        // Each round can mount instances, which then hear their topics.
        for _ in 0..4 {
            self.render();
            // What each module loaded since the last round hears now.
            let catch_up: VecDeque<(String, String, Data)> =
                self.listeners()
                    .filter(|(_, slot)| slot.fresh)
                    .filter_map(|(key, slot)| Some((key, slot.module.as_ref()?)))
                    .flat_map(|(key, module)| {
                        let topics = self
                            .topics
                            .iter()
                            .map(|(name, value)| (name.clone(), value));
                        let providers = self.host.iter().map(|(name, value)| {
                            (format!("{PROVIDER_TOPIC}{name}"), value.as_ref())
                        });
                        topics
                            .chain(providers)
                            .filter(|(name, _)| module.subscribes(name))
                            .map(|(name, value)| {
                                (
                                    format!("{TOPIC}{name}"),
                                    key.to_owned(),
                                    topic_message(&name, value),
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect();
            let fresh: Vec<String> = self
                .listeners()
                .filter(|(_, slot)| slot.fresh)
                .map(|(key, _)| key.to_owned())
                .collect();
            for key in fresh {
                if let Some(slot) = self.slot_mut(&key) {
                    slot.fresh = false;
                }
            }
            // What modules sent from `init`, after the catch-up.
            let mut catch_up = catch_up;
            catch_up.extend(self.rehomed());
            catch_up.extend(self.take_pending());
            if catch_up.is_empty() {
                break;
            }
            self.process(catch_up);
        }
        self.save();
    }

    /// What views get as `app`, for tests.
    #[cfg(test)]
    pub(crate) fn app_data(&self) -> AppData {
        self.app()
    }

    /// Runs the view of the module `name` again on what it last saw, and
    /// returns the table it built, unread: the conformance tests.
    #[cfg(test)]
    pub(crate) fn raw_view(&self, name: &str) -> Option<Result<mlua::Value, Error>> {
        let module = self.slot(name)?.module.as_ref()?;
        Some(module.raw_view(&self.app))
    }

    /// Draws the view of the module `name` again, as `render` would, and
    /// returns it without keeping it: the conformance tests compare it with
    /// the view kept, so a change that failed to draw it again shows.
    #[cfg(test)]
    pub(crate) fn fresh_view(&self, name: &str) -> Option<Result<Node, Error>> {
        let slot = self.slot(name)?;
        let module = slot.module.as_ref()?;
        let app = match self.mod_windows.get(name) {
            Some(window) => {
                let mut data = (*self.app).clone();
                data.insert("window".to_owned(), SharedData::new(window.data()));
                Rc::new(data)
            },
            None => self.app.clone(),
        };
        Some(
            module
                .view(&app, &self.stylesheet, &slot.lists, slot.strict)
                .map(|(node, ..)| node),
        )
    }

    /// What every `view` gets as `app`: what the host shares, the mods,
    /// which regions they asked for, and the theme.
    pub(super) fn app(&self) -> AppData {
        let mut regions: BTreeMap<String, Vec<Data>> = BTreeMap::new();
        let names: BTreeSet<&str> = self
            .mods
            .iter()
            .filter(|(name, _)| !scratch(name))
            .filter_map(|(_, slot)| slot.meta()?.region.as_deref())
            .collect();
        for region in names {
            regions.insert(
                region.to_owned(),
                self.region(region).into_iter().map(Data::from).collect(),
            );
        }
        let mut app = self.host.clone();
        app.insert("kinds".to_owned(), SharedData::new(self.kinds()));
        app.insert(
            "looks".to_owned(),
            SharedData::new(Data::Map(
                self.stylesheet
                    .looks
                    .iter()
                    .map(|(kind, look)| (kind.clone(), Data::from(look.as_str())))
                    .collect(),
            )),
        );
        app.extend([
            ("dark".to_owned(), SharedData::new(Data::Bool(self.dark))),
            ("appearance".to_owned(), {
                let (mode, fields) = &self.appearance;
                // Until the app says (and in checks), the stock look in both.
                let mut appearance = BTreeMap::from([
                    ("theme".to_owned(), Data::from("Default")),
                    ("light_theme".to_owned(), Data::from("Default")),
                    ("dark_theme".to_owned(), Data::from("Default")),
                    ("themes".to_owned(), Data::List(Vec::new())),
                ]);
                appearance.extend(fields.clone());
                appearance.insert("mode".to_owned(), Data::from(mode.name()));
                appearance.insert("dark".to_owned(), Data::Bool(self.dark));
                if let Some(system) = self.system_dark {
                    appearance.insert("system_dark".to_owned(), Data::Bool(system));
                }
                SharedData::new(Data::Map(appearance))
            }),
            ("window".to_owned(), SharedData::new(self.window.data())),
            (
                "zoom".to_owned(),
                // In hundredths, as a percent reads, not as an f32 holds it.
                SharedData::new(Data::Number((f64::from(self.zoom) * 100.).round() / 100.)),
            ),
            (
                "capabilities".to_owned(),
                SharedData::new(Data::Map(
                    self.capabilities
                        .iter()
                        .map(|(name, enabled)| (name.clone(), Data::Bool(*enabled)))
                        .collect(),
                )),
            ),
            (
                "mods".to_owned(),
                SharedData::new(Data::List(self.mod_names().map(Data::from).collect())),
            ),
            (
                "regions".to_owned(),
                SharedData::new(Data::Map(
                    regions
                        .into_iter()
                        .map(|(name, members)| (name, Data::List(members)))
                        .collect(),
                )),
            ),
        ]);
        app
    }

    /// What a tab bar's `+` menu offers, `app.kinds`: each component and mod
    /// with a `tab` entry, as `{ kind = "component:terminal" | "mod:explorer",
    /// title, icon, props, report }`, by title.
    fn kinds(&self) -> Data {
        let components = self.components.iter().filter_map(|component| {
            Some((
                format!("component:{}", component.name),
                &component.title,
                component.tab.as_ref()?,
            ))
        });
        let mods = self
            .mods
            .iter()
            .filter(|(name, _)| !scratch(name))
            .filter_map(|(name, slot)| {
                let meta = slot.meta()?;
                Some((
                    format!("mod:{name}"),
                    meta.title.as_ref().unwrap_or(name),
                    meta.tab.as_ref()?,
                ))
            });
        let mut kinds: Vec<(String, Data)> = components
            .chain(mods)
            .map(|(kind, title, tab)| {
                let title = tab.title.clone().unwrap_or_else(|| title.clone());
                let mut fields = BTreeMap::from([
                    ("kind".to_owned(), Data::from(kind.as_str())),
                    ("title".to_owned(), Data::from(title.as_str())),
                    ("props".to_owned(), tab.props.clone()),
                ]);
                if let Some(icon) = &tab.icon {
                    fields.insert("icon".to_owned(), Data::from(icon.name()));
                }
                if let Some(report) = &tab.report {
                    fields.insert("report".to_owned(), Data::from(report.as_str()));
                }
                (title, Data::Map(fields))
            })
            .collect();
        kinds.sort_by(|a, b| a.0.cmp(&b.0));
        Data::List(kinds.into_iter().map(|(_, kind)| kind).collect())
    }

    /// Runs every view whose state, props, lists or `app` keys it read
    /// changed since it was last drawn; the others keep their view.
    pub(super) fn render(&mut self) {
        let app = self.app();
        self.versions.compare(&self.app, &app);
        self.app = Rc::new(app);
        let app = self.app.clone();
        let style = self.style_generation;
        self.shell.strict = self.strict;
        let mut ran =
            usize::from(
                self.shell
                    .render(&app, &self.versions, &self.stylesheet, style, None),
            );
        let demos = self.demos.iter_mut().filter(|_| self.demos_shown);
        for (name, slot) in self.mods.iter_mut().chain(demos) {
            slot.strict = self.strict;
            ran += usize::from(slot.render(
                &app,
                &self.versions,
                &self.stylesheet,
                style,
                self.mod_windows.get(name).copied(),
            ));
        }
        self.views_run += ran;
        self.render_instances(&app);
        self.report_views();
        self.publish_views();
    }

    /// Has the list `id` drawn by `owner` build the rows in `window`, as the
    /// window scrolls it. When `owner` is current and retains the list's `row`
    /// closure, only newly entering rows are evaluated and spliced into the
    /// cached tree without re-running `owner`'s `view(state, app)`; otherwise
    /// falls back to a full view render. Returns whether anything changed.
    pub fn set_list_window(&mut self, owner: &str, id: &str, window: ListWindow) -> bool {
        let mod_window = self.slot_window(owner);
        let app = self.app.clone();
        let style = self.style_generation;
        let strict = self.strict;
        let slot = if owner == SHELL {
            Some(&mut self.shell)
        } else if let Some(mounted) = self.instances.get_mut(owner) {
            Some(&mut mounted.slot)
        } else if owner.starts_with(DEMO) {
            self.demos.get_mut(owner)
        } else {
            self.mods.get_mut(owner)
        };
        let Some(slot) = slot else {
            return false;
        };
        if slot.lists.get(id) == Some(&window) {
            return false;
        }
        slot.lists.insert(id.to_owned(), window);
        match slot.update_list_window(
            id,
            window,
            &app,
            &self.versions,
            &self.stylesheet,
            style,
            mod_window,
            strict,
        ) {
            Some(Ok(crate::module::ListRefresh::Unchanged)) => false,
            Some(Ok(crate::module::ListRefresh::Updated {
                instances_changed,
                problems_changed,
                ..
            })) => {
                self.invalidate_entry_snapshot(owner);
                if instances_changed {
                    self.settle();
                } else {
                    if problems_changed {
                        self.report_views();
                    }
                    self.publish_views();
                }
                true
            },
            Some(Err(_)) => {
                self.report_views();
                self.invalidate_entry_snapshot(owner);
                self.publish_views();
                true
            },
            None => {
                slot.dirty = true;
                self.settle();
                true
            },
        }
    }

    /// The mod-window state visible to `name`, if it draws in a mod window.
    fn slot_window(&self, name: &str) -> Option<WindowState> {
        if name == SHELL {
            None
        } else if let Some(mounted) = self.instances.get(name) {
            mounted
                .home
                .as_deref()
                .and_then(|home| self.mod_windows.get(home).copied())
        } else {
            self.mod_windows.get(name).copied()
        }
    }

    /// What every module sent from `init` and is not yet delivered.
    fn take_pending(&mut self) -> Vec<(String, String, Data)> {
        let slots = std::iter::once((SHELL, &mut self.shell))
            .chain(
                self.mods
                    .iter_mut()
                    .map(|(name, slot)| (name.as_str(), slot)),
            )
            .chain(
                self.demos
                    .iter_mut()
                    .map(|(name, slot)| (name.as_str(), slot)),
            )
            .chain(
                self.instances
                    .iter_mut()
                    .map(|(key, mounted)| (key.as_str(), &mut mounted.slot)),
            );
        let mut sends = Vec::new();
        for (key, slot) in slots {
            if let Some(module) = &mut slot.module {
                let mut relaunching = false;
                sends.extend(
                    module
                        .take_pending()
                        .into_iter()
                        .filter(|send| {
                            // Every start runs `init` again: one that relaunches
                            // would never stop.
                            let relaunch = send.to == format!("{}command", crate::APP)
                                && matches!(&send.msg, Data::String(name) if name == crate::Command::Relaunch.name());
                            relaunching |= relaunch;
                            !relaunch
                        })
                        .map(|send| (key.to_owned(), send.to, send.msg)),
                );
                if relaunching {
                    slot.update_error = Some(Error::new(
                        "`app:command` relaunch from `init` is ignored: every start runs it again",
                    ));
                }
            }
        }
        sends
    }

    /// Draws every instance the views hold: creating the new ones (with the
    /// state they saved), handing each its props, and following instances
    /// drawn inside instances. Those no longer drawn are dropped; their
    /// state stays saved, so they resume where they were if drawn again.
    fn render_instances(&mut self, app: &Rc<AppData>) {
        let mut windows = self.mod_windows.clone();
        // Which mod's own window each draws in, as `windows` holds its state.
        let mut homes: BTreeMap<String, String> = self
            .mod_windows
            .keys()
            .map(|name| (name.clone(), name.clone()))
            .collect();
        let mut queue: Vec<(String, Instance)> = Vec::new();
        let collect = |owner: &str, view: Option<&Node>, queue: &mut Vec<(String, Instance)>| {
            if let Some(view) = view {
                view.instances(&mut |instance| queue.push((owner.to_owned(), instance.clone())));
            }
        };
        collect(SHELL, self.shell.view(), &mut queue);
        for (name, slot) in &self.mods {
            collect(name, slot.view(), &mut queue);
        }
        if self.demos_shown {
            for (name, slot) in &self.demos {
                collect(name, slot.view(), &mut queue);
            }
        }
        let mut drawn = BTreeSet::new();
        while let Some((owner, instance)) = queue.pop() {
            let key = instance.key(&owner);
            if drawn.contains(&key) {
                continue;
            }
            if drawn.len() == MAX_INSTANCES {
                if let Some(slot) = self.slot_mut(&owner) {
                    slot.view_error = Some(Error::new(format!(
                        "more than {MAX_INSTANCES} instances; is an id made from data?"
                    )));
                }
                break;
            }
            drawn.insert(key.clone());
            let window = windows.get(&key).or_else(|| windows.get(&owner)).copied();
            if let Some(window) = window {
                windows.insert(key.clone(), window);
            }
            let home = homes.get(&key).or_else(|| homes.get(&owner)).cloned();
            if let Some(home) = &home {
                homes.insert(key.clone(), home.clone());
            }
            if !self.instances.contains_key(&key) {
                let restored = if owner.starts_with(DEMO) || scratch(&owner) || scratch(&key) {
                    None
                } else {
                    self.restore(&key)
                };
                let slot = Slot {
                    restored,
                    props: instance.props.clone(),
                    ..Slot::default()
                };
                self.instances.insert(key.clone(), Mounted {
                    slot,
                    of: instance.of.clone(),
                    owner: owner.clone(),
                    home: home.clone(),
                    rehomed: false,
                });
                self.load_instance(&key);
            }
            let Some(mounted) = self.instances.get_mut(&key) else {
                continue;
            };
            if mounted.home != home {
                mounted.home = home;
                mounted.rehomed = true;
            }
            mounted.slot.set_props(&instance.props);
            mounted.slot.strict = self.strict;
            if mounted.slot.render(
                app,
                &self.versions,
                &self.stylesheet,
                self.style_generation,
                window,
            ) {
                self.views_run += 1;
            }
            collect(&key, mounted.slot.view(), &mut queue);
        }
        // Instances in hidden `lazy` panes sleep: kept as they are if they
        // were started, with what they mount, but neither drawn nor started.
        let mut asleep: Vec<(String, Instance)> = Vec::new();
        let doze = |owner: &str, view: Option<&Node>, queue: &mut Vec<(String, Instance)>| {
            if let Some(view) = view {
                view.asleep(&mut |instance| queue.push((owner.to_owned(), instance.clone())));
            }
        };
        doze(SHELL, self.shell.view(), &mut asleep);
        for (name, slot) in &self.mods {
            doze(name, slot.view(), &mut asleep);
        }
        if self.demos_shown {
            for (name, slot) in &self.demos {
                doze(name, slot.view(), &mut asleep);
            }
        }
        for (key, mounted) in &self.instances {
            if drawn.contains(key) {
                doze(key, mounted.slot.view(), &mut asleep);
            }
        }
        let mut kept = BTreeSet::new();
        while let Some((owner, instance)) = asleep.pop() {
            let key = instance.key(&owner);
            if drawn.contains(&key) || !kept.insert(key.clone()) {
                continue;
            }
            if let Some(mounted) = self.instances.get(&key) {
                // What it mounts, awake or asleep in its own view, sleeps too.
                collect(&key, mounted.slot.view(), &mut asleep);
                doze(&key, mounted.slot.view(), &mut asleep);
            }
        }
        self.instances
            .retain(|key, _| drawn.contains(key) || kept.contains(key));
    }
}
