//! Reloading Luau modules, installed packages, and providers.

use super::*;

impl MoonframeApp {
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        crate::render::images::forget();
        self.workspace.reload();
        self.forward("reload", cx);
        let before = std::mem::replace(&mut self.asked, self.workspace.chrome());
        if self.asked != before && self.asked != self.chrome {
            tracing::warn!(
                "main.luau asks for {:?}; the window keeps {:?} until the app restarts",
                self.asked,
                self.chrome
            );
            self.show_toast("The window's title bar changes when the app restarts", cx);
        }
        bind_menu_keys(self.workspace.menus(), cx);
        crate::host_menus::install(self.workspace.menus(), cx);
        self.apply_theme(cx);
        report(&self.workspace);
        self.live.reloaded(self._watcher.is_some());
        cx.notify();
    }

    /// Lays the app over `layers` (with its entries) from now on, rather
    /// than over the layers its folders give.
    #[cfg(feature = "capture")]
    pub(crate) fn keep_layers(&mut self, layers: Roots) {
        self.layers = Some(layers);
    }

    /// Lays the app over again when the installed packages change: mods
    /// and providers that stay keep running, and the new folders are
    /// watched. False if the layers are the same.
    pub(super) fn reload_packages(&mut self, cx: &mut Context<Self>) -> bool {
        let base = self.layers.clone().unwrap_or_else(|| self.folders.roots());
        let roots = self.hub.read(cx).entry_roots(base);
        if &roots == self.workspace.roots() {
            return false;
        }
        tracing::info!("packages changed: {roots}");
        crate::render::images::forget();
        self.workspace.set_roots(roots.clone());
        self.forward("packages", cx);
        self.rewatch(cx);
        bind_menu_keys(self.workspace.menus(), cx);
        crate::host_menus::install(self.workspace.menus(), cx);
        self.apply_theme(cx);
        report(&self.workspace);
        self.live.reloaded(self._watcher.is_some());
        self.reload_providers(Some(roots), cx);
        true
    }

    /// Restarts the providers whose folders changed, rebuilding wasm ones,
    /// and stops sharing the data of providers that are gone, in every
    /// window; from `roots` instead, if given.
    pub(super) fn reload_providers(&mut self, roots: Option<Roots>, cx: &mut Context<Self>) {
        let gone = self.hub.update(cx, |hub, _| hub.reload_providers(roots));
        for name in &gone {
            self.workspace.clear_host(name, None);
        }
        cx.notify();
        let me = self.id;
        cx.defer(move |cx| {
            for app in hub::every(cx) {
                app.update(cx, |app, cx| {
                    if app.id != me {
                        for name in &gone {
                            app.workspace.clear_host(name, None);
                        }
                        cx.notify();
                    }
                });
            }
        });
    }
}
