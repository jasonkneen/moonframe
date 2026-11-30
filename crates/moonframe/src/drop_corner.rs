//! `app:corner`'s watch: when the pointer rests in a screen's corner a
//! moment, or a drag (a file, some text) reaches it, a claimed corner
//! fires, once until the pointer leaves it. The geometry and timing are
//! here; macOS's pointer, screens and Hot Corners are read in `macos`.

#[cfg(target_os = "macos")]
mod macos;

use {
    moonframe_core::ScreenCorner,
    std::time::{Duration, Instant},
};

/// How often the pointer is looked at while a corner is claimed.
pub(crate) const POLL: Duration = Duration::from_millis(100);
/// How long the pointer rests in a corner before it fires.
const REST: Duration = Duration::from_millis(300);
/// How near a corner, in points, the pointer counts as in it.
const REACH: f64 = 4.;
/// How far in from a corner's edges its window sits, in points.
pub(crate) const MARGIN: f32 = 8.;

/// A screen's frame as macOS gives it: points, from the bottom left of the
/// primary screen, `y` going up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

impl Frame {
    /// Whether `(x, y)` is in this screen's `corner`.
    fn at(&self, corner: ScreenCorner, (x, y): (f64, f64)) -> bool {
        let (right, top) = (self.x + self.width, self.y + self.height);
        let inside =
            (self.x - 1. ..=right + 1.).contains(&x) && (self.y - 1. ..=top + 1.).contains(&y);
        let across = if corner.left() {
            x <= self.x + REACH
        } else {
            x >= right - REACH
        };
        // `y` goes up: the top is the frame's far edge.
        let down = if corner.top() {
            y >= top - REACH
        } else {
            y <= self.y + REACH
        };
        inside && across && down
    }

    /// Its center from the top left of the primary screen, `y` going down,
    /// as GPUI places displays; `primary` is the primary screen's frame.
    pub(crate) fn center_from_top(&self, primary: &Frame) -> (f64, f64) {
        let top = primary.y + primary.height;
        (self.x + self.width / 2., top - (self.y + self.height / 2.))
    }
}

/// Where a window of `size` goes in `corner` of a screen's `visible`
/// frame: [`MARGIN`] in from its edges, and no bigger than fits there, so
/// one moved from a larger screen keeps its controls on this one.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn placed(visible: Frame, (width, height): (f64, f64), corner: ScreenCorner) -> Frame {
    let margin = f64::from(MARGIN);
    let width = width.min(visible.width - 2. * margin).max(1.);
    let height = height.min(visible.height - 2. * margin).max(1.);
    // `y` goes up: the top is the visible frame's far edge.
    Frame {
        x: if corner.left() {
            visible.x + margin
        } else {
            visible.x + visible.width - width - margin
        },
        y: if corner.top() {
            visible.y + visible.height - height - margin
        } else {
            visible.y + margin
        },
        width,
        height,
    }
}

/// The pointer and the screens, at one look.
#[derive(Clone, Debug)]
pub(crate) struct Sample {
    pub(crate) pointer: (f64, f64),
    /// The primary screen first.
    pub(crate) screens: Vec<Frame>,
    /// The main button is down.
    pub(crate) pressed: bool,
    /// Something is being dragged (it wrote to the drag pasteboard since
    /// the button went down).
    pub(crate) dragging: bool,
    pub(crate) at: Instant,
}

impl Sample {
    fn screen_at(&self, corner: ScreenCorner) -> Option<Frame> {
        self.screens
            .iter()
            .find(|screen| screen.at(corner, self.pointer))
            .copied()
    }
}

/// Tells a drag from a press: a drag writes to the drag pasteboard, whose
/// count moves from what it was while the button was up.
#[derive(Default)]
pub(crate) struct Pointer {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    idle: Option<isize>,
}

impl Pointer {
    /// Whether, with the button `pressed` and the drag pasteboard at
    /// `count`, something is being dragged.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn dragging(&mut self, pressed: bool, count: isize) -> bool {
        if !pressed {
            self.idle = Some(count);
            return false;
        }
        self.idle.is_some_and(|idle| idle != count)
    }
}

/// One claimed corner's watch.
#[derive(Default)]
pub(crate) struct Watch {
    /// When the pointer came to rest in the corner, the button up.
    since: Option<Instant>,
    /// It fired since the pointer came: not again until it leaves.
    fired: bool,
}

impl Watch {
    /// The screen whose `corner` fires at this look, if it does.
    pub(crate) fn tick(&mut self, corner: ScreenCorner, sample: &Sample) -> Option<Frame> {
        let Some(screen) = sample.screen_at(corner) else {
            *self = Self::default();
            return None;
        };
        if self.fired {
            return None;
        }
        let fires = if sample.pressed {
            // A press that drags nothing (a window, a selection) waits for
            // the button to come up, and rests from then.
            self.since = None;
            sample.dragging
        } else {
            let since = *self.since.get_or_insert(sample.at);
            sample.at.duration_since(since) >= REST
        };
        self.fired = fires;
        fires.then_some(screen)
    }
}

/// The corner `auto` takes: the first, in the order a drop corner is
/// usually wanted, that neither macOS's Hot Corners (`busy`) nor `held`
/// use.
pub(crate) fn free(busy: &[ScreenCorner], held: &[ScreenCorner]) -> Option<ScreenCorner> {
    [
        ScreenCorner::BottomRight,
        ScreenCorner::BottomLeft,
        ScreenCorner::TopRight,
        ScreenCorner::TopLeft,
    ]
    .into_iter()
    .find(|corner| !busy.contains(corner) && !held.contains(corner))
}

/// The pointer, its button, a drag and the screens now; `None` where they
/// cannot be read.
pub(crate) fn sample(pointer: &mut Pointer) -> Option<Sample> {
    #[cfg(target_os = "macos")]
    return macos::sample(pointer);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pointer;
        None
    }
}

/// Moves an open `window` into `corner` of the screen `screen`, clear of
/// the menu bar and Dock, at its size or as much of it as fits there.
pub(crate) fn move_to(window: &gpui_kit::Window, screen: Frame, corner: ScreenCorner) {
    #[cfg(target_os = "macos")]
    macos::move_to(window, screen, corner);
    #[cfg(not(target_os = "macos"))]
    let _ = (window, screen, corner);
}

/// The corners macOS's Hot Corners put an action on. Asks `defaults`:
/// run it off the window's thread.
pub(crate) fn hot_corners() -> Vec<ScreenCorner> {
    #[cfg(target_os = "macos")]
    return macos::hot_corners();
    #[cfg(not(target_os = "macos"))]
    Vec::new()
}

#[cfg(test)]
mod tests;
