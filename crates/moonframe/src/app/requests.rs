//! A mod's `app:` requests: each one carried out, or refused back to the
//! mod.

use super::*;

impl MoonframeApp {
    fn play(&mut self, from: &str, sound: &Sound) {
        let file = match sound {
            Sound::Chime => None,
            Sound::File(src) => {
                let Some(file) = self.mod_file(from, src, crate::alerts::MAX_SOUND_BYTES) else {
                    self.workspace.refuse(
                        from,
                        Error::new(format!(
                            "`app:sound`: no sound file `{src}` of at most 2 MiB in the app's folders"
                        )),
                    );
                    return;
                };
                Some(file)
            },
        };
        if let Err(problem) = self.alerts.play(file.as_deref()) {
            tracing::warn!("{from}: {problem}");
        }
    }

    /// Does one thing the mod `from` asked of the app.
    pub(super) fn request(
        &mut self,
        from: &str,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            Request::Command(Command::Inspect) => self.inspect_for(from, cx),
            Request::Command(Command::Reload) => {
                // At most one a second, however mods ask.
                let now = std::time::Instant::now();
                if self
                    .requested_reload
                    .is_some_and(|at| now.duration_since(at) < Duration::from_secs(1))
                {
                    tracing::warn!(
                        "{from}: reloads asked for less than a second apart are ignored"
                    );
                    return;
                }
                self.requested_reload = Some(now);
                self.reload(cx);
            },
            Request::Command(command) => self.run(command, window, cx),
            Request::Appearance(appearance) => self.set_appearance(appearance, cx),
            Request::Sound(sound) => self.play(from, &sound),
            Request::Icon(icon) => self.show_icon(from, &icon),
            Request::Pick(pick) => self.pick(from, pick, cx),
            Request::PickBlock(request) => self.pick_block_request(from, request, window, cx),
            Request::Edit(edit) => {
                if let Err(problem) = self.inputs.edit(from, &edit, window, cx) {
                    self.workspace
                        .refuse(from, Error::new(format!("`app:edit`: {problem}")));
                }
            },
            Request::Window(request) => self.window_request(from, request, cx),
            Request::Guard(request) => self.guard_request(from, request, window, cx),
            Request::Awake(request) => self.awake_request(from, request, cx),
            Request::Dock(dock) => self.dock_request(from, &dock),
            Request::Restart(name) => self.restart_provider(from, &name, cx),
            Request::AllowHttp(request) => self.allow_http(from, &request, cx),
            Request::AllowFiles(request) => self.allow_files(from, &request, cx),
            Request::Devtools(request) => self.devtools_request(from, request, cx),
            Request::Share(request) => self.share_request(from, request, window, cx),
            Request::Selection(request) => self.selection_request(from, request, cx),
            Request::Accessibility(request) => self.accessibility_request(from, request, cx),
            Request::Capture(request) => self.capture_request(from, request, cx),
            Request::Corner(request) => self.corner_request(from, request, cx),
            Request::StatusItem(request) => self.status_item_request(from, request, cx),
            Request::Hotkey(request) => self.hotkey_request(from, request, cx),
            Request::Pdf(request) => self.pdf_request(from, request, cx),
            Request::Text(request) => self.text_request(from, request, cx),
            Request::Zoom(scale) => self.set_zoom(from, scale, cx),
            Request::Variants(asked) => {
                let own = self.folders.own();
                if let Err(problem) = crate::variants::try_from_window(
                    from,
                    &asked.dir,
                    &asked.variant,
                    own.as_deref(),
                ) {
                    self.workspace
                        .refuse(from, Error::new(format!("`app:variants`: {problem}")));
                }
            },
            Request::Open(url) => {
                if self.alerts.may_open() {
                    cx.open_url(&url);
                } else {
                    tracing::warn!("{from}: `app:open` asked too often; {url} not opened");
                }
            },
            Request::Notify(notification) => self.notify_request(from, notification, cx),
            Request::AskToNotify => self.ask_to_notify(from),
            Request::Theme { light, dark } => {
                if let Err(problem) = self.set_themes(light.as_deref(), dark.as_deref(), cx) {
                    self.workspace
                        .refuse(from, Error::new(format!("`app:theme`: {problem}")));
                }
            },
        }
    }
}
