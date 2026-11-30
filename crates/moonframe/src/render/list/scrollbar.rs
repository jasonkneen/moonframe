//! Proportional vertical scrollbar for `ui.list`.
//!
//! Attaches a macOS-proportioned [`Scrollbar`] as a sibling of the scrollable
//! list container inside a `.relative()` wrapper (never an `inset_0` blocking
//! overlay, so clicks and wheel events always reach rows). A compact
//! [`MIN_THUMB_LENGTH`] (`22 px`, `14 px` visible after insets) keeps huge
//! lists (100k+ rows) visually distinct from short ones and smoothly grabbable.

use {
    super::super::{
        Place,
        styling::{FrameExt as _, LookExt as _},
    },
    gpui_kit::{
        component::{
            Theme,
            scroll::{Scrollbar, ScrollbarMode},
        },
        *,
    },
    moonframe_core::{List, ListScrollbar, Resolved},
};

/// Logical minimum thumb length in pixels (`14 px` visible with the `4 px`
/// default inset on each end), matching compact macOS scrollbars on long lists.
const MIN_THUMB_LENGTH: f32 = 22.0;
const THUMB_RADIUS: f32 = 3.0;
const THUMB_ACTIVE_RADIUS: f32 = 4.0;

/// Maps `ui.list`'s `scrollbar` visibility to GPUI's [`ScrollbarMode`];
/// `None` omits the scrollbar altogether.
pub(super) fn mode(visibility: ListScrollbar) -> Option<ScrollbarMode> {
    match visibility {
        ListScrollbar::Scrolling => Some(ScrollbarMode::Scrolling),
        ListScrollbar::Always => Some(ScrollbarMode::Always),
        ListScrollbar::Hover => Some(ScrollbarMode::Hover),
        ListScrollbar::Never => None,
    }
}

/// Builds the proportional vertical [`Scrollbar`] for `handle`, or `None` when
/// hidden via `scrollbar = "never"`.
fn vertical(visibility: ListScrollbar, handle: &ScrollHandle, id: ElementId) -> Option<Scrollbar> {
    let mode = mode(visibility)?;
    Some(Scrollbar::vertical(handle).id(id).mode(mode).styles(|s| {
        s.thumb(|t| t.min_length(px(MIN_THUMB_LENGTH)).radius(px(THUMB_RADIUS)))
            .thumb_hover(|t| {
                t.min_length(px(MIN_THUMB_LENGTH))
                    .radius(px(THUMB_ACTIVE_RADIUS))
            })
            .thumb_active(|t| {
                t.min_length(px(MIN_THUMB_LENGTH))
                    .radius(px(THUMB_ACTIVE_RADIUS))
            })
    }))
}

/// Wraps a `ui.list`'s scrollable body in a `.relative()` container carrying
/// its frame sizing and look, with the vertical [`Scrollbar`] as a sibling.
pub(super) fn wrap(
    scroller: impl IntoElement,
    list: &List,
    look: &Resolved,
    handle: &ScrollHandle,
    place: &Place<'_>,
    theme: &Theme,
) -> AnyElement {
    let mut wrapper = div().id(place.id()).relative().flex().flex_col();
    // A list needs a bounded height to scroll in: without one of its
    // own, it takes the space it is given.
    if list.frame.height.or(look.base.height).is_none() {
        wrapper = wrapper.flex_1().min_h_0();
    }
    let wrapper = wrapper
        .look(look, theme)
        .placed(&list.frame, &look.base, theme)
        .child(scroller);
    match vertical(list.scrollbar, handle, place.part("scrollbar").id()) {
        Some(bar) => wrapper.child(bar).into_any_element(),
        None => wrapper.into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use {super::mode, gpui_kit::component::scroll::ScrollbarMode, moonframe_core::ListScrollbar};

    #[test]
    fn maps_every_list_scrollbar_visibility() {
        assert_eq!(
            mode(ListScrollbar::Scrolling),
            Some(ScrollbarMode::Scrolling)
        );
        assert_eq!(mode(ListScrollbar::Always), Some(ScrollbarMode::Always));
        assert_eq!(mode(ListScrollbar::Hover), Some(ScrollbarMode::Hover));
        assert_eq!(mode(ListScrollbar::Never), None);
    }
}
