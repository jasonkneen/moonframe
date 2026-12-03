//! What mods ask of the machine rather than the window: staying awake
//! (`app:awake`), starting a provider again (`app:restart`), granting
//! one a host to reach (`app:allow-http`) and handing one files the user
//! picked (`app:allow-files`). Also tells them of the last launch's crash,
//! as `app.crash`.

use {
    super::*,
    moonframe_core::{AllowFiles, AllowHttp, Awake as AwakeRequest, Dock},
};

impl MoonframeApp {
    /// Whether the app was `built` with `feature`; if not, the mod `from`,
    /// which asked for something that needs it, hears so.
    pub(super) fn built_with(&mut self, from: &str, built: bool, feature: &str) -> bool {
        if !built {
            self.workspace.refuse(
                from,
                Error::new(format!(
                    "this app was built without the `{feature}` feature"
                )),
            );
        }
        built
    }

    /// Does what the mod `from` asked with `app:dock`.
    pub(super) fn dock_request(&mut self, from: &str, dock: &Dock) {
        if self.built_with(from, cfg!(feature = "dock"), "dock") {
            crate::dock::show(dock);
        }
    }

    /// Does what the mod `from` asked with `app:awake`, and says how it
    /// stands in `app.awake` once the system has answered.
    pub(super) fn awake_request(
        &mut self,
        from: &str,
        request: AwakeRequest,
        cx: &mut Context<Self>,
    ) {
        let waiting = self.awake.change(from, request);
        self.published("awake", self.awake.data(), cx);
        let Some(answer) = waiting else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { answer.wait() })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.awake.settled(result);
                app.published("awake", app.awake.data(), cx);
            });
        })
        .detach();
    }

    /// Grants a provider a host for its `http` capability, or takes it
    /// back, for the mod `from` (`app:allow-http`); it hears how that went
    /// when it asked to.
    pub(super) fn allow_http(&mut self, from: &str, request: &AllowHttp, cx: &mut Context<Self>) {
        if !self.built_with(from, cfg!(feature = "http"), "http") {
            if let Some(answer) = request.answer(Err(
                "this app was built without the `http` feature".to_owned(),
            )) {
                self.deliver(from, answer, cx);
            }
            return;
        }
        let done = self
            .hub
            .update(cx, |hub, _| hub.allow_http(from, request))
            .map_err(|problem| problem.to_string());
        match (&done, request.answer(done.clone())) {
            (_, Some(answer)) => self.deliver(from, answer, cx),
            (Err(problem), None) => self
                .workspace
                .refuse(from, Error::new(format!("`app:allow-http`: {problem}"))),
            (Ok(_), None) => {},
        }
    }

    /// Hands a provider files and folders the user picked or dropped for
    /// the mod `from` (`app:allow-files`); any other path is refused. It
    /// hears how that went when it asked to.
    pub(super) fn allow_files(&mut self, from: &str, request: &AllowFiles, cx: &mut Context<Self>) {
        if !self.built_with(from, cfg!(feature = "files"), "files") {
            if let Some(answer) = request.answer(Err(
                "this app was built without the `files` feature".to_owned(),
            )) {
                self.deliver(from, answer, cx);
            }
            return;
        }
        let picked: Result<Vec<PathBuf>, String> = request
            .paths
            .iter()
            .map(|path| {
                PathBuf::from(path)
                    .canonicalize()
                    .ok()
                    .filter(|real| crate::render::images::is_granted(from, real))
                    .ok_or_else(|| format!("the user did not pick {path} for this mod"))
            })
            .collect();
        let done = picked.and_then(|paths| {
            self.hub
                .update(cx, |hub, _| {
                    hub.allow_files(from, &request.provider, &paths)
                })
                .map(|kept| {
                    kept.into_iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect()
                })
                .map_err(|problem| problem.to_string())
        });
        match (&done, request.answer(done.clone())) {
            (_, Some(answer)) => self.deliver(from, answer, cx),
            (Err(problem), None) => self
                .workspace
                .refuse(from, Error::new(format!("`app:allow-files`: {problem}"))),
            (Ok(_), None) => {},
        }
    }

    /// Starts the provider `name` again, for the mod `from`.
    pub(super) fn restart_provider(&mut self, from: &str, name: &str, cx: &mut Context<Self>) {
        if !self.built_with(from, cfg!(feature = "restart"), "restart") {
            return;
        }
        if let Err(problem) = self.hub.update(cx, |hub, _| hub.restart(name)) {
            self.workspace
                .refuse(from, Error::new(format!("`app:restart`: {problem}")));
        }
    }
}
