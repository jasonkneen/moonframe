//! The timeline's colors, from the app's theme: rows on the background,
//! headers on the card color, the selection in the accent, the playhead in
//! the warning color, and each kind of track its own hue.

use {
    crate::model::TrackKind,
    gpui_kit::{component::ActiveTheme as _, *},
};

#[derive(Clone, Copy)]
pub struct Palette {
    pub background: Hsla,
    pub header: Hsla,
    pub stripe: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub quiet: Hsla,
    pub accent: Hsla,
    pub playhead: Hsla,
    pub danger: Hsla,
    pub dark: bool,
}

impl Palette {
    pub fn of(cx: &App) -> Self {
        let theme = cx.theme();
        let dark = theme.is_dark();
        Self {
            background: theme.background,
            header: theme.sidebar,
            stripe: theme.foreground.opacity(if dark {
                0.025
            } else {
                0.03
            }),
            border: theme.border,
            text: theme.foreground,
            quiet: theme.muted_foreground,
            accent: theme.primary,
            playhead: theme.warning,
            danger: theme.danger,
            dark,
        }
    }

    /// A clip's hue by its track's kind.
    fn hue(kind: TrackKind) -> f32 {
        match kind {
            TrackKind::Video => 228.0,
            TrackKind::Audio => 160.0,
            TrackKind::Title => 275.0,
            TrackKind::Caption => 40.0,
        }
    }

    /// A clip's fill, outline and the color of what is drawn in it.
    pub fn clip(&self, kind: TrackKind, muted: bool) -> (Hsla, Hsla, Hsla) {
        let hue = Self::hue(kind) / 360.0;
        let (sat, fill_l, line_l, ink_l) = if self.dark {
            (0.55, 0.26, 0.55, 0.70)
        } else {
            (0.60, 0.86, 0.50, 0.42)
        };
        let fade = if muted {
            0.45
        } else {
            1.0
        };
        (
            hsla(hue, sat, fill_l, fade),
            hsla(hue, sat, line_l, fade),
            hsla(hue, sat, ink_l, fade),
        )
    }
}
