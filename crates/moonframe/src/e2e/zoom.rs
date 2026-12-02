//! `app:zoom`: a mod zooms every window. What a mod sizes grows with it,
//! the zoom reads back as `app.zoom`, and what the app tells the mod about
//! sizes and scrolling stays in the mod's own pixels.

use super::*;

const PAGE: &str = r##"
return mod {
	init = function() return { log = "" } end,
	update = function(state, msg)
		if msg == "zoom" then
			return state, { { to = "app:zoom", msg = { scale = 1.5 } } }
		elseif msg == "back" then
			return state, { { to = "app:zoom", msg = { scale = 1 } } }
		elseif type(msg) == "table" then
			logged(state, `y={msg.y} height={msg.height} content={msg.content_height}`)
		end
	end,
	view = function(state, app)
		local rows = {}
		for i = 1, 20 do
			table.insert(rows, ui.row { height = 40, shrink = false, ui.text { `row {i}` } })
		end
		return shell(state, ui.column {
			ui.text { `zoom={app.zoom} wide={app.window.width}` },
			ui.row { class = "zoom", msg = "zoom", ui.text "Zoom" },
			ui.row { class = "back", msg = "back", ui.text "Back" },
			ui.row { class = "box", width = 200, height = 50 },
			ui.column { class = "list", height = 100, gap = "none", scroll = true, measure = "list", table.unpack(rows) },
		})
	end,
}
"##;

#[gpui_kit::test]
fn a_mod_zooms_every_length_it_gives_and_still_reads_its_own(cx: &mut TestAppContext) {
    let mut window = open(cx, PAGE);
    let before = window.bounds("box");
    let wide = window.cx.update(|window, _| window.viewport_size().width);
    assert!(window.view().contains("zoom=1 "), "{}", window.view());
    window.click("zoom");
    let after = window.bounds("box");
    assert_eq!(after.size.width, before.size.width * 1.5);
    assert_eq!(after.size.height, before.size.height * 1.5);
    let unzoomed = (f32::from(wide) / 1.5).round();
    assert!(
        window.view().contains(&format!("zoom=1.5 wide={unzoomed}")),
        "the window reads narrower at 150%: {}",
        window.view()
    );
    window.wheel("list", 300.0);
    let log = window.log();
    let last = log.split('|').next_back().unwrap_or_default();
    assert!(
        last == "y=200 height=100 content=800",
        "the list measures in the mod's pixels: {log}"
    );
    window.click("back");
    assert_eq!(window.bounds("box").size, before.size);
    assert!(window.view().contains("zoom=1 "), "{}", window.view());
}

#[gpui_kit::test]
fn a_flood_of_zoom_requests_is_capped(cx: &mut TestAppContext) {
    const FLOOD: &str = r##"
return mod {
	init = function() return { log = "" } end,
	update = function(state, msg)
		if msg == "flood" then
			local sends = {}
			for i = 1, 20 do
				table.insert(sends, { to = "app:zoom", msg = { scale = if i % 2 == 1 then 1.25 else 1.5 } })
			end
			-- Past the burst cap: must be ignored.
			table.insert(sends, { to = "app:zoom", msg = { scale = 2 } })
			return state, sends
		end
	end,
	view = function(state, app)
		return shell(state, ui.column {
			ui.text { `zoom={app.zoom}` },
			ui.row { class = "flood", msg = "flood", ui.text "Flood" },
		})
	end,
}
"##;
    crate::zoom::set_scale(1.);
    let mut window = open(cx, FLOOD);
    window.click("flood");
    let view = window.view();
    assert!(
        view.contains("zoom=1.25") || view.contains("zoom=1.5"),
        "initial zoom changes applied before the cap: {view}"
    );
    assert!(
        !view.contains("zoom=2"),
        "zoom requests past the burst cap were ignored: {view}"
    );
    crate::zoom::set_scale(1.);
}
