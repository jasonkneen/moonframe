//! `app:pick-block`: the pointer frames a block, ↓ and ↑ step through the
//! parts inside a markdown block, and the mod hears the one taken whole.

use super::*;

const PAGE: &str = r##"
local DOC = "# Plan\n\nShip **today**.\n\n- one\n- two *more*\n"
return mod {
	init = function() return { log = "", doc = DOC } end,
	update = function(state, msg)
		if msg == "retitle" then
			state.doc = if string.find(state.doc, "Plan", 1, true)
				then string.gsub(state.doc, "Plan", "Plot")
				else string.gsub(state.doc, "Plot", "Plan")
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

/// Starts another pick at once, as if the moment a mod waits after one
/// ended had passed.
fn pick_again(window: &mut Window<'_>) {
    let app = window.app.clone();
    app.update(window.cx, |app, _| app.inspector.block_left = None);
    window.click("pick");
}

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
    pick_again(&mut window);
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
    pick_again(&mut window);
    let heading = point(before.left() + px(20.), before.top() + px(4.));
    point_at(&mut window, heading);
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
    // A first click on text not read yet takes the block once it is.
    pick_again(&mut window);
    app.update(window.cx, |app, cx| {
        app.deliver("shell", moonframe_core::Data::from("retitle"), cx);
    });
    window.settle();
    window.click_at(heading);
    assert!(
        window.log().ends_with("|true:heading:1:Plan:# Plan:shell"),
        "{}",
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
    pick_again(&mut window);
    window.keys("escape");
    assert!(window.log().ends_with("|false:::::"), "{}", window.log());
    // Picking is over, so a click reaches the window again; but the mod
    // can't start another at once, keeping the window from the user.
    let app = window.app.clone();
    window.click("pick");
    assert!(app.read_with(window.cx, |app, _| app.inspector.blocks.is_none()));
}

#[gpui_kit::test]
fn another_mod_cannot_take_over_an_active_pick(cx: &mut TestAppContext) {
    let dir = folder(PAGE);
    std::fs::create_dir_all(dir.path().join("mods/other")).unwrap();
    std::fs::write(
        dir.path().join("mods/other/main.luau"),
        r#"
return mod {
	init = function() return { stolen = "" } end,
	update = function(state, msg)
		if msg == "steal" then
			return state, { { to = "app:pick-block", msg = { reply = "stole" } } }
		elseif type(msg) == "table" and msg.msg == "stole" then
			state.stolen = msg.text or "none"
		end
	end,
	view = function(state) return ui.text { "stolen:" .. state.stolen } end,
}"#,
    )
    .unwrap();
    let mut window = open_in(cx, dir);
    let plain = window.bounds("plain");
    let app = window.app.clone();
    window.click("pick");
    app.update(window.cx, |app, cx| {
        app.deliver("other", moonframe_core::Data::from("steal"), cx);
    });
    window.settle();
    assert_eq!(
        app.read_with(window.cx, |app, _| {
            app.inspector
                .blocks
                .as_ref()
                .map(|pick| pick.asker_mod().to_owned())
        }),
        Some("shell".to_owned()),
        "the active pick stays with the mod that started it"
    );
    let refused = app.read_with(window.cx, |app, _| {
        app.workspace.problems().into_iter().any(|(name, problem)| {
            name == "other" && problem.to_string().contains("already under way")
        })
    });
    assert!(refused, "the second mod's takeover request is refused");
    window.click_at(point(plain.left() + px(4.), plain.center().y));
    assert_eq!(window.log(), "|true:text::Ship the acme release::shell");
    let other_view = app.read_with(window.cx, |app, _| {
        format!(
            "{:?}",
            app.workspace.slot("other").and_then(|slot| slot.view())
        )
    });
    assert!(
        !other_view.contains("Ship the acme release"),
        "the other mod never receives the picked block: {other_view}"
    );
    // Right after the pick ends, another mod cannot immediately grab the
    // window either, so two mods cannot alternate and lock clicks.
    app.update(window.cx, |app, cx| {
        app.deliver("other", moonframe_core::Data::from("steal"), cx);
    });
    window.settle();
    assert!(
        app.read_with(window.cx, |app, _| app.inspector.blocks.is_none()),
        "the cooldown after a pick applies to every mod"
    );
}
