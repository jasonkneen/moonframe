//! `app:corner`: screen corners mods claim, watched while any is (see
//! `crate::drop_corner`), each opening its mod window at that corner when
//! it fires. One corner per mod, and one mod per corner, across the app's
//! main windows.

use {
    super::*,
    crate::drop_corner::{self, Pointer, Watch},
    moonframe_core::{CornerAt, CornerRequest, ScreenCorner, WindowPlace},
    std::{
        cell::{Cell, RefCell},
        collections::BTreeMap,
    },
};

struct Claim {
    corner: ScreenCorner,
    /// The mod whose window opens there.
    window: String,
    watch: Watch,
}

thread_local! {
    /// The claims, by the mod that holds each.
    static CLAIMS: RefCell<BTreeMap<String, Claim>> = RefCell::default();
    /// Each mod's latest request, numbered: an `auto` claim still reading
    /// Hot Corners when a later one comes (or the mod goes) is dropped.
    static ASKED: RefCell<BTreeMap<String, u64>> = RefCell::default();
    static ASKS: Cell<u64> = const { Cell::new(0) };
    /// The watch runs.
    static WATCHING: Cell<bool> = const { Cell::new(false) };
}

impl MoonframeApp {
    /// Does what the mod `from` asked with `app:corner`.
    pub(super) fn corner_request(
        &mut self,
        from: &str,
        request: CornerRequest,
        cx: &mut Context<Self>,
    ) {
        if from.starts_with(moonframe_core::DEMO) {
            return;
        }
        let asked = ask(from);
        let (at, window) = match request {
            CornerRequest::Release => {
                forget(|owner| owner == from);
                return;
            },
            CornerRequest::Claim { at, window } => (at, window),
        };
        let refuse = |app: &mut Self, problem: String| {
            app.workspace
                .refuse(from, Error::new(format!("`app:corner`: {problem}")));
        };
        if !cfg!(target_os = "macos") {
            return refuse(
                self,
                "watching a screen corner is macOS's alone, so far".into(),
            );
        }
        if self.workspace.slot(&window).is_none() {
            return refuse(self, format!("no mod named `{window}` to open there"));
        }
        let from = from.to_owned();
        match at {
            CornerAt::Corner(corner) => {
                if let Err(problem) = claim(&from, corner, window, cx) {
                    refuse(self, problem);
                }
            },
            // Hot Corners are read off the window's thread.
            CornerAt::Auto => {
                cx.spawn(async move |this, cx| {
                    let busy = cx
                        .background_spawn(async { drop_corner::hot_corners() })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        if !latest(&from, asked) {
                            return;
                        }
                        let held: Vec<ScreenCorner> = CLAIMS.with_borrow(|claims| {
                            claims
                                .iter()
                                .filter(|(owner, _)| **owner != from)
                                .map(|(_, claim)| claim.corner)
                                .collect()
                        });
                        let claimed = drop_corner::free(&busy, &held)
                            .ok_or_else(|| {
                                "every corner has a Hot Corner or another mod's window".to_owned()
                            })
                            .and_then(|corner| claim(&from, corner, window, cx));
                        if let Err(problem) = claimed {
                            app.workspace
                                .refuse(&from, Error::new(format!("`app:corner`: {problem}")));
                        }
                    });
                })
                .detach();
            },
        }
    }
}

/// Numbers a request of `owner`'s, the latest it made.
fn ask(owner: &str) -> u64 {
    let asked = ASKS.get() + 1;
    ASKS.set(asked);
    ASKED.with_borrow_mut(|latest| latest.insert(owner.to_owned(), asked));
    asked
}

/// Whether `asked` is still `owner`'s latest request: none came since,
/// and the mod did not go.
fn latest(owner: &str, asked: u64) -> bool {
    ASKED.with_borrow(|latest| latest.get(owner) == Some(&asked))
}

