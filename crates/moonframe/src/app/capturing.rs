//! `app:capture`: the area the user picks, kept in the image cache, and its
//! text when asked, back to the mod that asked (see `crate::screen_capture`).

use {
    super::*,
    crate::screen_capture::{self, Turn},
    moonframe_core::Capture,
};

impl MoonframeApp {
    /// Puts up the crosshair for the mod `from`, off the window's thread,
    /// and answers it once the user is done. One capture at a time.
    pub(super) fn capture_request(&mut self, from: &str, request: Capture, cx: &mut Context<Self>) {
        let Some(turn) = Turn::take() else {
            self.workspace.refuse(
                from,
                Error::new("`app:capture`: a capture is under way; ask again once it is done"),
            );
            return;
        };
        let folder = paths::images().join("captures");
        let (from, text) = (from.to_owned(), request.text);
        cx.spawn(async move |this, cx| {
            let captured = cx
                .background_spawn(async move {
                    let captured = screen_capture::capture(&folder, text);
                    drop(turn);
                    captured
                })
                .await;
            let answer = request.answer(captured);
            let _ = this.update(cx, |app, cx| app.deliver(&from, answer, cx));
        })
        .detach();
    }
}
