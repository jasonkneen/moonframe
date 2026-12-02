//! What a block pick draws over the window: a frame around the block the
//! pointer is on, a layer that takes the pointer (the wheel still scrolls
//! what is under it), and a banner saying how it goes.

use super::*;

impl MoonframeApp {
    /// The block pick's layers, if one is under way.
    pub(crate) fn block_pick_layers(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(pick) = &self.inspector.blocks else {
            return Vec::new();
        };
        let theme = cx.theme();
        let mut layers = vec![
            deferred(
                div()
                    .id("block-picker")
                    .absolute()
                    .inset_0()
                    .block_mouse_except_scroll()
                    .cursor_crosshair()
                    .child(crate::browser::cover())
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        this.point_block(event.position, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.take_block_at(event.position, cx);
                        }),
                    )
                    .on_scroll(cx.listener(|this, _: &ScrollEvent, window, cx| {
                        this.scrolled_while_picking();
                        // Where the block went is known once it is drawn.
                        cx.on_next_frame(window, |this, window, cx| {
                            this.point_block(window.mouse_position(), cx);
                        });
                    })),
            )
            .with_priority(PRIORITY + 1)
            .into_any_element(),
            block_banner(theme, pick.asker_mod()),
        ];
        if let Some(hovered) = &pick.hovered {
            layers.push(
                deferred(
                    div()
                        .absolute()
                        .left(hovered.bounds.origin.x)
                        .top(hovered.bounds.origin.y)
                        .w(hovered.bounds.size.width)
                        .h(hovered.bounds.size.height)
                        .border_2()
                        .border_color(theme.primary)
                        .rounded_tl(hovered.corners.top_left)
                        .rounded_tr(hovered.corners.top_right)
                        .rounded_bl(hovered.corners.bottom_left)
                        .rounded_br(hovered.corners.bottom_right),
                )
                .with_priority(PRIORITY)
                .into_any_element(),
            );
        }
        layers
    }
}

/// Says which mod asked and how picking a block goes, across the top.
fn block_banner(theme: &component::Theme, asker: &str) -> AnyElement {
    deferred(
        div()
            .absolute()
            .top(px(8.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_full()
                    .bg(theme.popover)
                    .border_1()
                    .border_color(theme.border)
                    .text_color(theme.foreground)
                    .text_xs()
                    .shadow_md()
                    .child(div().size(px(8.)).rounded_full().bg(theme.primary))
                    .child("Click a block for")
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(asker.to_owned()),
                    )
                    .child("·")
                    .child(key(theme, "↓"))
                    .child(key(theme, "↑"))
                    .child("to step into it and back,")
                    .child(key(theme, "↵"))
                    .child("to take")
                    .child(key(theme, "Esc")),
            ),
    )
    .with_priority(PRIORITY + 2)
    .into_any_element()
}
