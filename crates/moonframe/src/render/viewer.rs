//! A `ui.image` with `zoom`, `overlay` or `measure`: the picture placed
//! by its own size in a box that clips it, things drawn over the picture
//! wherever it lands, and its size told to the mod. The box's size comes
//! from the last frame, so the first frame of a new box shows it fitted.

use {
    super::{
        Cx, Painter, Place,
        elements::with_extras,
        pointer::Sender,
        styling::{LookExt as _, StyleExt as _},
    },
    gpui_kit::{component::ActiveTheme, *},
    moonframe_core::{Data, Direction, Fit, Image, Part, with_fields},
    std::{cell::RefCell, collections::HashMap, path::Path},
};

thread_local! {
    /// Each viewer's box as last laid out, by its window and place: a mod
    /// shown in two windows has a viewer in each, of different sizes.
    static BOXES: RefCell<HashMap<String, Size<Pixels>>> = RefCell::new(HashMap::new());
    /// What each viewer last told its mod, so it is told only of changes.
    static TOLD: RefCell<HashMap<String, Announcement>> = RefCell::new(HashMap::new());
    /// Frames each window has drawn, and the frame each viewer was last
    /// drawn in: one missing from the frame before is a new viewer, whose
    /// mod has been told nothing yet.
    static FRAMES: RefCell<HashMap<WindowId, u64>> = RefCell::new(HashMap::new());
    static SEEN: RefCell<HashMap<String, u64>> = RefCell::new(HashMap::new());
}

struct Announcement {
    reading: [u32; 5],
    msg: Data,
    to: Option<String>,
}

/// Counts a frame of `window`, returning its number.
pub(super) fn begin_frame(window: WindowId) -> u64 {
    FRAMES.with_borrow_mut(|frames| {
        let frame = frames.entry(window).or_insert(0);
        *frame += 1;
        *frame
    })
}

/// Starts `window`'s frame count over: a window opened anew under an id
/// one had before (headless renders, one app after another), so what it
/// draws counts as drawn anew and is measured again.
#[cfg(feature = "capture")]
pub(crate) fn forget_window(window: WindowId) {
    FRAMES.with_borrow_mut(|frames| frames.remove(&window));
}

/// The number of the last frame `window` drew.
pub(super) fn frame(window: WindowId) -> u64 {
    FRAMES.with_borrow(|frames| frames.get(&window).copied().unwrap_or_default())
}

/// Whether `image` needs the viewer rather than a plain picture.
pub(super) fn wanted(image: &Image) -> bool {
    image.zoom.is_some() || image.measure.is_some() || !image.overlay.is_empty()
}

pub(super) fn draw<'w>(
    image: &'w Image,
    path: &Path,
    painter: &mut Painter<'w, '_>,
    place: &Place<'w>,
    cx: Cx,
) -> AnyElement {
    let look = painter.look(Part::Image, &image.look, false, place);
    let theme = cx.theme();
    let natural = super::images::natural(path);
    let key = format!("{:?}/{}", painter.window, place.path);
    // Drawn again after a gap (removed, then mounted anew): its mod's
    // state starts over, so it must be told the picture's size again.
    let frame = painter.frame;
    let last = SEEN.with_borrow_mut(|seen| seen.insert(key.clone(), frame));
    if !super::stack_measure::drawn_just_before(last, frame) {
        TOLD.with_borrow_mut(|told| told.remove(&key));
    }
    if image.measure.is_none() {
        TOLD.with_borrow_mut(|told| told.remove(&key));
    }
    let laid = BOXES.with_borrow(|boxes| boxes.get(&key).copied());
    let mut element = div()
        .id(place.id())
        .relative()
        .overflow_hidden()
        .flex_shrink_0()
        .look(&look, theme)
        .edges(look.base.border, &look.base, theme);
    element = match image.width {
        Some(width) => element.w(crate::zoom::px(width)),
        None => element.w_full(),
    };
    element = match image.height {
        Some(height) => element.h(crate::zoom::px(height)),
        None => element.h_full(),
    };
    element = element.child(measure(image, natural, key, place, cx));
    let shown = match (natural, laid) {
        (Some(natural), Some(laid)) => Some(rect(image, natural, laid)),
        _ => None,
    };
    let Some(shown) = shown else {
        // Not laid out yet, or not a picture: fitted, as a plain image.
        let element = element.child(
            img(path.to_owned())
                .object_fit(ObjectFit::Contain)
                .size_full(),
        );
        return with_extras(element, &image.extras, painter, place, cx).into_any_element();
    };
    let picture = img(path.to_owned())
        .object_fit(ObjectFit::Fill)
        .absolute()
        .left(shown.origin.x)
        .top(shown.origin.y)
        .w(shown.size.width)
        .h(shown.size.height);
    let overlay = (!image.overlay.is_empty()).then(|| {
        let children = painter.children(
            &image.overlay,
            &place.part("overlay"),
            Direction::Column,
            cx,
        );
        div()
            .absolute()
            .left(shown.origin.x)
            .top(shown.origin.y)
            .w(shown.size.width)
            .h(shown.size.height)
            .flex()
            .flex_col()
            .children(children)
    });
    let element = element.child(picture).children(overlay);
    with_extras(element, &image.extras, painter, place, cx).into_any_element()
}