/// Gives `owner` the `corner` (a claim it held before is replaced), and
/// starts the watch if it is not running.
fn claim(
    owner: &str,
    corner: ScreenCorner,
    window: String,
    cx: &mut Context<MoonframeApp>,
) -> Result<(), String> {
    CLAIMS.with_borrow_mut(|claims| {
        if let Some((other, _)) = claims
            .iter()
            .find(|(other, claim)| claim.corner == corner && *other != owner)
        {
            return Err(format!("the {} corner is `{other}`'s", corner.name()));
        }
        claims.insert(owner.to_owned(), Claim {
            corner,
            window,
            watch: Watch::default(),
        });
        Ok(())
    })?;
    if !WATCHING.replace(true) {
        cx.spawn(async move |_, cx| {
            let mut pointer = Pointer::default();
            loop {
                cx.background_executor().timer(drop_corner::POLL).await;
                if !cx.update(|cx| look(&mut pointer, cx)) {
                    WATCHING.set(false);
                    break;
                }
            }
        })
        .detach();
    }
    Ok(())
}

/// Looks at the pointer once, opening the window of each corner that
/// fires; whether any corner is still claimed.
fn look(pointer: &mut Pointer, cx: &mut App) -> bool {
    let Some(sample) = drop_corner::sample(pointer) else {
        return CLAIMS.with_borrow(|claims| !claims.is_empty());
    };
    let fired: Vec<_> = CLAIMS.with_borrow_mut(|claims| {
        claims
            .values_mut()
            .filter_map(|claim| {
                let screen = claim.watch.tick(claim.corner, &sample)?;
                Some((claim.window.clone(), claim.corner, screen))
            })
            .collect()
    });
    let primary = sample.screens.first().copied();
    for (window, corner, screen) in fired {
        let (x, y) = primary.map_or((0., 0.), |primary| screen.center_from_top(&primary));
        let display = cx
            .displays()
            .into_iter()
            .find(|display| {
                let bounds = display.bounds();
                let (left, top) = (f64::from(bounds.origin.x), f64::from(bounds.origin.y));
                (left..left + f64::from(bounds.size.width)).contains(&x)
                    && (top..top + f64::from(bounds.size.height)).contains(&y)
            })
            .map(|display| moonframe_core::Display::Id(display_number(display.id())));
        let Some(app) = hub::every(cx)
            .into_iter()
            .find(|app| app.read(cx).workspace.slot(&window).is_some())
        else {
            continue;
        };
        // Open already, maybe on another screen: it comes to this corner.
        let open = app.read(cx).mod_windows.get(&window).copied();
        let moved = open.is_some_and(|handle| {
            handle
                .update(cx, |_, open, _| {
                    drop_corner::move_to(open, screen, corner);
                    if !crate::background() {
                        open.activate_window();
                    }
                })
                .is_ok()
        });
        if moved {
            continue;
        }
        let place = WindowPlace {
            display,
            fullscreen: false,
            corner: Some(corner),
        };
        app.update(cx, |app, cx| {
            app.show_mod_window(&window, Some(place), None, None, cx)
        });
    }
    CLAIMS.with_borrow(|claims| !claims.is_empty())
}

/// The mods holding a corner, or asking for one.
pub(super) fn owners() -> Vec<String> {
    let mut owners: Vec<String> = CLAIMS.with_borrow(|claims| claims.keys().cloned().collect());
    ASKED.with_borrow(|latest| owners.extend(latest.keys().cloned()));
    owners.sort();
    owners.dedup();
    owners
}

/// Gives back the corners of the owners `stale` says; the watch stops with
/// the last.
pub(super) fn forget(stale: impl Fn(&str) -> bool) {
    CLAIMS.with_borrow_mut(|claims| claims.retain(|owner, _| !stale(owner)));
    ASKED.with_borrow_mut(|latest| latest.retain(|owner, _| !stale(owner)));
}

#[cfg(test)]
mod tests {
    use super::{ask, forget, latest};

    #[test]
    fn a_later_request_or_the_mod_going_drops_one_still_pending() {
        let auto = ask("drops");
        assert!(latest("drops", auto));
        // `{ release = true }` came while Hot Corners were read.
        let release = ask("drops");
        assert!(!latest("drops", auto));
        assert!(latest("drops", release));
        let again = ask("drops");
        forget(|owner| owner == "drops");
        assert!(!latest("drops", again));
        // Another mod's requests are its own.
        let other = ask("notes");
        ask("drops");
        assert!(latest("notes", other));
    }
}
