//! `app:window` with a folder and `state = "scratch"`: a mod from outside
//! the app opens in a window of its own, hears what it was sent, and as the
//! window closes its throwaway state goes and the asker hears so.

use super::*;

/// A mod outside the app's folders that shows the last thing it heard.
const TRIED: &str = r#"
return mod {
	init = function() return { said = "nothing" } end,
	update = function(state, msg) state.said = msg end,
	view = function(state) return ui.text { "said:" .. state.said } end,
}
"#;

fn shell(folder: &Path) -> String {
    format!(
        r#"
return mod {{
	init = function(previous) return previous or {{ log = "" }} end,
	update = function(state, msg)
		if msg == "try" then
			return state, {{ {{ to = "app:window", msg = {{ open = "{folder}", state = "scratch",
				title = "Notes (trying)", send = "hello", closed = "tried" }} }} }}
		elseif msg == "close" then
			return state, {{ {{ to = "app:window", msg = {{ close = "scratch:notes" }} }} }}
		elseif msg == "tried" then
			logged(state, "tried")
		end
	end,
	view = function(state)
		return shell(state, ui.column {{
			ui.row {{ class = "try", msg = "try", ui.text "Try" }},
			ui.row {{ class = "close", msg = "close", ui.text "Close" }},
		}})
	end,
}}
"#,
        folder = folder.display()
    )
}

#[gpui_kit::test]
fn a_mod_from_a_folder_runs_in_a_scratch_window_thrown_away_as_it_closes(cx: &mut TestAppContext) {
    let outside = tempfile::tempdir().unwrap();
    let notes = outside.path().join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(notes.join("main.luau"), TRIED).unwrap();
    let mut window = open(cx, &shell(&notes));
    let windows = window.cx.update(|_, cx| cx.windows().len());
    window.click("try");
    let app = window.app.clone();
    let state = app.read_with(window.cx, |app, _| {
        let view = app
            .workspace
            .slot("scratch:notes")
            .and_then(|slot| slot.view())
            .map(|view| format!("{view:?}"))
            .unwrap_or_default();
        assert!(
            view.contains("said:hello"),
            "it heard what it was sent: {view}"
        );
        app.scratch["scratch:notes"].state().to_owned()
    });
    assert!(state.is_dir());
    assert_eq!(window.cx.update(|_, cx| cx.windows().len()), windows + 1);
    // Asked again, the same folder raises its window.
    window.click("try");
    assert_eq!(window.cx.update(|_, cx| cx.windows().len()), windows + 1);
    window.click("close");
    assert_eq!(window.cx.update(|_, cx| cx.windows().len()), windows);
    assert_eq!(window.log(), "|tried");
    assert!(!state.exists(), "its state is thrown away");
    assert!(app.read_with(window.cx, |app, _| app.scratch.is_empty()));
}
