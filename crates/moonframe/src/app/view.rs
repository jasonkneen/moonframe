//! Drawing the main window.

use {
    super::{toasts::toast, *},
    crate::render::cached::{Kept, Source},
    std::rc::Rc,
};

impl Render for MoonframeApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "capture")]
        crate::capture::schedule(window, cx);
        #[cfg(feature = "profiler")]
        crate::frame_log::schedule(window, cx);
        let started = std::time::Instant::now();
        let gallery_open = self.gallery.is_some_and(|gallery| {
            cx.windows()
                .iter()
                .any(|window| window.window_id() == gallery.window_id())
        });
        if !gallery_open {
            self.workspace.show_demos(false);
        }
        self.cached.prepare(cx);
        // A mod's window it picked in that has closed hands it back.
        if let Some(id) = self.inspector.window
            && !cx.windows().iter().any(|window| window.window_id() == id)
        {
            self.inspector.move_to(None);
        }
        let sink = self
            .inspector
            .in_window(None)
            .then(|| self.inspector.sink())
            .flatten();
        let inspecting = sink.is_some();
        let layers = self.views.layers().clone();
        layers.begin();
        // Drawn as a cached view, everything in it is drawn again with it.
        self.cached
            .begin(window.viewport_size(), inspecting || layers.replayed());
        self.inputs.begin_frame();
        let docked = self.devtools_docked();
        let last_keyed = self.motion.begin_frame();
        #[cfg(feature = "terminal")]
        self.terminals.begin_frame();
        let window_id = window.window_handle().window_id();
        if crate::render::sync_lists(&mut self.workspace, &mut self.motion, Some(window_id))
            && self.workspace.has_outgoing()
        {
            let this = cx.entity().downgrade();
            cx.defer(move |cx| {
                this.update(cx, |this, cx| this.flush("list", cx)).ok();
            });
        }
        let mut painter = Painter::new(
            &self.workspace,
            &mut self.motion,
            #[cfg(feature = "terminal")]
            &mut self.terminals,
            &self.inputs,
            sink,
            cx.theme(),
        )
        .with_browsers(&mut self.browsers)
        .with_views(&mut self.views)
        .layering()
        .with_keyed(&last_keyed)
        .with_cached(&mut self.cached)
        .in_window(window.window_handle().window_id());
        let body = painter.shell(cx);
        let tools = docked.then(|| painter.window(moonframe_core::DEVTOOLS, cx));
        let mut frame = painter.finish();
        self.cached.finish();
        let body = self.with_dock(body, tools, cx);
        let animating = frame.animating;
        if animating {
            window.request_animation_frame();
        }
        let live_again = std::mem::take(&mut frame.live_again);
        if !live_again.is_empty() {
            window.on_next_frame(move |_, cx| {
                for view in live_again {
                    cx.notify(view);
                }
            });
        }
        // Building the element tree from the views; GPUI lays it out and
        // paints it after. Slow frames are worth seeing in the log; fast
        // ones while animating would flood even `debug`.
        let built = started.elapsed();
        if built >= moonframe_core::perf::SLOW || !animating {
            moonframe_core::perf!(built, "frame: built in {built:.1?}");
        }
        // Closed windows' layers go: their ids are not reused while open.
        let open: Vec<WindowId> = cx
            .windows()
            .iter()
            .map(AnyWindowHandle::window_id)
            .collect();
        self.key_layers.retain(|id, _| open.contains(id));
        crate::render::dividers_closed(&open, window.window_handle().window_id());
        self.focus_keys.retain(|id, _| open.contains(id));
        crate::render::focus_keys_closed(&open);
        crate::render::list_sync_closed(&open);
        self.after_frame(frame, window, cx);
        // A terminal that just appeared (a new tab, or one selected) takes
        // the keyboard, once it is drawn.
        #[cfg(feature = "terminal")]
        if let Some(focus) = self.terminals.end_frame() {
            window.defer(cx, move |window, cx| focus.focus(window, cx));
        }
        // What shells reported, then those that exited (a tab closes), once
        // drawn, each to the mod that asked.
        #[cfg(feature = "terminal")]
        let mut messages = self.terminals.take_shell_events();
        #[cfg(feature = "terminal")]
        messages.extend(self.terminals.take_exits());
        #[cfg(feature = "terminal")]
        if !messages.is_empty() {
            cx.defer_in(window, move |app, _, cx| {
                for (owner, msg) in messages {
                    app.deliver(&owner, msg, cx);
                }
            });
        }
        // The panels follow the project of the terminal last typed in.
        #[cfg(feature = "terminal")]
        if let Some(folder) = self.terminals.focused_folder(window) {
            self.project.follow(folder);
        }
        let problems = self.problems_layer(cx);
        let layers = if self.inspector.in_window(None) {
            self.inspector_layers(window.viewport_size(), cx)
        } else {
            self.inspector_catcher(None, cx).into_iter().collect()
        };
        let toast = self.toast.as_ref().map(|(id, message)| {
            let notice = self
                .toast_notice
                .as_ref()
                .is_some_and(|(shown, ..)| shown == id);
            toast(message.clone(), notice, cx)
        });
        let theme = cx.theme();
        // Its keys and actions are the window's view's (`MainWindow`), which
        // the host views drawn over it are inside too.
        div()
            .id("moonframe-app")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .text_size(theme.font_size)
            .relative()
            // The shell takes what the branch bar leaves.
            .child(div().flex_1().min_h_0().child(body))
            .children(crate::branch_bar::label().map(crate::branch_bar::render))
            .children(problems)
            .children(layers)
            .children(toast)
            .child(crate::browser::presenter(self.browsers.pages()))
            .child(crate::video::sweep())
    }
}

impl MoonframeApp {
    /// A kept view again, for GPUI drawing it without a frame having asked.
    pub(crate) fn redraw_kept(
        &mut self,
        source: &Source,
        size: Option<Size<Pixels>>,
        kept: &Rc<Kept>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Painter::new(
            &self.workspace,
            &mut self.motion,
            #[cfg(feature = "terminal")]
            &mut self.terminals,
            &self.inputs,
            None,
            cx.theme(),
        )
        .kept_in(window.window_handle().window_id())
        .redraw(source, size, kept, cx)
    }
}

#[cfg(all(test, unix, feature = "markdown"))]
impl MoonframeApp {
    /// Whether the frame drawn last replayed what stood still in it.
    pub(crate) fn replayed_last_frame(&self) -> bool {
        self.cached.replayed()
    }
}
