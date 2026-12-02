//! `app:window` with a folder and `state = "scratch"`: a mod from outside
//! the app opens in a window of its own, hears what it was sent, and as the
//! window closes it goes, with what it kept, and the asker hears so.

use super::*;

/// A mod outside the app's folders that shows the last thing it heard.
const TRIED: &str = r#"
return mod {
	init = function() return { said = "nothing" } end,
	update = function(state, msg) state.said = msg end,
	view = function(state) return ui.text { "said:" .. state.said } end,
}
"#;

/// A shell that opens `folder` in a scratch window on `try`, the same
/// folder named as `again` on `again`, and closes it on `close`.
fn shell(folder: &Path, again: &Path) -> String {
    format!(
        r#"
return mod {{
	init = function(previous) return previous or {{ log = "" }} end,
	update = function(state, msg)
		if msg == "try" then
			return state, {{ {{ to = "app:window", msg = {{ open = "{folder}", state = "scratch",
				title = "Notes (trying)", send = "hello", closed = "tried" }} }} }}
		elseif msg == "again" then
			return state, {{ {{ to = "app:window", msg = {{ open = "{again}", state = "scratch" }} }} }}
		elseif msg == "close" then
			return state, {{ {{ to = "app:window", msg = {{ close = "scratch:notes" }} }} }}
		elseif msg == "tried" then
			logged(state, "tried")
		end
	end,
	view = function(state)
		return shell(state, ui.column {{
			ui.row {{ class = "try", msg = "try", ui.text "Try" }},
			ui.row {{ class = "again", msg = "again", ui.text "Again" }},
			ui.row {{ class = "close", msg = "close", ui.text "Close" }},
		}})
	end,
}}
"#,
        folder = folder.display(),
        again = again.display(),
    )
}

#[gpui_kit::test]
fn a_mod_from_a_folder_runs_in_a_scratch_window_thrown_away_as_it_closes(cx: &mut TestAppContext) {
    let outside = tempfile::tempdir().unwrap();
    let notes = outside.path().join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(notes.join("main.luau"), TRIED).unwrap();
    let again = notes.join("..").join("notes");
    let mut window = open(cx, &shell(&notes, &again));
    let count = |window: &mut Window<'_>| window.cx.update(|_, cx| cx.windows().len());
    let windows = count(&mut window);
    window.click("try");
    let app = window.app.clone();
    let view = app.read_with(window.cx, |app, _| {
        app.workspace
            .slot("scratch:notes")
            .and_then(|slot| slot.view())
            .map(|view| format!("{view:?}"))
            .unwrap_or_default()
    });
    assert!(
        view.contains("said:hello"),
        "it heard what it was sent: {view}"
    );
    assert_eq!(count(&mut window), windows + 1);
    // Asked again, the same folder raises its window, however it is named.
    window.click("try");
    window.click("again");
    assert_eq!(count(&mut window), windows + 1);
    window.click("close");
    assert_eq!(count(&mut window), windows);
    assert_eq!(window.log(), "|tried");
    assert!(app.read_with(window.cx, |app, _| {
        app.scratch.is_empty() && app.workspace.slot("scratch:notes").is_none()
    }));
}

