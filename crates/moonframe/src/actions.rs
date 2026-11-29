use {
    gpui_kit::{App, KeyBinding, Menu, MenuItem},
    moonframe_core::{AppMenu, Appearance, Chord, MenuEntry},
};

gpui_kit::actions!(moonframe, [
    Quit,
    Reload,
    ToggleTheme,
    Inspect,
    Dismiss,
    BrowseComponents,
    ShowThemes,
    AboutApp,
    BuildApp,
    CheckForUpdates,
    ToggleBetaReleases,
    ToggleSlowAnimations,
    ToggleDeveloperMode,
    ToggleDevtools,
    UndoChange,
    RedoChange,
    NewWindow
]);

/// Runs a shell menu item, found by its id (menu title and label).
#[derive(Clone, Debug, PartialEq, gpui_kit::Action)]
#[action(namespace = moonframe, no_json)]
pub(crate) struct MenuSend {
    pub(crate) id: String,
}

/// A shell menu shortcut was pressed: the item it runs is looked up when
/// it is pressed, so a shortcut a reload took away or moved runs nothing.
#[derive(Clone, Debug, PartialEq, gpui_kit::Action)]
#[action(namespace = moonframe, no_json)]
pub(crate) struct MenuKey {
    pub(crate) keystroke: String,
}

/// Makes the window light, dark, or follow the system (View > Appearance).
#[derive(Clone, Debug, PartialEq, gpui_kit::Action)]
#[action(namespace = moonframe, no_json)]
pub(crate) struct SetAppearance {
    pub(crate) appearance: Appearance,
}

thread_local! {
    /// The appearance View > Appearance shows checked.
    static APPEARANCE: std::cell::Cell<Appearance> = const { std::cell::Cell::new(Appearance::System) };
}

/// Shows `appearance` checked in View > Appearance, from the next time the
/// menus are set.
pub(crate) fn show_appearance(appearance: Appearance) {
    APPEARANCE.set(appearance);
}

/// Opens the component browser on one component.
#[derive(Clone, Debug, PartialEq, gpui_kit::Action)]
#[action(namespace = moonframe, no_json)]
pub(crate) struct ShowComponent {
    pub(crate) name: String,
}

/// A key bound to the quick inspect shortcut: it picks only while it is
/// still the key `settings.toml` names.
#[derive(Clone, Debug, PartialEq, gpui_kit::Action)]
#[action(namespace = moonframe, no_json)]
pub(crate) struct QuickInspect {
    pub(crate) keystroke: String,
}

pub(crate) fn bind_keys(cx: &mut App) {
    // Tools for changing the app, only in Developer Mode: the window's key
    // context says `developer` then, so turning it off frees these keys
    // for the app's own menus.
    cx.bind_keys([
        KeyBinding::new("cmd-r", Reload, Some("MoonframeApp && developer")),
        KeyBinding::new("cmd-alt-i", Inspect, Some("MoonframeApp && developer")),
        KeyBinding::new(
            "cmd-alt-j",
            ToggleDevtools,
            Some("MoonframeApp && developer"),
        ),
        KeyBinding::new("cmd-alt-z", UndoChange, Some("MoonframeApp && developer")),
        KeyBinding::new(
            "cmd-alt-shift-z",
            RedoChange,
            Some("MoonframeApp && developer"),
        ),
        KeyBinding::new(
            "cmd-shift-k",
            BrowseComponents,
            Some("MoonframeApp && developer"),
        ),
    ]);
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        // ⌘N, Ctrl-N elsewhere; a shell menu item with the same
        // shortcut, bound later, wins.
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-n"
            } else {
                "ctrl-n"
            },
            NewWindow,
            Some("MoonframeApp"),
        ),
        KeyBinding::new("cmd-shift-l", ToggleTheme, Some("MoonframeApp")),
        KeyBinding::new("cmd-k cmd-t", ShowThemes, Some("MoonframeApp")),
        // Escape in a terminal is the shell's (vim needs it).
        KeyBinding::new("escape", Dismiss, Some("MoonframeApp && !Terminal")),
        KeyBinding::new("escape", Dismiss, Some("Gallery")),
        KeyBinding::new("cmd-w", Dismiss, Some("Gallery")),
        KeyBinding::new("cmd-w", Dismiss, Some("ThemePicker")),
        KeyBinding::new("escape", Dismiss, Some("ModWindow")),
        KeyBinding::new("cmd-w", Dismiss, Some("ModWindow")),
    ]);
}

