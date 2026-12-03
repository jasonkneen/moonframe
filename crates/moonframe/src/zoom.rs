//! Page zoom (`app:zoom`): one scale for every window of the app, 80% to
//! 200%, kept in `settings.toml`. GPUI has no scale of its own for a
//! window, so the theme's text sizes and corners (and with them the rem,
//! which gpui-component's root sets to the text size, so every control
//! built in rems), and every length a mod gives (padding, gaps, sizes, offsets, corners,
//! shadows, text sizes) are scaled; what the app tells mods back about
//! sizes and places (measures, scroll offsets, pointer moves, pane sizes,
//! the window's size) is divided by it, so a mod thinks in the same pixels
//! at any zoom. The app's own fixed chrome keeps its pixels.

use {gpui_kit::Pixels, std::cell::Cell};

pub(crate) use moonframe_core::{MAX_ZOOM, MIN_ZOOM};

thread_local! {
    static SCALE: Cell<f32> = const { Cell::new(1.) };
}

/// The zoom, 1 for 100%.
pub(crate) fn scale() -> f32 {
    SCALE.get()
}

/// `scale` kept within 80% (25% in a live variant window, zoomed out to
/// show all of it) to 200%, or 100% if it is not a finite number.
pub(crate) fn clamp(scale: f32) -> f32 {
    let min = if crate::variants::running() {
        crate::variants::MIN_ZOOM
    } else {
        MIN_ZOOM
    };
    if scale.is_finite() {
        scale.clamp(min, MAX_ZOOM)
    } else {
        1.
    }
}

/// Sets the zoom, kept within 80% to 200%; whether it changed.
pub(crate) fn set_scale(scale: f32) -> bool {
    let scale = clamp(scale);
    SCALE.replace(scale) != scale
}

/// A length a mod gave, in the window's pixels.
pub(crate) fn px(length: f32) -> Pixels {
    gpui_kit::px(length * scale())
}

/// A length in the window's pixels, as a mod reads it.
pub(crate) fn unscaled(length: Pixels) -> f32 {
    f32::from(length) / scale()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_scale_one_way_and_back_and_the_zoom_stays_in_range() {
        assert!(!set_scale(1.));
        assert!(set_scale(1.25));
        assert_eq!(px(8.), gpui_kit::px(10.));
        assert_eq!(unscaled(gpui_kit::px(10.)), 8.);
        set_scale(5.);
        assert_eq!(scale(), MAX_ZOOM);
        set_scale(0.1);
        assert_eq!(scale(), MIN_ZOOM);
        set_scale(f32::NAN);
        assert_eq!(scale(), 1.);
    }
}
