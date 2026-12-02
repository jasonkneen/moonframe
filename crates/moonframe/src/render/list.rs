//! `ui.list`: rows, of one height or each its own, in a box that scrolls,
//! of which only those the view built are drawn. Where the box is scrolled
//! says which rows show; when they are not all built, the painter asks the
//! mod for them once the frame is drawn, and the next frame has them.

use {
    super::{Cx, Draw, Painter, Place, styling::FrameExt as _},
    gpui_kit::{component::ActiveTheme, *},
    moonframe_core::{Direction, List, ListWindow, Part, Space},
};

// keep-sorted start
mod leaving;
mod range;
mod scroll;
mod scrollbar;
mod sync;
// keep-sorted end

pub(crate) use sync::{closed as sync_closed, sync as sync_lists};

/// Rows built beyond those showing, on each side, so scrolling a little
/// never waits for the mod.
const OVERSCAN: usize = 16;
/// The height assumed before the list has been laid out once.
const FIRST_HEIGHT: f32 = 800.;

impl<'w> Draw<'w> for List {
    fn draw(&'w self, painter: &mut Painter<'w, '_>, place: &Place<'w>, cx: Cx) -> AnyElement {
        let look = painter.look(Part::List, &self.look, false, place);
        let handle = painter.motion.scroll(&place.path);
        let rows_of = &self.row_height;
        // Last frame's layout: where it is scrolled (kept on its first row,
        // or moved where `scroll_to` asks), and how tall it is.
        let pad = scroll::Pad {
            top: self
                .frame
                .padding
                .map(Space::pixels)
                .or(look.base.padding.top)
                .unwrap_or(0.0),
            bottom: self
                .frame
                .padding
                .map(Space::pixels)
                .or(look.base.padding.bottom)
                .unwrap_or(0.0),
        };
        sync::remember(painter.window, &place.path, place.owner, &self.id, pad);
        // Decide whether the reader was at the bottom *before* `scroll::place`
        // adjusts the offset for prepended keyed history rows: otherwise a
        // large page prepended above can push the moved offset past the
        // previous `max_offset` and falsely trigger `follow`.
        let was_at_end = self.frame.follow && super::styling::at_vertical_end(&handle);
        // How far down its rows the box showed from as the frame began.
        let showed = crate::zoom::unscaled(-handle.offset().y).max(0.0) - pad.top;
        let placed = scroll::place(self, &handle, pad, painter.window, &place.path);
        let mut scrolled = placed.scrolled;
        painter.animating |= placed.again;
        let before = handle.offset().y;
        if was_at_end && !placed.jumped {
            handle.scroll_to_bottom();
        }
        if self.ends.is_none() {
            super::ends::not_asked(painter, place);
        }
        let ends = self
            .ends
            .as_deref()
            .and_then(|ends| super::ends::vertical(ends, &handle, painter, place, cx));
        let height = crate::zoom::unscaled(handle.bounds().size.height);
        let height = if height > 0.0 {
            height
        } else {
            FIRST_HEIGHT
        };
        if handle.offset().y != before {
            // `follow` or `scroll_end` may set `-Pixels::MAX`, which GPUI clamps
            // in prepaint; clamp here too so the bottom rows are requested now.
            let max_scroll = (pad.top + rows_of.total(self.count) + pad.bottom - height).max(0.0);
            scrolled = crate::zoom::unscaled(-handle.offset().y).clamp(0.0, max_scroll);
        }
        let shown = rows_of.shown(scrolled, height, self.count);
        let built = self.start..self.start + self.rows.len();
        if shown.start < built.start || shown.end > built.end {
            painter
                .list_requests
                .push((place.owner.to_owned(), self.id.clone(), ListWindow {
                    start: shown.start.saturating_sub(OVERSCAN),
                    len: shown.len() + 2 * OVERSCAN,
                }));
        }
        // Keyed rows that went since the last frame, shrinking away.
        let leaving = leaving::Leaving::plan(painter, place, self, showed);
        let rows: Vec<AnyElement> = painter.faded(look.base.opacity, |painter| {
            let mut rows: Vec<AnyElement> = self
                .rows
                .iter()
                .enumerate()
                .map(|(offset, node)| {
                    let index = self.start + offset;
                    let child = node.draw(painter, &leaving::row_place(place, node, index), cx);
                    div()
                        .absolute()
                        .top(crate::zoom::px(rows_of.top(index) + leaving.offset(index)))
                        .left_0()
                        .right_0()
                        .h(crate::zoom::px(rows_of.height(index)))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .overflow_hidden()
                        .child(child)
                        .into_any_element()
                })
                .collect();
            rows.extend(leaving.draw(painter, rows_of, cx));
            rows
        });
        // Where the rows sit, under the list's padding, for `range`.
        let laid = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let measure = self.range.is_some().then(|| {
            let laid = laid.clone();
            canvas(move |bounds, _, _| laid.set(bounds), |_, (), _, _| {})
                .absolute()
                .size_full()
        });
        let theme = cx.theme();
        let scroller = div()
            .id(place.part("scroll").id())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .arranged(
                &self.frame,
                &look.base,
                Direction::Column,
                (Space::None, Space::None),
            )
            .overflow_y_scroll()
            .track_scroll(&handle)
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .w_full()
                    .h(crate::zoom::px(rows_of.total(self.count) + leaving.extra()))
                    .children(rows)
                    .children(measure),
            )
            .children(self.range.as_ref().and_then(|range| {
                range::reader(
                    &self.id, range, &handle, laid, rows_of, self.count, painter, place, cx,
                )
            }))
            .children(ends);
        scrollbar::wrap(scroller, self, &look, &handle, place, theme)
    }
}

#[cfg(test)]
mod tests {
    use moonframe_core::ListWindow;

    #[test]
    fn a_window_stops_at_the_last_row() {
        let window = ListWindow { start: 90, len: 40 };
        assert_eq!(window.range(100), 90..100);
        assert_eq!(window.range(50), 50..50);
        let huge = ListWindow {
            start: 0,
            len: usize::MAX,
        };
        assert_eq!(huge.range(5000).len(), ListWindow::MAX);
    }
}