#[gpui_kit::test]
fn scratch_windows_are_rate_limited_capped_and_cannot_nest(cx: &mut TestAppContext) {
    let outside = tempfile::tempdir().unwrap();
    let mut dirs = Vec::new();
    for i in 0..10 {
        let dir = outside.path().join(format!("s{i}"));
        std::fs::create_dir_all(&dir).unwrap();
        let body = if i == 0 {
            // Tries to open another scratch window on message `nest`.
            let target = outside.path().join("s1");
            format!(
                r#"
return mod {{
	update = function(state, msg)
		if msg == "nest" then
			return state, {{ {{ to = "app:window", msg = {{ open = "{}", state = "scratch" }} }} }}
		end
	end,
	view = function() return ui.text "nested" end,
}}
"#,
                target.display()
            )
        } else {
            TRIED.to_owned()
        };
        std::fs::write(dir.join("main.luau"), body).unwrap();
        dirs.push(dir);
    }

    let opener = r#"
return mod {
	update = function(state, msg)
		if type(msg) == "string" then
			return state, { { to = "app:window", msg = { open = msg, state = "scratch" } } }
		end
	end,
	view = function() return ui.text "opener" end,
}
"#;
    let dir = folder(
        r#"
return mod {
	update = function(state, msg)
		if type(msg) == "table" and msg.close then
			return state, { { to = "app:window", msg = { close = msg.close } } }
		elseif type(msg) == "string" then
			return state, { { to = "app:window", msg = { open = msg, state = "scratch" } } }
		end
	end,
	view = function(state) return shell(state, ui.text "root") end,
}
"#,
    );
    for name in ["a", "b", "c"] {
        let mod_dir = dir.path().join("mods").join(name);
        std::fs::create_dir_all(&mod_dir).unwrap();
        std::fs::write(mod_dir.join("main.luau"), opener).unwrap();
    }

    let mut window = open_in(cx, dir);
    let app = window.app.clone();
    let send = |window: &mut Window<'_>, to: &str, msg: &str| {
        app.update(window.cx, |app, cx| app.deliver(to, msg.into(), cx));
        window.settle();
    };
    let error = |window: &mut Window<'_>, slot: &str| {
        app.read_with(window.cx, |app, _| {
            app.workspace
                .slot(slot)
                .and_then(|s| s.error())
                .map(|e| e.to_string())
                .unwrap_or_default()
        })
    };
    let open_count = |window: &mut Window<'_>| app.read_with(window.cx, |app, _| app.scratch.len());

    // 1. Open s0, then immediately try to open s1: rate-limited.
    send(&mut window, "a", &dirs[0].display().to_string());
    assert_eq!(open_count(&mut window), 1);
    app.update(window.cx, |app, _| app.start_reload_cooldown());
    send(&mut window, "a", &dirs[1].display().to_string());
    assert_eq!(open_count(&mut window), 1);
    assert!(
        error(&mut window, "a").contains("once a second"),
        "{}",
        error(&mut window, "a")
    );

    // 2. A scratch window cannot open another scratch window, even past cooldown.
    app.update(window.cx, |app, _| app.clear_reload_cooldown());
    send(&mut window, "scratch:s0", "nest");
    assert_eq!(open_count(&mut window), 1);
    assert!(
        error(&mut window, "scratch:s0").contains("cannot open another"),
        "{}",
        error(&mut window, "scratch:s0")
    );

    // 3. Per-mod cap: `a` opens 3 more (4 total), then a 5th is refused.
    for dir in &dirs[1..4] {
        app.update(window.cx, |app, _| app.clear_reload_cooldown());
        send(&mut window, "a", &dir.display().to_string());
    }
    assert_eq!(open_count(&mut window), 4);
    app.update(window.cx, |app, _| app.clear_reload_cooldown());
    send(&mut window, "a", &dirs[4].display().to_string());
    assert_eq!(open_count(&mut window), 4);
    assert!(
        error(&mut window, "a").contains("already has 4"),
        "{}",
        error(&mut window, "a")
    );

    // 4. Global cap: `b` opens 4 more (8 total), then `c` is refused.
    for dir in &dirs[4..8] {
        app.update(window.cx, |app, _| app.clear_reload_cooldown());
        send(&mut window, "b", &dir.display().to_string());
    }
    assert_eq!(open_count(&mut window), 8);
    app.update(window.cx, |app, _| app.clear_reload_cooldown());
    send(&mut window, "c", &dirs[8].display().to_string());
    assert_eq!(open_count(&mut window), 8);
    assert!(
        error(&mut window, "c").contains("at most 8"),
        "{}",
        error(&mut window, "c")
    );
}

#[gpui_kit::test]
fn a_second_main_window_reuses_an_open_scratch_window(cx: &mut TestAppContext) {
    let outside = tempfile::tempdir().unwrap();
    let notes = outside.path().join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(notes.join("main.luau"), TRIED).unwrap();
    let again = notes.join("..").join("notes");
    let dir = folder(&format!(
        r#"
return mod {{
	init = function() return {{ log = "" }} end,
	update = function(state, msg)
		if msg == "first" then
			return state, {{ {{ to = "app:window", msg = {{ open = "{}", state = "scratch", send = "from-one" }} }} }}
		elseif msg == "second" then
			return state, {{ {{ to = "app:window", msg = {{ open = "{}", state = "scratch", send = "from-two" }} }} }}
		elseif msg == "close" then
			return state, {{ {{ to = "app:window", msg = {{ close = "scratch:notes" }} }} }}
		end
	end,
	view = function(state) return shell(state, ui.text "win") end,
}}
"#,
        notes.display(),
        again.display(),
    ));
    let mut first = open_in(cx, dir);
    first.cx.update(|_, cx| crate::open_main_window(cx));
    first.settle();
    let all = first.cx.update(|_, cx| crate::app::main_windows(cx));
    assert_eq!(all.len(), 2);
    let second = all
        .into_iter()
        .find(|app| app != &first.app)
        .expect("second main window");
    let count = |window: &mut Window<'_>| window.cx.update(|_, cx| cx.windows().len());
    let before = count(&mut first);

    let first_app = first.app.clone();
    first_app.update(first.cx, |app, cx| app.deliver("shell", "first".into(), cx));
    first.settle();
    assert_eq!(count(&mut first), before + 1);

    // Asking from the second main window raises the existing scratch window
    // instead of opening a second copy.
    second.update(first.cx, |app, cx| {
        app.deliver("shell", "second".into(), cx)
    });
    first.settle();
    assert_eq!(count(&mut first), before + 1);
    assert!(second.read_with(first.cx, |app, _| app.scratch.is_empty()));
    let view = first_app.read_with(first.cx, |app, _| {
        app.workspace
            .slot("scratch:notes")
            .and_then(|slot| slot.view())
            .map(|view| format!("{view:?}"))
            .unwrap_or_default()
    });
    assert!(
        view.contains("said:from-two"),
        "existing scratch window should hear send from second main window: {view}"
    );

    // Closing from the second main window closes the first window's scratch window.
    second.update(first.cx, |app, cx| app.deliver("shell", "close".into(), cx));
    first.settle();
    assert_eq!(count(&mut first), before);
    assert!(first_app.read_with(first.cx, |app, _| {
        app.scratch.is_empty() && app.workspace.slot("scratch:notes").is_none()
    }));
}
