//! `app:pick-block`: the block the pointer frames, and the part of it ↓ and
//! ↑ step to. It finds what is under the pointer in what the window's nodes
//! recorded, as Inspect does: the deepest `ui.text`, or the top-level block
//! of a `ui.markdown` drawn there.

#[cfg(feature = "markdown")]
use crate::render::markdown_blocks::{self, Block};
use {
    super::{Pickable, Placed, aim},
    gpui_kit::*,
    moonframe_core::{PickBlock, PickedBlock},
};

/// A block pick under way, for the mod that asked.
pub(crate) struct BlockPick {
    pub(crate) asker: String,
    pub(crate) request: PickBlock,
    /// The window it picks in.
    pub(crate) window: WindowId,
    pub(crate) hovered: Option<Hovered>,
    /// 0 for the block whole, else the part inside it ↓ stepped to.
    pub(crate) step: usize,
    /// Where the pointer was last.
    pub(crate) at: Option<Point<Pixels>>,
    /// Enter or a click came, at this place, while the document's blocks
    /// were still being read: it takes the block there once they are,
    /// unless the pointer moves first.
    pub(crate) taking: Option<Point<Pixels>>,
}

impl BlockPick {
    /// The mod that asked for this pick, without any instance suffix.
    pub(crate) fn asker_mod(&self) -> &str {
        mod_of(&self.asker)
    }
}

/// The mod `from` is, or an instance of: `notes` for `notes`, `notes#2` or
/// `shell/notes#2`.
pub(crate) fn mod_of(from: &str) -> &str {
    let name = from.rsplit('/').next().unwrap_or(from);
    name.split('#').next().unwrap_or(name)
}

/// What the pointer frames.
pub(crate) struct Hovered {
    /// Where it is drawn, as much of it as shows.
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) corners: Corners<Pixels>,
    /// The mod that drew it.
    pub(crate) owner: String,
    path: String,
    what: What,
}

enum What {
    Text(String),
    #[cfg(feature = "markdown")]
    Markdown(Block),
}

impl Hovered {
    /// The block under `point` in what the last frame of `window`
    /// `recorded`. A document whose blocks are not known yet runs `ready`
    /// once they are, to look again.
    pub(crate) fn at(
        window: WindowId,
        recorded: &[Placed],
        point: Point<Pixels>,
        cx: &App,
        ready: impl FnOnce(&mut App) + 'static,
    ) -> Option<Self> {
        #[cfg(not(feature = "markdown"))]
        let _ = (window, cx, ready);
        let placed = aim::lineage(recorded, point)
            .into_iter()
            .find(|placed| placed.crumb.block.is_some())?;
        let owner = placed
            .crumb
            .trail()
            .iter()
            .rev()
            .find_map(|crumb| crumb.owner.clone())
            .unwrap_or_else(|| moonframe_core::SHELL.to_owned());
        let (bounds, corners, what) = match placed.crumb.block.as_ref()? {
            Pickable::Text(text) => (placed.visible, placed.corners, What::Text(text.clone())),
            #[cfg(feature = "markdown")]
            Pickable::Markdown => {
                let block = markdown_blocks::block_at(window, &placed.path, point, cx, ready)?;
                let bounds = block.bounds.intersect(&placed.visible);
                (bounds, Corners::default(), What::Markdown(block))
            },
            #[cfg(not(feature = "markdown"))]
            Pickable::Markdown => return None,
        };
        Some(Self {
            bounds,
            corners,
            owner,
            path: placed.path,
            what,
        })
    }