/// The menu bar: the app menu (About, Check for Updates and Beta Releases
/// when the app names its repository, Quit), Edit, the shell's `menus`,
/// then View, and the shell's Window and Help. A shell menu called Edit or
/// View merges into Moonframe's and puts it where the shell lists it; Edit
/// otherwise follows a shell File menu or the app menu, and View follows
/// the shell's other menus. View's Components… opens the gallery, which
/// lists every component itself.
/// Outside Developer Mode only what the app's users need shows: no
/// Components…, Inspect Element, Reload Modules, Undo and Redo of
/// changes to the app's files, or Slow Animations.
pub(crate) fn menus(shell: &[AppMenu]) -> Vec<Menu> {
    let title = crate::title();
    let mut app_items = vec![
        MenuItem::action(format!("About {title}"), AboutApp),
        MenuItem::separator(),
        MenuItem::action("New Window", NewWindow),
    ];
    // An app that names the GitHub repository it is released from.
    #[cfg(feature = "updates")]
    if crate::update::source().is_some() {
        app_items.push(MenuItem::action("Check for Updates…", CheckForUpdates));
        app_items.push(
            MenuItem::action("Beta Releases", ToggleBetaReleases).checked(crate::update::beta()),
        );
    }
    // Developer Mode: the tools for changing the app as it runs, which
    // its users can turn on too; the choice is kept.
    if cfg!(feature = "studio") {
        app_items.extend([
            MenuItem::separator(),
            MenuItem::action("Developer Mode", ToggleDeveloperMode).checked(!crate::release()),
            MenuItem::separator(),
        ]);
    } else {
        app_items.push(MenuItem::separator());
    }
    // Outside a release, the starter builds itself as one; an app on the
    // library bundles with its own `bundle` command.
    if !crate::release() && !crate::identity().hosted {
        app_items.extend([
            MenuItem::action("Build App Bundle", BuildApp),
            MenuItem::separator(),
        ]);
    }
    app_items.push(MenuItem::action(format!("Quit {title}"), Quit));
    let mut bar = vec![Menu::new(title.clone()).items(app_items)];
    // The shell's menus in its order, with Edit and View held as places
    // filled in below.
    let mut middle = Vec::new();
    let mut edit = (None, edit_items());
    let mut view = (None, Vec::new());
    // Window and Help go last, after View, as macOS orders them.
    let mut last = Vec::new();
    for menu in shell {
        let items = shell_items(menu);
        match menu.title.as_str() {
            "Edit" => {
                if edit.0.is_none() {
                    edit.0 = Some(middle.len());
                    middle.push(None);
                }
                edit.1.push(MenuItem::separator());
                edit.1.extend(items);
            },
            "View" => {
                if view.0.is_none() {
                    view.0 = Some(middle.len());
                    middle.push(None);
                }
                view.1.extend(items);
                view.1.push(MenuItem::separator());
            },
            "Window" | "Help" => last.push(Menu::new(menu.title.clone()).items(items)),
            _ => middle.push(Some(Menu::new(menu.title.clone()).items(items))),
        }
    }
    let shown = APPEARANCE.get();
    let appearances = [
        ("System", Appearance::System),
        ("Light", Appearance::Light),
        ("Dark", Appearance::Dark),
    ]
    .map(|(label, appearance)| {
        MenuItem::action(label, SetAppearance { appearance }).checked(appearance == shown)
    });
    let mut view_items = view.1;
    view_items.extend([
        MenuItem::submenu(Menu::new("Appearance").items(appearances)),
        MenuItem::action("Themes…", ShowThemes),
        MenuItem::action("Toggle Dark Mode", ToggleTheme),
    ]);
    if !crate::release() {
        view_items.extend([
            MenuItem::separator(),
            MenuItem::action("Components…", BrowseComponents),
            MenuItem::action("Reload Modules", Reload),
            MenuItem::action("Undo Last Change", UndoChange),
            MenuItem::action("Redo Change", RedoChange),
            MenuItem::action("Inspect Element", Inspect),
            MenuItem::action("Developer Tools", ToggleDevtools),
            MenuItem::action("Slow Animations", ToggleSlowAnimations)
                .checked(crate::motion::is_slow()),
        ]);
    }
    // Edit follows a shell File menu, as macOS orders them, or the app menu.
    let edit_at = edit.0.unwrap_or_else(|| {
        let file = middle
            .iter()
            .position(|menu| menu.as_ref().is_some_and(|menu| menu.name == "File"));
        let at = file.map_or(0, |at| at + 1);
        middle.insert(at, None);
        // A place it went before moved along.
        if let Some(view) = view.0.as_mut()
            && *view >= at
        {
            *view += 1;
        }
        at
    });
    let view_at = view.0.unwrap_or_else(|| {
        middle.push(None);
        middle.len() - 1
    });
    if let Some(place) = middle.get_mut(edit_at) {
        *place = Some(Menu::new("Edit").items(edit.1));
    }
    if let Some(place) = middle.get_mut(view_at) {
        *place = Some(Menu::new("View").items(view_items));
    }
    bar.extend(middle.into_iter().flatten());
    bar.extend(last);
    bar
}

