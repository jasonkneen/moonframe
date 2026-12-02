//! `app:pick-block`: the user picks a block of the main window for a mod,
//! and the mod hears it whole (see `inspect::blocks`).

use {
    super::*,
    crate::inspect::blocks::{self, BlockPick, Hovered},
    moonframe_core::{PickBlock, PickedBlock},
    std::time::Instant,
};

/// How long a mod the user left a pick of waits to start another: a mod
/// starting one again at once would keep the window's clicks forever.
const AGAIN_AFTER: Duration = Duration::from_secs(2);

impl MoonframeApp {
    /// Starts a block pick for the mod `from`. Inspect, or a block pick
    /// another mod started, ends first.
    pub(super) fn pick_block_request(
        &mut self,
        from: &str,
        request: PickBlock,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A preview starts nothing.
        if from.starts_with(moonframe_core::DEMO) {
            return;
        }
        if let Some((ended, at)) = &self.inspector.block_left
            && ended == mod_of(from)
            && at.elapsed() < AGAIN_AFTER
        {
            self.workspace.refuse(
                from,
                Error::new(
                    "`app:pick-block`: its last pick just ended; ask again in a moment, as the user acts",
                ),
            );
            return;
        }
        self.finish_block_pick(None, cx);
        if self.inspector.picking || self.inspector.selected.is_some() {
            self.select(None, cx);
        }
        self.inspector.move_to(None);
        let main = self.main_window;
        blocks::begin(main);
        self.inspector.blocks = Some(BlockPick {
            asker: from.to_owned(),
            request,
            window: main,
            hovered: None,
            step: 0,
            at: None,
            taking: None,
        });
        // Once a frame has recorded where things are, frame what is under
        // the pointer already.
        if self.is_main(window) {
            let app = cx.entity().downgrade();
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |window, cx| {
                    let at = window.mouse_position();
                    app.update(cx, |app, cx| app.point_block(at, cx)).ok();
                });
            });
        }
        cx.notify();
    }

    /// Frames the block under `at`, as it is now: its text may have
    /// changed in place.
    pub(crate) fn point_block(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(window) = self.inspector.blocks.as_ref().map(|pick| pick.window) else {
            return;
        };
        let recorded = self.inspector.recorded();
        // A document whose blocks are not known yet looks again once they are.
        let app = cx.entity().downgrade();
        let ready = move |cx: &mut App| {
            app.update(cx, |app, cx| {
                let Some(pick) = &app.inspector.blocks else {
                    return;
                };
                let (at, taking) = (pick.at, pick.taking);
                if let Some(at) = at {
                    app.point_block(at, cx);
                }
                // Taken only where Enter or the click was.
                if taking.is_some() && taking == at {
                    app.take_block(cx);
                }
            })
            .ok();
        };
        let hovered = Hovered::at(window, &recorded.borrow(), at, cx, ready);
        let Some(pick) = self.inspector.blocks.as_mut() else {
            return;
        };
        pick.at = Some(at);
        if pick.taking.is_some_and(|taking| taking != at) {
            pick.taking = None;
        }
        let same = match (&pick.hovered, &hovered) {
            (Some(before), Some(now)) => before.same(now),
            _ => false,
        };
        if same {
            // The step stays while the block still has it.
            pick.step = pick
                .step
                .min(hovered.as_ref().map_or(1, Hovered::steps) - 1);
        } else {
            pick.step = 0;
        }
        pick.hovered = hovered;
        Hovered::show(window, pick.hovered.as_ref(), pick.step, cx);
        cx.notify();
    }

    /// Keys while picking a block: ↓ steps into the block, ↑ back out,
    /// Enter takes it, Escape leaves. Only the main window picks blocks.
    pub(crate) fn block_pick_keystroke(
        &mut self,
        keystroke: &Keystroke,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.inspector.blocks.is_none() || !self.is_main(window) {
            return false;
        }
        let modifiers = keystroke.modifiers;
        if modifiers.platform || modifiers.control || modifiers.alt {
            return false;
        }
        match keystroke.key.as_str() {
            "escape" => self.finish_block_pick(None, cx),
            "enter" => {
                if let Some(at) = self.inspector.blocks.as_ref().and_then(|pick| pick.at) {
                    self.take_block_at(at, cx);
                }
            },
            "down" | "up" => {
                let Some(pick) = self.inspector.blocks.as_mut() else {
                    return false;
                };
                if let Some(hovered) = &pick.hovered {
                    let last = hovered.steps().saturating_sub(1);
                    pick.step = if keystroke.key == "down" {
                        (pick.step + 1).min(last)
                    } else {
                        pick.step.saturating_sub(1)
                    };
                    Hovered::show(pick.window, Some(hovered), pick.step, cx);
                    cx.notify();
                }
            },
            _ => return false,
        }
        true
    }

    /// Takes the block at `at` as it is now (Enter, or a click); one in a
    /// document still being read is taken once it is, unless the pointer
    /// moves first.
    pub(crate) fn take_block_at(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.point_block(at, cx);
        self.take_block(cx);
        if let Some(pick) = self.inspector.blocks.as_mut() {
            pick.taking = Some(at);
        }
    }

    /// A scroll moved what is under the pointer: nothing waits to be taken.
    pub(crate) fn scrolled_while_picking(&mut self) {
        if let Some(pick) = self.inspector.blocks.as_mut() {
            pick.taking = None;
        }
    }

    /// Takes what is framed, or the part of it stepped to.
    fn take_block(&mut self, cx: &mut Context<Self>) {
        let picked = self.inspector.blocks.as_ref().and_then(|pick| {
            let hovered = pick.hovered.as_ref()?;
            hovered.picked(pick.step)
        });
        // A click on nothing keeps picking.
        if picked.is_some() {
            self.finish_block_pick(picked, cx);
        }
    }

    /// Ends the block pick under way, if any, and tells the mod that asked
    /// what was taken: `picked = false` when nothing was.
    pub(crate) fn finish_block_pick(
        &mut self,
        picked: Option<PickedBlock>,
        cx: &mut Context<Self>,
    ) {
        let Some(pick) = self.inspector.blocks.take() else {
            return;
        };
        blocks::end(pick.window, cx);
        // However it ended, the mod waits a moment to start another.
        self.inspector.block_left = Some((mod_of(&pick.asker).to_owned(), Instant::now()));
        let answer = pick.request.answer(picked);
        self.deliver(&pick.asker, answer, cx);
        cx.notify();
    }
}

/// The mod `from` is, or an instance of: `notes` for `notes`, `notes#2` or
/// `shell/notes#2`.
fn mod_of(from: &str) -> &str {
    let name = from.rsplit('/').next().unwrap_or(from);
    name.split('#').next().unwrap_or(name)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_mod_and_its_instances_wait_as_one() {
        for from in ["notes", "notes#2", "shell/notes#2"] {
            assert_eq!(super::mod_of(from), "notes", "{from}");
        }
    }
}
