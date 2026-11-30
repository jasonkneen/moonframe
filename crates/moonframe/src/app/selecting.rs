//! `app:selection` and `app:accessibility`: what the app in front has
//! selected, and whether this app may read it (see `crate::front_selection`).

use {
    super::*,
    crate::front_selection::{self, Turn},
    moonframe_core::{AccessibilityRequest, SelectionRequest},
};

impl MoonframeApp {
    /// Reads the front app's selection for the mod `from`, off the
    /// window's thread (it waits a moment for the app to copy), and answers.
    /// One read at a time, across every window: each borrows the pasteboard.
    pub(super) fn selection_request(
        &mut self,
        from: &str,
        request: SelectionRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(turn) = Turn::take() else {
            let busy = "a selection is being read; ask again once it is answered";
            self.deliver(from, request.answer(Err(busy.to_owned())), cx);
            return;
        };
        let from = from.to_owned();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    let found = front_selection::read();
                    drop(turn);
                    found
                })
                .await;
            let answer = request.answer(found);
            let _ = this.update(cx, |app, cx| app.deliver(&from, answer, cx));
        })
        .detach();
    }

    /// Whether this app may read other apps, asking the user with `prompt`.
    pub(super) fn accessibility_request(
        &mut self,
        from: &str,
        request: AccessibilityRequest,
        cx: &mut Context<Self>,
    ) {
        let answer = request.answer(front_selection::trusted(request.prompt));
        self.deliver(from, answer, cx);
    }
}
