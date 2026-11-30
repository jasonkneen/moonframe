//! macOS's pointer, screens and drag pasteboard, and its Hot Corners.

#![allow(
    unsafe_code,
    reason = "AppKit's drag pasteboard name is an extern static, and a GPUI window's view a raw pointer"
)]

use {
    super::{Frame, Pointer, Sample, placed},
    gpui_kit::Window,
    moonframe_core::ScreenCorner,
    objc2::{MainThreadMarker, rc::Retained},
    objc2_app_kit::{NSEvent, NSPasteboard, NSPasteboardNameDrag, NSScreen, NSView, NSWindow},
    objc2_foundation::{NSPoint, NSRect, NSSize},
    raw_window_handle::RawWindowHandle,
    std::time::Instant,
};

fn frame(rect: NSRect) -> Frame {
    Frame {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    }
}

/// Moves `window` into `corner` of the visible part of the screen whose
/// frame is `screen`, shrunk to fit it if it must.
pub(super) fn move_to(window: &Window, screen: Frame, corner: ScreenCorner) {
    let (Some(main), Some(native)) = (MainThreadMarker::new(), native(window)) else {
        return;
    };
    let Some(target) = NSScreen::screens(main)
        .iter()
        .find(|found| frame(found.frame()) == screen)
    else {
        return;
    };
    let now = native.frame().size;
    let to = placed(
        frame(target.visibleFrame()),
        (now.width, now.height),
        corner,
    );
    // Smaller than its smallest only when the screen leaves no more room.
    let min = native.minSize();
    if min.width > to.width || min.height > to.height {
        native.setMinSize(NSSize::new(
            min.width.min(to.width),
            min.height.min(to.height),
        ));
    }
    native.setFrame_display(
        NSRect::new(NSPoint::new(to.x, to.y), NSSize::new(to.width, to.height)),
        true,
    );
}

/// The AppKit window of a GPUI window.
fn native(window: &Window) -> Option<Retained<NSWindow>> {
    // Window has an inherent `window_handle` of its own.
    let handle = raw_window_handle::HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: the handle holds the window's live view, read on the main
    // thread, where this runs.
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    view.window()
}

pub(super) fn sample(pointer: &mut Pointer) -> Option<Sample> {
    let main = MainThreadMarker::new()?;
    let location = NSEvent::mouseLocation();
    let pressed = NSEvent::pressedMouseButtons() & 1 == 1;
    // SAFETY: AppKit's own pasteboard name.
    let drag = NSPasteboard::pasteboardWithName(unsafe { NSPasteboardNameDrag }).changeCount();
    let screens = NSScreen::screens(main)
        .iter()
        .map(|screen| frame(screen.frame()))
        .collect();
    Some(Sample {
        pointer: (location.x, location.y),
        screens,
        pressed,
        dragging: pointer.dragging(pressed, drag),
        at: Instant::now(),
    })
}

/// The corners with a Hot Corner action (`wvous-<corner>-corner` in the
/// Dock's settings; 0 and 1 are none).
pub(super) fn hot_corners() -> Vec<ScreenCorner> {
    [
        ("tl", ScreenCorner::TopLeft),
        ("tr", ScreenCorner::TopRight),
        ("bl", ScreenCorner::BottomLeft),
        ("br", ScreenCorner::BottomRight),
    ]
    .into_iter()
    .filter(|(key, _)| {
        std::process::Command::new("/usr/bin/defaults")
            .args(["read", "com.apple.dock", &format!("wvous-{key}-corner")])
            .output()
            .ok()
            .filter(|read| read.status.success())
            .and_then(|read| {
                String::from_utf8_lossy(&read.stdout)
                    .trim()
                    .parse::<i64>()
                    .ok()
            })
            .is_some_and(|action| action > 1)
    })
    .map(|(_, corner)| corner)
    .collect()
}
