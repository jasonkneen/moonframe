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
