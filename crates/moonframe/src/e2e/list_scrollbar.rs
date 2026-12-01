//! Proportional vertical scrollbar on `ui.list`: rows remain clickable and
//! wheel-scrollable, track clicks and drags scrub 100k-row lists cleanly,
//! each visibility mode (`always`, `scrolling`, `hover`, `never`) reveals and
//! hides the track when expected, and `scrollbar = "never"` omits the track.

use {
    super::*,
    gpui_kit::{MouseButton, base::Theme as BaseTheme, component::scroll::ScrollbarMotion},
    std::time::Duration,
};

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

fn click_count(log: &str) -> usize {
    log.split('|')
        .filter(|part| part.starts_with("click "))
        .count()
}

/// Shortens the base scrollbar idle hold so e2e tests can observe fade/hide
/// without waiting the default 2s + 500ms while still leaving generous margin
/// to assert visibility immediately after scrolling or hovering.
fn use_short_scrollbar_idle(window: &mut Window<'_>, idle: Duration) {
    window.cx.update(|_, cx| {
        let base = BaseTheme::global_mut(cx);
        base.scrollbar = base.scrollbar.clone().with_motion(
            ScrollbarMotion::default()
                .with_idle(idle)
                .with_enter(Duration::ZERO)
                .with_exit(Duration::ZERO),
        );
    });
    window.settle();
}

/// Advances both monotonic wall-clock time (read by `gpui-base`'s `Scrollbar`
/// via `Instant::now()`) and GPUI's simulated test clock so the idle timer
/// fires and the hidden frame paints.
fn wait_past_idle(window: &mut Window<'_>, duration: Duration) {
    std::thread::sleep(duration);
    window.cx.executor().advance_clock(duration);
    window.settle();
}