/// The standard Edit menu: text fields take these as they take their
/// keys, and on macOS a native view with focus (a web page) takes them
/// through the responder chain.
fn edit_items() -> Vec<MenuItem> {
    use gpui_kit::{OsAction, component::input};
    vec![
        MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
        MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
        MenuItem::separator(),
        MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
        MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
        MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
        MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
    ]
}

/// A shell menu's items, each sending its id when chosen.
fn shell_items(menu: &AppMenu) -> Vec<MenuItem> {
    menu.items
        .iter()
        .map(|entry| match entry {
            MenuEntry::Separator => MenuItem::separator(),
            MenuEntry::Item(item) => MenuItem::action(item.label.clone(), MenuSend {
                id: item.id(&menu.title),
            }),
        })
        .collect()
}

/// A shell menu as a menu of its own in a host's bar.
pub(crate) fn shell_menu(menu: &AppMenu) -> Menu {
    Menu::new(menu.title.clone()).items(shell_items(menu))
}

/// Developer Mode and, while it is on, the tools for changing the app as it
/// runs: for a host's bar, which has no View menu of Moonframe's to hold
/// them. None in a build without them.
pub(crate) fn developer_menu() -> Option<Menu> {
    let mut items = Vec::new();
    if cfg!(feature = "studio") {
        items.push(
            MenuItem::action("Developer Mode", ToggleDeveloperMode).checked(!crate::release()),
        );
    }
    if !crate::release() {
        items.extend([
            MenuItem::separator(),
            MenuItem::action("Components…", BrowseComponents),
            MenuItem::action("Reload Modules", Reload),
            MenuItem::action("Undo Last Change", UndoChange),
            MenuItem::action("Redo Change", RedoChange),
            MenuItem::action("Inspect Element", Inspect),
            MenuItem::action("Developer Tools", ToggleDevtools),
            MenuItem::action("Slow Animations", ToggleSlowAnimations)
                .checked(crate::motion::is_slow()),
        ]);
    }
    (!items.is_empty()).then(|| Menu::new("Developer").items(items))
}

/// Binds each shell menu item's `shortcut`, once per key: GPUI keeps
/// bindings for the app's life, so each key sends [`MenuKey`] and the item
/// it runs is found when it is pressed. A key no item has any more after a
/// reload then runs nothing and goes on to whatever else takes it.
pub(crate) fn bind_menu_keys(shell: &[AppMenu], cx: &mut App) {
    thread_local! {
        static BOUND: std::cell::RefCell<std::collections::BTreeSet<String>> =
            const { std::cell::RefCell::new(std::collections::BTreeSet::new()) };
    }
    let mut bindings = Vec::new();
    for menu in shell {
        for entry in &menu.items {
            let MenuEntry::Item(item) = entry else {
                continue;
            };
            let Some(chord) = &item.shortcut else {
                continue;
            };
            // A key that types text is no binding (it would take the key
            // from text fields): `menu_keystroke` offers it instead.
            if chord.types_text() {
                continue;
            }
            let keystroke = keystroke(chord);
            if BOUND.with_borrow_mut(|bound| bound.insert(keystroke.clone())) {
                // GPUI takes a key's name for the app's life; each is bound
                // once, so these few strings are all that is kept.
                let name: &'static str = Box::leak(keystroke.clone().into_boxed_str());
                bindings.push(KeyBinding::new(
                    name,
                    MenuKey { keystroke },
                    Some("MoonframeApp"),
                ));
            }
        }
    }
    // Each item's key, bound to the item itself in a context no element
    // has, so the menu bar shows the key beside it; the key itself still
    // runs [`MenuKey`]. Kept for the app's life too: an item a reload took
    // away runs nothing, and one whose key a reload changed shows the
    // new key from the next launch.
    thread_local! {
        static LABELLED: std::cell::RefCell<std::collections::BTreeSet<(String, String)>> =
            const { std::cell::RefCell::new(std::collections::BTreeSet::new()) };
    }
    for menu in shell {
        for entry in &menu.items {
            let MenuEntry::Item(item) = entry else {
                continue;
            };
            let Some(chord) = item.shortcut.as_ref().filter(|chord| !chord.types_text()) else {
                continue;
            };
            let id = item.id(&menu.title);
            let keystroke = keystroke(chord);
            if LABELLED.with_borrow_mut(|done| done.insert((id.clone(), keystroke.clone()))) {
                let name: &'static str = Box::leak(keystroke.into_boxed_str());
                bindings.push(KeyBinding::new(name, MenuSend { id }, Some(MENU_LABEL)));
            }
        }
    }
    cx.bind_keys(bindings);
}

