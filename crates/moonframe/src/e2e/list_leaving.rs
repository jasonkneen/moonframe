//! A keyed row of a `ui.list` with a `transition` rule, taken out, keeps
//! its last drawing where it was and shrinks away while the rows under it
//! move up into its room.

use super::*;

/// Four keyed rows 20 high; "Drop" takes out the second.
fn rows(transition: &str) -> String {
    format!(
        r##"
return mod {{
	init = function()
		return {{ log = "", rows = {{ "a", "b", "c", "d" }} }}
	end,
	update = function(state, msg)
		if msg == "drop" then table.remove(state.rows, 2) end
	end,
	styles = {{ [".leaves"] = {{ transition = "{transition}" }} }},
	view = function(state)
		return shell(state, ui.column {{
			ui.row {{ class = "drop", msg = "drop", ui.text {{ "Drop" }} }},
			ui.column {{ class = "rows", height = 200,
				ui.list {{ count = #state.rows, row_height = 20, row = function(i)
					local name = state.rows[i]
					return ui.row {{ key = name, class = `row-{{name}} leaves`, height = 20, ui.text {{ name }} }}
				end }},
			}},
		}})
	end,
}}
"##
    )
}

fn top(window: &mut Window, selector: &'static str) -> f32 {
    f32::from(window.bounds(selector).top())
}

#[gpui_kit::test]
fn a_row_taken_out_shrinks_away_where_it_was(cx: &mut TestAppContext) {
    let mut window = open(cx, &rows("slide 10s linear"));
    let first = top(&mut window, "row-a");
    assert_eq!(top(&mut window, "row-c"), first + 40.0);
    window.click("drop");
    // Mid-way, the row is still drawn where it was, and the next row is
    // still below it: it has not jumped up into the room yet.
    assert!(window.shows("row-b"), "the row that went is still drawn");
    assert_eq!(top(&mut window, "row-b"), first + 20.0);
    let next = top(&mut window, "row-c");
    assert!(
        next > first + 30.0 && next <= first + 40.0,
        "{next} {first}"
    );
}

#[gpui_kit::test]
fn once_it_is_gone_the_rows_under_it_have_moved_up(cx: &mut TestAppContext) {
    let mut window = open(cx, &rows("slide 120ms linear"));
    let first = top(&mut window, "row-a");
    window.click("drop");
    for _ in 0..12 {
        std::thread::sleep(std::time::Duration::from_millis(25));
        window.settle();
    }
    assert!(!window.shows("row-b"), "the row is gone");
    assert_eq!(top(&mut window, "row-c"), first + 20.0);
    assert_eq!(top(&mut window, "row-d"), first + 40.0);
}

#[gpui_kit::test]
fn a_row_without_a_transition_goes_at_once(cx: &mut TestAppContext) {
    let mut window = open(cx, &rows("none"));
    let first = top(&mut window, "row-a");
    window.click("drop");
    assert!(!window.shows("row-b"));
    assert_eq!(top(&mut window, "row-c"), first + 20.0);
}

/// Forty keyed rows 20 high in a box 100 high; "Drop" takes out the sixth.
const LONG: &str = r##"
return mod {
	init = function()
		local rows = {}
		for i = 1, 40 do rows[i] = `k{i}` end
		return { log = "", rows = rows }
	end,
	update = function(state, msg)
		if msg == "drop" then table.remove(state.rows, 6) end
	end,
	styles = { [".leaves"] = { transition = "slide 10s linear" } },
	view = function(state)
		return shell(state, ui.column {
			ui.row { class = "drop", msg = "drop", ui.text { "Drop" } },
			ui.column { class = "box",
				ui.list { count = #state.rows, row_height = 20, height = 100, row = function(i)
					local name = state.rows[i]
					return ui.row { key = name, class = `row-{name} leaves`, height = 20, ui.text { name } }
				end },
			},
		})
	end,
}
"##;

#[gpui_kit::test]
fn a_row_going_above_what_shows_leaves_the_row_read_in_place(cx: &mut TestAppContext) {
    let mut window = open(cx, LONG);
    window.wheel("box", 200.0);
    let read = top(&mut window, "row-k11");
    window.click("drop");
    // The sixth row went from above what shows: it goes at once, and the
    // row at the top stays where it was.
    assert!(!window.shows("row-k6"), "the row above went at once");
    assert_eq!(top(&mut window, "row-k11"), read);
}