#[gpui_kit::test]
fn scrollbar_always_is_visible_immediately_without_scrolling_or_hovering(cx: &mut TestAppContext) {
    let mut window = open(cx, &list_view(1000, 20, 100, r#""always""#));
    assert_eq!(latest_range(&mut window), (1, 5, 0));

    let box_bounds = window.bounds("box");
    let track_x = box_bounds.right() - px(6.);
    let track_70 = point(track_x, box_bounds.top() + px(70.));

    // Without scrolling or hovering first, clicking the track must scrub the
    // list and swallow the click rather than hitting row 4 underneath.
    window.cx.simulate_click(track_70, Modifiers::none());
    window.settle();

    let log = window.log();
    assert_eq!(
        click_count(&log),
        0,
        "always-visible scrollbar should intercept track click ({log})"
    );
    let (first, last, y) = latest_range(&mut window);
    assert!(
        first > 400,
        "always-visible scrollbar should jump on track click, got {first}-{last} y={y}"
    );
}

#[gpui_kit::test]
fn scrollbar_never_stays_hidden_while_hovering_and_scrolling(cx: &mut TestAppContext) {
    let mut window = open(cx, &list_view(1000, 20, 100, r#""never""#));
    assert_eq!(latest_range(&mut window), (1, 5, 0));

    let box_bounds = window.bounds("box");
    let track_x = box_bounds.right() - px(6.);
    let track_70 = point(track_x, box_bounds.top() + px(70.));

    // Hover over the right edge, wheel-scroll, and hover again: the track must
    // still be absent so clicks on the right edge reach the row underneath.
    window
        .cx
        .simulate_mouse_move(track_70, None, Modifiers::none());
    window.settle();
    window.wheel("box", 200.0);
    assert_eq!(latest_range(&mut window), (11, 15, 200));

    window
        .cx
        .simulate_mouse_move(track_70, None, Modifiers::none());
    window.settle();
    window.cx.simulate_click(track_70, Modifiers::none());
    window.settle();

    let log = window.log();
    assert!(
        log.contains("|click 14"),
        "scrollbar = never must let right-edge clicks reach row 14 ({log})"
    );
    assert_eq!(latest_range(&mut window), (11, 15, 200));
}

#[gpui_kit::test]
fn scrollbar_scrolling_appears_on_scroll_and_hides_after_idle(cx: &mut TestAppContext) {
    let mut window = open(cx, &list_view(1000, 20, 100, r#""scrolling""#));
    use_short_scrollbar_idle(&mut window, Duration::from_millis(600));
    assert_eq!(latest_range(&mut window), (1, 5, 0));

    let box_bounds = window.bounds("box");
    let track_x = box_bounds.right() - px(6.);
    let track_70 = point(track_x, box_bounds.top() + px(70.));
    let track_30 = point(track_x, box_bounds.top() + px(30.));
    let outside = point(box_bounds.right() + px(40.), box_bounds.center().y);

    // Initially hidden before any scroll, even when the pointer moves onto the
    // right edge: clicking passes through to row 4 and does not scrub.
    window
        .cx
        .simulate_mouse_move(track_70, None, Modifiers::none());
    window.settle();
    window.cx.simulate_click(track_70, Modifiers::none());
    window.settle();
    let log = window.log();
    assert!(
        log.contains("|click 4"),
        "scrolling scrollbar must stay hidden before scroll ({log})"
    );
    assert_eq!(latest_range(&mut window), (1, 5, 0));

    // Wheel scrolling reveals the scrollbar immediately: clicking the track
    // scrubs far down instead of clicking the row underneath.
    let clicks_before_scroll = click_count(&window.log());
    window.wheel("box", 200.0);
    window.cx.simulate_click(track_70, Modifiers::none());
    window.settle();
    let log = window.log();
    assert_eq!(
        click_count(&log),
        clicks_before_scroll,
        "scrolling scrollbar should intercept track click immediately after scroll ({log})"
    );
    let (jumped_first, jumped_last, jumped_y) = latest_range(&mut window);
    assert!(
        jumped_first > 400,
        "scrolling scrollbar should scrub after wheel scroll, got {jumped_first}-{jumped_last} y={jumped_y}"
    );

    // Move pointer away and let the idle timeout elapse: the scrollbar hides
    // again, so a click on the right edge reaches the row without scrubbing.
    window
        .cx
        .simulate_mouse_move(outside, None, Modifiers::none());
    window.settle();
    wait_past_idle(&mut window, Duration::from_millis(700));

    let clicks_before_idle_click = click_count(&window.log());
    window.cx.simulate_click(track_30, Modifiers::none());
    window.settle();
    let log = window.log();
    assert_eq!(
        click_count(&log),
        clicks_before_idle_click + 1,
        "scrolling scrollbar should hide after idle so clicks reach rows again ({log})"
    );
    assert_eq!(
        latest_range(&mut window),
        (jumped_first, jumped_last, jumped_y)
    );
}

#[gpui_kit::test]
fn scrollbar_hover_shows_on_pointer_enter_and_hides_after_leave(cx: &mut TestAppContext) {
    let mut window = open(cx, &list_view(1000, 20, 100, r#""hover""#));
    use_short_scrollbar_idle(&mut window, Duration::from_millis(600));
    assert_eq!(latest_range(&mut window), (1, 5, 0));

    let box_bounds = window.bounds("box");
    let track_x = box_bounds.right() - px(6.);
    let track_70 = point(track_x, box_bounds.top() + px(70.));
    let track_30 = point(track_x, box_bounds.top() + px(30.));
    let outside = point(box_bounds.right() + px(40.), box_bounds.center().y);

    // Hidden initially while the pointer is outside the list.
    window
        .cx
        .simulate_mouse_move(outside, None, Modifiers::none());
    window.settle();
    window.cx.simulate_click(track_70, Modifiers::none());
    window.settle();
    let log = window.log();
    assert!(
        log.contains("|click 4"),
        "hover scrollbar must stay hidden while pointer is outside ({log})"
    );
    assert_eq!(latest_range(&mut window), (1, 5, 0));

    // Moving the pointer inside the list onto the track reveals the scrollbar:
    // clicking the track now intercepts the click and scrubs the list.
    let clicks_before_hover = click_count(&window.log());
    window
        .cx
        .simulate_mouse_move(track_70, None, Modifiers::none());
    window.settle();
    window.cx.simulate_click(track_70, Modifiers::none());
    window.settle();
    let log = window.log();
    assert_eq!(
        click_count(&log),
        clicks_before_hover,
        "hover scrollbar should intercept track click once pointer enters ({log})"
    );
    let (jumped_first, jumped_last, jumped_y) = latest_range(&mut window);
    assert!(
        jumped_first > 400,
        "hover scrollbar should scrub once hovered, got {jumped_first}-{jumped_last} y={jumped_y}"
    );

    // Moving the pointer outside the list hides the scrollbar again after its
    // idle hold, so clicks on the right edge pass through to the rows.
    window
        .cx
        .simulate_mouse_move(outside, None, Modifiers::none());
    window.settle();
    wait_past_idle(&mut window, Duration::from_millis(700));

    let clicks_before_leave_click = click_count(&window.log());
    window.cx.simulate_click(track_30, Modifiers::none());
    window.settle();
    let log = window.log();
    assert_eq!(
        click_count(&log),
        clicks_before_leave_click + 1,
        "hover scrollbar should hide after pointer leaves so clicks reach rows ({log})"
    );
    assert_eq!(
        latest_range(&mut window),
        (jumped_first, jumped_last, jumped_y)
    );
}