/// The key context of the bindings that only label shell menu items.
pub(crate) const MENU_LABEL: &str = "MoonframeMenuLabel";

/// GPUI's name for `chord`: `secondary` is ⌘ on macOS, Ctrl elsewhere.
pub(crate) fn keystroke(chord: &Chord) -> String {
    let mac = cfg!(target_os = "macos");
    let mut parts = Vec::new();
    if chord.ctrl || (chord.secondary && !mac) {
        parts.push("ctrl");
    }
    if chord.alt {
        parts.push("alt");
    }
    if chord.shift {
        parts.push("shift");
    }
    if chord.cmd || (chord.secondary && mac) {
        parts.push("cmd");
    }
    parts.push(&chord.key);
    parts.join("-")
}

#[cfg(test)]
mod tests {
    use {super::*, gpui_kit::Action, std::sync::atomic::Ordering};

    /// Every action item in `menus`, submenus included, as (name, action).
    fn actions(menus: &[Menu]) -> Vec<(String, &dyn Action)> {
        fn walk<'a>(items: &'a [MenuItem], out: &mut Vec<(String, &'a dyn Action)>) {
            for item in items {
                match item {
                    MenuItem::Action { name, action, .. } => {
                        out.push((name.to_string(), action.as_ref()));
                    },
                    MenuItem::Submenu(menu) => walk(&menu.items, out),
                    _ => {},
                }
            }
        }
        let mut out = Vec::new();
        for menu in menus {
            walk(&menu.items, &mut out);
        }
        out
    }

    fn browses(action: &dyn Action) -> bool {
        action.as_any().is::<BrowseComponents>()
    }

    fn shell(titles: &[&str]) -> Vec<AppMenu> {
        titles
            .iter()
            .map(|title| AppMenu {
                title: (*title).to_owned(),
                items: vec![MenuEntry::Item(moonframe_core::MenuCommand {
                    label: format!("{title} item"),
                    action: moonframe_core::Action::Command(moonframe_core::Command::Reload),
                    shortcut: None,
                })],
            })
            .collect()
    }

    fn names(bar: &[Menu]) -> Vec<String> {
        bar.iter()
            .skip(1)
            .map(|menu| menu.name.to_string())
            .collect()
    }

    #[test]
    fn edit_and_view_go_where_macos_or_the_shell_puts_them() {
        assert_eq!(names(&menus(&[])), ["Edit", "View"]);
        assert_eq!(
            names(&menus(&shell(&["Help", "Mail", "Window", "File"]))),
            ["Mail", "File", "Edit", "View", "Help", "Window"]
        );
        assert_eq!(
            names(&menus(&shell(&["Mail", "View", "Edit", "Message"]))),
            ["Mail", "View", "Edit", "Message"]
        );
        assert_eq!(names(&menus(&shell(&["Mail", "View", "Message"]))), [
            "Edit", "Mail", "View", "Message"
        ]);
    }

    #[test]
    fn a_shell_edit_menu_follows_the_standard_items() {
        let bar = menus(&shell(&["Edit"]));
        let edit: Vec<String> = actions(&bar[1..2])
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(edit, [
            "Undo",
            "Redo",
            "Cut",
            "Copy",
            "Paste",
            "Select All",
            "Edit item"
        ]);
    }

    #[test]
    fn components_is_one_view_item_in_developer_mode_only() {
        let was = crate::RELEASE.load(Ordering::Relaxed);

        crate::RELEASE.store(false, Ordering::Relaxed);
        let bar = menus(&[]);
        assert!(bar.iter().all(|menu| menu.name != "Components"));
        let view: Vec<Menu> = menus(&[])
            .into_iter()
            .filter(|menu| menu.name == "View")
            .collect();
        assert_eq!(view.len(), 1, "one View menu");
        let browsing: Vec<String> = actions(&view)
            .into_iter()
            .filter(|(_, action)| browses(*action))
            .map(|(name, _)| name)
            .collect();
        let expected: &[&str] = if cfg!(feature = "studio") {
            &["Components…"]
        } else {
            &[]
        };
        assert_eq!(browsing, expected);
        let everything = actions(&bar);
        assert!(
            everything
                .iter()
                .all(|(_, action)| !action.as_any().is::<ShowComponent>()),
            "no menu item opens one component"
        );
        assert_eq!(
            everything
                .iter()
                .filter(|(_, action)| browses(*action))
                .count(),
            expected.len()
        );

        crate::RELEASE.store(true, Ordering::Relaxed);
        let bar = menus(&[]);
        assert!(actions(&bar).iter().all(|(_, action)| !browses(*action)));

        crate::RELEASE.store(was, Ordering::Relaxed);
    }
}