    /// Whether `other` frames the same block.
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.path == other.path
            && match (&self.what, &other.what) {
                #[cfg(feature = "markdown")]
                (What::Markdown(this), What::Markdown(that)) => this.same(that),
                (What::Text(_), What::Text(_)) => true,
                #[cfg(feature = "markdown")]
                _ => false,
            }
    }

    /// How many steps it has: the block whole, then each part inside it.
    pub(crate) fn steps(&self) -> usize {
        match &self.what {
            What::Text(_) => 1,
            #[cfg(feature = "markdown")]
            What::Markdown(block) => block.parts.len().max(1),
        }
    }

    /// Step `step` of it, as the mod hears it.
    pub(crate) fn picked(&self, step: usize) -> Option<PickedBlock> {
        let owner = self.owner.clone();
        #[cfg(not(feature = "markdown"))]
        let _ = step;
        match &self.what {
            What::Text(text) => Some(PickedBlock {
                kind: "text",
                level: None,
                text: text.clone(),
                markdown: None,
                owner,
            }),
            #[cfg(feature = "markdown")]
            What::Markdown(block) => {
                let part = block.parts.get(step)?;
                Some(PickedBlock {
                    kind: part.kind,
                    level: part.level,
                    text: part.text.clone(),
                    markdown: Some(part.markdown.clone()),
                    owner,
                })
            },
        }
    }

    /// Highlights step `step` of it in its document in `window` (nothing
    /// for a text, or for none).
    pub(crate) fn show(window: WindowId, hovered: Option<&Self>, step: usize, cx: &mut App) {
        #[cfg(feature = "markdown")]
        {
            let block = hovered.and_then(|hovered| match &hovered.what {
                What::Markdown(block) => Some(block),
                What::Text(_) => None,
            });
            markdown_blocks::show(window, block, step, cx);
        }
        #[cfg(not(feature = "markdown"))]
        let _ = (window, hovered, step, cx);
    }
}

/// A pick begins in `window`: its documents say where their blocks are.
pub(crate) fn begin(window: WindowId) {
    #[cfg(feature = "markdown")]
    markdown_blocks::begin(window);
    #[cfg(not(feature = "markdown"))]
    let _ = window;
}

/// The pick in `window` ends: its documents go back to how they were drawn.
pub(crate) fn end(window: WindowId, cx: &mut App) {
    #[cfg(feature = "markdown")]
    markdown_blocks::end(window, cx);
    #[cfg(not(feature = "markdown"))]
    let _ = (window, cx);
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use {
        super::{Hovered, Pickable, Placed},
        crate::inspect::Crumb,
        gpui_kit::{Bounds, Corners, TestAppContext, WindowId, point, px, size},
        std::rc::Rc,
    };

    fn placed(path: &str, block: Option<Pickable>, owner: Option<&str>, y: f32) -> Placed {
        let marker = owner.map(|owner| Crumb::module(owner, None));
        let crumb = Rc::new(Crumb {
            label: path.to_owned(),
            line: None,
            owner: None,
            path: Some(path.to_owned()),
            parent: marker,
            sends: None,
            block,
        });
        let bounds = Bounds::new(point(px(0.), px(y)), size(px(200.), px(20.)));
        Placed {
            bounds,
            visible: bounds,
            corners: Corners::default(),
            path: path.to_owned(),
            crumb,
        }
    }

    #[gpui_kit::test]
    fn the_pointer_frames_a_text_whole_with_the_mod_that_drew_it(cx: &mut TestAppContext) {
        let recorded = vec![
            placed(
                "notes/0",
                Some(Pickable::Text("Ship the acme release".into())),
                Some("notes"),
                0.,
            ),
            placed("notes/1", None, Some("notes"), 20.),
        ];
        let window = WindowId::from(1);
        cx.update(|cx| {
            let at = |y| Hovered::at(window, &recorded, point(px(10.), px(y)), cx, |_| {});
            let hovered = at(5.).unwrap();
            assert_eq!(hovered.steps(), 1);
            let picked = hovered.picked(0).unwrap();
            assert_eq!(
                (picked.kind, picked.text.as_str(), picked.owner.as_str()),
                ("text", "Ship the acme release", "notes")
            );
            assert!(at(25.).is_none(), "a node with no text to take");
        });
    }

    #[test]
    fn a_mod_and_its_instances_wait_as_one() {
        for from in ["notes", "notes#2", "shell/notes#2"] {
            assert_eq!(super::mod_of(from), "notes", "{from}");
        }
    }
}
