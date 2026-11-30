//! Proportional vertical scrollbar on `ui.list`: rows remain clickable and
//! wheel-scrollable, track clicks and drags scrub 100k-row lists cleanly, and
//! `scrollbar = "never"` omits the track.

use {super::*, gpui_kit::MouseButton, std::time::Duration};

fn list_view(count: usize, row_height: usize, height: usize, scrollbar: &str) -> String {
    format!(
        r##"
return mod {{
	init = function()
		return {{ log = "" }}
	end,
	update = function(state, msg)
		if type(msg) == "table" and msg.msg == "rows" then
			logged(state, `rows {{msg.first}}-{{msg.last}} y={{msg.y}}`)
		elseif type(msg) == "table" and msg.row then
			logged(state, `click {{msg.row}}`)
		end
	end,
	view = function(state)
		return shell(state, ui.column {{ class = "box", width = 300,
			ui.list {{
				id = "items",
				count = {count},
				row_height = {row_height},
				height = {height},
				scrollbar = {scrollbar},
				range = "rows",
				row = function(i)
					return ui.row {{
						class = `row-{{i}}`,
						height = {row_height},
						msg = {{ row = i }},
						ui.text {{ `row {{i}}` }},
					}}
				end,
			}},
		}})
	end,
}}
"##
    )
}

fn latest_range(window: &mut Window<'_>) -> (usize, usize, i64) {
    window
        .cx
        .executor()
        .advance_clock(Duration::from_millis(200));
    window.settle();
    let log = window.log();
    let entry = log
        .split('|')
        .rfind(|part| part.starts_with("rows "))
        .unwrap_or_else(|| panic!("no range entry in log: {log}"));
    let mut parts = entry.split_whitespace();
    let _ = parts.next();
    let bounds = parts.next().expect("row bounds");
    let (first, last) = bounds.split_once('-').expect("first-last");
    let y = parts
        .next()
        .expect("y=<px>")
        .strip_prefix("y=")
        .expect("y=");
    (
        first.parse().expect("first"),
        last.parse().expect("last"),
        y.parse().expect("y"),
    )
}

#[gpui_kit::test]
fn list_rows_stay_clickable_and_wheel_scrollable_with_scrollbar(cx: &mut TestAppContext) {
    for mode in [r#""always""#, r#""scrolling""#, r#""hover""#, r#""never""#] {
        let mut window = open(cx, &list_view(1000, 20, 100, mode));
        assert_eq!(latest_range(&mut window), (1, 5, 0), "mode {mode}");

        // Row clicks must not be blocked by the scrollbar container.
        window.click("row-2");
        let log = window.log();
        assert!(
            log.contains("|click 2"),
            "mode {mode}: row click missed ({log})"
        );

        // Mouse wheel must still scroll the list.
        window.wheel("box", 200.0);
        let (first, last, y) = latest_range(&mut window);
        assert_eq!((first, last, y), (11, 15, 200), "mode {mode}");
    }
}

#[gpui_kit::test]
fn scrollbar_track_click_and_drag_scrub_a_100k_row_list(cx: &mut TestAppContext) {
    // 100,000 rows * 40 px = 4,000,000 px content in a 400 px viewport.
    let mut window = open(cx, &list_view(100_000, 40, 400, r#""always""#));
    assert_eq!(latest_range(&mut window), (1, 10, 0));

    let box_bounds = window.bounds("box");
    let track_x = box_bounds.right() - px(6.);

    // Click halfway down the vertical scrollbar track: jumps near row 50,000.
    let mid_y = box_bounds.top() + px(200.);
    window.click_at(point(track_x, mid_y));
    let (mid_first, mid_last, mid_y_scroll) = latest_range(&mut window);
    assert!(
        (45_000..=55_000).contains(&mid_first),
        "expected jump near middle of 100k rows, got {mid_first}-{mid_last} y={mid_y_scroll}"
    );

    // Drag the thumb from the middle down to the bottom of the track.
    window
        .cx
        .simulate_mouse_move(point(track_x, mid_y), None, Modifiers::none());
    window
        .cx
        .simulate_mouse_down(point(track_x, mid_y), MouseButton::Left, Modifiers::none());
    window.settle();
    let bottom_y = box_bounds.bottom() - px(4.);
    window.cx.simulate_mouse_move(
        point(track_x, bottom_y),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    window.settle();
    window.cx.simulate_mouse_up(
        point(track_x, bottom_y),
        MouseButton::Left,
        Modifiers::none(),
    );
    let (end_first, end_last, end_y_scroll) = latest_range(&mut window);
    assert!(
        end_last >= 98_000,
        "expected drag to reach end of 100k rows, got {end_first}-{end_last} y={end_y_scroll}"
    );
}

#[gpui_kit::test]
fn scrollbar_never_omits_the_track_so_right_edge_clicks_reach_rows(cx: &mut TestAppContext) {
    let mut window = open(cx, &list_view(1000, 20, 100, r#""never""#));
    assert_eq!(latest_range(&mut window), (1, 5, 0));

    let row = window.bounds("row-3");
    let right_edge = point(row.right() - px(5.), row.center().y);
    window.click_at(right_edge);

    let log = window.log();
    assert!(
        log.contains("|click 3"),
        "expected click on right edge to hit row 3 with scrollbar = never ({log})"
    );
    assert_eq!(latest_range(&mut window), (1, 5, 0));
}