/// The zoom at which the picture fits a box, as `fit` fits it: of the
/// mod's pixels, whatever the page zoom.
fn fitting(fit: Fit, natural: (f32, f32), laid: Size<Pixels>) -> f32 {
    let across = crate::zoom::unscaled(laid.width) / natural.0;
    let down = crate::zoom::unscaled(laid.height) / natural.1;
    match fit {
        Fit::Cover => across.max(down),
        Fit::ScaleDown => across.min(down).min(1.0),
        Fit::None => 1.0,
        Fit::Contain | Fit::Fill => across.min(down),
    }
}

/// Where the picture goes in its box, in pixels from the box's corner.
fn rect(image: &Image, natural: (f32, f32), laid: Size<Pixels>) -> Bounds<Pixels> {
    // Unzoomed, `fill` stretches it over the whole box, each way apart.
    if image.zoom.is_none() && image.fit == Fit::Fill {
        return Bounds::new(point(px(0.), px(0.)), laid);
    }
    let scale = image
        .zoom
        .unwrap_or_else(|| fitting(image.fit, natural, laid));
    let (width, height) = (natural.0 * scale, natural.1 * scale);
    let [x, y] = match image.zoom {
        Some(_) => image.center.unwrap_or([0.5, 0.5]),
        None => [0.5, 0.5],
    };
    let left = crate::zoom::unscaled(laid.width) / 2.0 - x * width;
    let top = crate::zoom::unscaled(laid.height) / 2.0 - y * height;
    Bounds::new(
        point(crate::zoom::px(left), crate::zoom::px(top)),
        size(crate::zoom::px(width), crate::zoom::px(height)),
    )
}

/// A canvas over the box that keeps its size, draws again when it
/// changes, and tells `measure` the picture's size and fitting zoom.
fn measure(
    image: &Image,
    natural: Option<(f32, f32)>,
    key: String,
    place: &Place<'_>,
    cx: Cx,
) -> impl IntoElement {
    let fit = image.fit;
    let told = image.measure.clone().map(|msg| {
        let sender = Sender {
            app: cx.entity().downgrade(),
            owner: place.owner.to_owned(),
            to: image.to.clone(),
        };
        (msg, sender)
    });
    canvas(
        move |bounds, window, cx| {
            let laid = bounds.size;
            let changed =
                BOXES.with_borrow_mut(|boxes| boxes.insert(key.clone(), laid) != Some(laid));
            if changed {
                window.refresh();
            }
            let (Some((msg, sender)), Some(natural)) = (told, natural) else {
                return;
            };
            let zoom = fitting(fit, natural, laid);
            // Whole pixels, and the zoom to a ten-thousandth, decide a change.
            let reading = [
                natural.0 as u32,
                natural.1 as u32,
                crate::zoom::unscaled(laid.width).round() as u32,
                crate::zoom::unscaled(laid.height).round() as u32,
                (zoom * 10_000.0).round() as u32,
            ];
            let changed = TOLD.with_borrow_mut(|told| {
                if told.get(&key).is_some_and(|previous| {
                    previous.reading == reading && previous.msg == msg && previous.to == sender.to
                }) {
                    false
                } else {
                    told.insert(key, Announcement {
                        reading,
                        msg: msg.clone(),
                        to: sender.to.clone(),
                    });
                    true
                }
            });
            if !changed {
                return;
            }
            let fields = [
                ("width", natural.0),
                ("height", natural.1),
                ("box_width", crate::zoom::unscaled(laid.width)),
                ("box_height", crate::zoom::unscaled(laid.height)),
                ("fit", zoom),
            ]
            .into_iter()
            .map(|(name, value)| {
                let value = (f64::from(value) * 10_000.0).round() / 10_000.0;
                (name.to_owned(), Data::Number(value))
            })
            .collect();
            let msg = with_fields(&msg, fields);
            window.defer(cx, move |window, cx| sender.send(msg, window, cx));
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_full()
}
