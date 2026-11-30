//! Holding back closing and quitting for a mod (`app:guard`).
//!
//! This covers the main window's close button, `close-window`, and `quit`
//! with its menu item and key. The system quitting the app itself (logging
//! out, Quit in the Dock) goes around it: GPUI gives no way to refuse that.

use {
    super::*,
    moonframe_core::{Guard, with_fields},
    std::time::Instant,
};

/// What a guard holds back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Closing {
    Window,
    Quit,
    /// Quitting to start again (`relaunch`): a guard hears it as `quit`.
    Relaunch,
}

impl Closing {
    fn name(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::Quit | Self::Relaunch => "quit",
        }
    }
}

/// The mod holding closing back, and the attempt it is dealing with.
pub(crate) struct CloseGuard {
    owner: String,
    reply: Data,
    timeout: Duration,
    /// The attempt waiting, and when the first was made.
    waiting: Option<(Closing, Instant)>,
}

/// Quits, unless a mod in one of the main windows holds it back.
pub(crate) fn quit(cx: &mut App) {
    leave(Closing::Quit, cx);
}

/// Quits and starts the app again, unless a mod holds it back as it holds
/// quitting; if the next one cannot be arranged, the app stays.
pub(crate) fn relaunch(cx: &mut App) {
    leave(Closing::Relaunch, cx);
}

/// What a guard holds back once `closing` is asked while `waiting` is: an
/// already-pending quit is not downgraded to closing the window, nor a
/// relaunch to a plain quit.
fn waiting_for(waiting: Option<Closing>, closing: Closing) -> Closing {
    match (waiting, closing) {
        (Some(Closing::Relaunch), _) | (_, Closing::Relaunch) => Closing::Relaunch,
        (Some(Closing::Quit), _) => Closing::Quit,
        _ => closing,
    }
}

fn leave(closing: Closing, cx: &mut App) {
    // The first window holding it back holds it; any may have had a
    // relaunch waiting, which a quit now carries on.
    let mut go = Some(closing);
    for app in hub::every(cx) {
        match app.update(cx, |app, cx| app.hold(closing, cx)) {
            None => {
                go = None;
                break;
            },
            Some(after) => go = go.map(|going| waiting_for(Some(going), after)),
        }
    }
    if let Some(closing) = go {
        if closing == Closing::Relaunch
            && let Err(problem) = moonframe_packages::relaunch::after_exit()
        {
            tracing::error!("cannot start the app again: {problem}");
            return;
        }
        cx.quit();
    } else if panel::on() {
        // Quit came from the item's menu with the panel hidden: the mod
        // answers in it, so it shows.
        panel::show();
    }
}

impl MoonframeApp {
    /// Lets the main window's close button ask.
    pub(super) fn watch_closing(window: &mut Window, cx: &mut Context<Self>) {
        let app = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            // A panel hides, held or not: it never closes, so the app stays.
            if panel::is(window) {
                panel::hide();
                return false;
            }
            !app.update(cx, |app, cx| app.held(Closing::Window, cx))
                .unwrap_or(false)
        });
    }

    /// Whether a mod holds `closing` back; it has been told. An attempt
    /// past the guard's timeout goes through, and ends the guard.
    pub(crate) fn held(&mut self, closing: Closing, cx: &mut Context<Self>) -> bool {
        self.hold(closing, cx).is_none()
    }

    /// [`Self::held`], with what to do when it goes ahead: `closing`, or
    /// what was waiting already when that outranks it (a relaunch that
    /// waited past the guard's timeout still relaunches).
    fn hold(&mut self, closing: Closing, cx: &mut Context<Self>) -> Option<Closing> {
        let Some(guard) = &mut self.close_guard else {
            return Some(closing);
        };
        let first = guard.waiting.map_or_else(Instant::now, |(_, first)| first);
        if first.elapsed() > guard.timeout {
            tracing::warn!("{} did not release in time; closing", guard.owner);
            let waiting = guard.waiting.map(|(waiting, _)| waiting);
            self.close_guard = None;
            return Some(waiting_for(waiting, closing));
        }
        let effective = waiting_for(guard.waiting.map(|(waiting, _)| waiting), closing);
        guard.waiting = Some((effective, first));
        let (owner, reply) = (guard.owner.clone(), guard.reply.clone());
        let msg = with_fields(
            &reply,
            [("closing".to_owned(), Data::from(effective.name()))].into(),
        );
        self.workspace.send("app:guard", &owner, msg);
        self.flush("app", cx);
        None
    }

    /// Releases close-guard and keep-awake holds whose owning mod or mounted
    /// instance has been unmounted or removed.
    pub(super) fn sweep_holds(&mut self, cx: &mut Context<Self>) {
        if self
            .close_guard
            .as_ref()
            .is_some_and(|guard| self.workspace.slot(&guard.owner).is_none())
        {
            self.close_guard = None;
        }
        let stale_awake: Vec<String> = self
            .awake
            .owners()
            .into_iter()
            .filter(|owner| self.workspace.slot(owner).is_none())
            .collect();
        for owner in stale_awake {
            self.awake_request(&owner, moonframe_core::Awake::Release, cx);
        }
    }

    /// Does what the mod `from` asked with `app:guard`. A preview asks
    /// nothing, and only the mod holding can let go.
    pub(super) fn guard_request(
        &mut self,
        from: &str,
        request: Guard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if from.starts_with(moonframe_core::DEMO)
            || !self.built_with(from, cfg!(feature = "guard"), "guard")
        {
            return;
        }
        if let Some(guard) = &self.close_guard
            && guard.owner != from
        {
            self.workspace.refuse(
                from,
                Error::new(format!("`app:guard`: {} is holding", guard.owner)),
            );
            return;
        }
        match request {
            Guard::Hold { reply, timeout } => {
                // Preserve an active close/quit wait so re-sending Hold cannot
                // reset the anti-trap timeout indefinitely.
                let waiting = self
                    .close_guard
                    .as_ref()
                    .filter(|guard| guard.owner == from)
                    .and_then(|guard| guard.waiting);
                self.close_guard = Some(CloseGuard {
                    owner: from.to_owned(),
                    reply,
                    timeout,
                    waiting,
                });
            },
            Guard::Stop => self.close_guard = None,
            Guard::Release => match self.close_guard.take().and_then(|guard| guard.waiting) {
                Some((Closing::Window, _)) => window.remove_window(),
                // Unless a mod in another window holds it back too.
                Some((Closing::Quit, _)) => cx.defer(quit),
                Some((Closing::Relaunch, _)) => cx.defer(relaunch),
                None => {},
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Closing, waiting_for};

    #[test]
    fn a_pending_relaunch_or_quit_is_never_downgraded() {
        use Closing::{Quit, Relaunch, Window};
        assert_eq!(waiting_for(None, Window), Window);
        assert_eq!(waiting_for(Some(Window), Quit), Quit);
        assert_eq!(waiting_for(Some(Quit), Window), Quit);
        assert_eq!(waiting_for(Some(Quit), Relaunch), Relaunch);
        // Asked again as a quit, or its window closed, it still relaunches.
        assert_eq!(waiting_for(Some(Relaunch), Quit), Relaunch);
        assert_eq!(waiting_for(Some(Relaunch), Window), Relaunch);
        // A guard hears a relaunch as the quit it is.
        assert_eq!(Relaunch.name(), "quit");
    }
}
