//! `app:zoom`: the page zoom, one for every window, kept in `settings.toml`
//! and shared as `app.zoom` (see `crate::zoom`).

use {
    super::*,
    crate::zoom::{MAX_ZOOM, MIN_ZOOM},
};

impl MoonframeApp {
    /// The zoom saved last time, if any: the windows open at it.
    pub(super) fn load_zoom(&mut self) {
        if let Some(scale) = self.saved_zoom() {
            crate::zoom::set_scale(scale);
        }
        self.workspace.set_zoom(crate::zoom::scale());
    }

    /// Takes up a zoom `settings.toml` now says.
    pub(super) fn reload_zoom(&mut self, cx: &mut Context<Self>) {
        if let Some(scale) = self.saved_zoom() {
            self.apply_zoom(scale, cx);
        }
    }

    fn saved_zoom(&self) -> Option<f32> {
        let scale = self
            .folders
            .settings()
            .iter()
            .find_map(|path| settings::number(path, settings::ZOOM))? as f32;
        if (MIN_ZOOM..=MAX_ZOOM).contains(&scale) {
            Some(scale)
        } else {
            tracing::warn!("zoom {scale} is not within 0.8 to 2; left as it is");
            None
        }
    }

    /// Zooms every window to `scale`, and saves it.
    pub(super) fn set_zoom(&mut self, scale: f32, cx: &mut Context<Self>) {
        if !self.apply_zoom(scale, cx) {
            return;
        }
        let saved = (f64::from(scale) * 100.).round() / 100.;
        if let Some(path) = &self.settings
            && let Err(problem) = settings::save_number(path, settings::ZOOM, saved)
        {
            tracing::warn!("cannot save the zoom: {problem}");
        }
    }

    /// Zooms every window to `scale`; whether it changed.
    fn apply_zoom(&mut self, scale: f32, cx: &mut Context<Self>) -> bool {
        if !crate::zoom::set_scale(scale) {
            return false;
        }
        let scale = crate::zoom::scale();
        // The theme's text sizes and corners are scaled with it.
        self.apply_theme(cx);
        self.workspace.set_zoom(scale);
        // This one is being updated: read only the others.
        let this = cx.entity_id();
        for app in hub::every(cx) {
            if app.entity_id() != this {
                app.update(cx, |app, cx| {
                    app.workspace.set_zoom(scale);
                    cx.notify();
                });
            }
        }
        cx.refresh_windows();
        cx.notify();
        true
    }
}
