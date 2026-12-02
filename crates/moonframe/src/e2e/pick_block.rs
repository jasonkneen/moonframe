//! `app:pick-block`: the pointer frames a block, ↓ and ↑ step through the
//! parts inside a markdown block, and the mod hears the one taken whole.

use super::*;

const PAGE: &str = r##"
local DOC = "# Plan\n\nShip **today**.\n\n- one\n- two *more*\n"
return mod {
	init = function() return { log = "", doc = DOC } end,
	update = function(state, msg)
		if msg == "retitle" then
			state.doc = string.gsub(state.doc, "Plan", "Plot")
		elseif msg == "pick" then
			return state, { { to = "app:pick-block", msg = { reply = "took" } } }
		elseif type(msg) == "table" and msg.msg == "took" then
			logged(state, `{msg.picked}:{msg.kind or ""}:{msg.level or ""}:{msg.text or ""}:{msg.markdown or ""}:{msg.mod or ""}`)
		end
	end,
	view = function(state)
		return shell(state, ui.column {
			ui.row { class = "pick", msg = "pick", ui.text "Pick" },
			ui.row { class = "plain", ui.text "Ship the acme release" },
			ui.column { class = "doc", width = 400, ui.markdown { text = state.doc } },
		})
	end,
}
"##;

fn point_at(window: &mut Window<'_>, at: Point<Pixels>) {
    window.cx.simulate_mouse_move(at, None, Modifiers::none());
    window.settle();
}

#[gpui_kit::test]
fn arrows_step_into_a_list_and_enter_takes_the_item(cx: &mut TestAppContext) {
    let mut window = open(cx, PAGE);
    let before = window.bounds("markdown");
    window.click("pick");
    assert_eq!(
        window.bounds("markdown"),
        before,
        "a document laid out as a list while picking stays where it was"
    );
    // The last block is the list.
    point_at(
        &mut window,
        point(before.left() + px(20.), before.bottom() - px(4.)),
    );
    window.keys("down down up enter");
    assert_eq!(window.log(), "|true:list-item::one:- one:shell");
    // Picking again, the second item, then the heading with its level.
    window.click("pick");
    point_at(
        &mut window,
        point(before.left() + px(20.), before.bottom() - px(4.)),
    );
    window.keys("down down enter");
    assert!(
        window
            .log()
            .ends_with("|true:list-item::two more:- two *more*:shell"),
        "{}",
        window.log()
    );
    window.click("pick");
    point_at(
        &mut window,
        point(before.left() + px(20.), before.top() + px(4.)),
    );
    // Its text changes in place, the same size: Enter takes it as it is.
    let app = window.app.clone();
    app.update(window.cx, |app, cx| {
        app.deliver("shell", moonframe_core::Data::from("retitle"), cx);
    });
    window.settle();
    window.keys("down enter");
    assert!(
        window.log().ends_with("|true:heading:1:Plot:# Plot:shell"),
        "a heading has no parts to step into: {}",
        window.log()
    );
}

#[gpui_kit::test]
fn a_click_takes_a_text_whole_and_escape_takes_nothing(cx: &mut TestAppContext) {
    let mut window = open(cx, PAGE);
    let plain = window.bounds("plain");
    window.click("pick");
    window.click_at(point(plain.left() + px(4.), plain.center().y));
    assert_eq!(window.log(), "|true:text::Ship the acme release::shell");
    window.click("pick");
    window.keys("escape");
    assert!(window.log().ends_with("|false:::::"), "{}", window.log());
    // Picking is over, so a click reaches the window again; but the mod
    // can't start another at once, keeping the window from the user.
    let app = window.app.clone();
    window.click("pick");
    assert!(app.read_with(window.cx, |app, _| app.inspector.blocks.is_none()));
}
