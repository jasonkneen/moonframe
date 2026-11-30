use {super::*, moonframe_core::ScreenCorner::*};

const SCREEN: Frame = Frame {
    x: 0.,
    y: 0.,
    width: 1440.,
    height: 900.,
};
/// A second screen to the right, lower.
const RIGHT: Frame = Frame {
    x: 1440.,
    y: -180.,
    width: 1920.,
    height: 1080.,
};

fn look(pointer: (f64, f64), pressed: bool, dragging: bool, at: Instant) -> Sample {
    Sample {
        pointer,
        screens: vec![SCREEN, RIGHT],
        pressed,
        dragging,
        at,
    }
}

#[test]
fn each_corner_is_where_macos_puts_it() {
    assert!(SCREEN.at(BottomRight, (1439., 0.)));
    assert!(SCREEN.at(BottomLeft, (0., 2.)));
    assert!(SCREEN.at(TopLeft, (1., 899.)));
    assert!(SCREEN.at(TopRight, (1437., 900.)));
    assert!(!SCREEN.at(BottomRight, (1400., 0.)));
    assert!(!SCREEN.at(TopRight, (1439., 0.)));
    // On the other screen, not this one.
    assert!(!SCREEN.at(BottomRight, (3359., -180.)));
    assert!(RIGHT.at(BottomRight, (3359., -180.)));
}

#[test]
fn resting_a_moment_fires_once_until_the_pointer_leaves() {
    let start = Instant::now();
    let later = |ms| start + Duration::from_millis(ms);
    let mut watch = Watch::default();
    assert_eq!(
        watch.tick(BottomRight, &look((1439., 0.), false, false, start)),
        None
    );
    assert_eq!(
        watch.tick(BottomRight, &look((1439., 1.), false, false, later(200))),
        None
    );
    assert_eq!(
        watch.tick(BottomRight, &look((1439., 1.), false, false, later(300))),
        Some(SCREEN)
    );
    assert_eq!(
        watch.tick(BottomRight, &look((1439., 1.), false, false, later(900))),
        None
    );
    // Away and back: again.
    assert_eq!(
        watch.tick(BottomRight, &look((700., 400.), false, false, later(1000))),
        None
    );
    assert_eq!(
        watch.tick(BottomRight, &look((1439., 0.), false, false, later(1100))),
        None
    );
    assert_eq!(
        watch.tick(BottomRight, &look((1439., 0.), false, false, later(1400))),
        Some(SCREEN)
    );
}

#[test]
fn a_drag_fires_at_once_and_a_plain_press_waits() {
    let start = Instant::now();
    let later = |ms| start + Duration::from_millis(ms);
    let mut watch = Watch::default();
    // A press dragging nothing (a window) does not fire, however long.
    assert_eq!(
        watch.tick(TopLeft, &look((0., 900.), true, false, start)),
        None
    );
    assert_eq!(
        watch.tick(TopLeft, &look((0., 900.), true, false, later(800))),
        None
    );
    // Let go: it rests from then.
    assert_eq!(
        watch.tick(TopLeft, &look((0., 900.), false, false, later(900))),
        None
    );
    assert_eq!(
        watch.tick(TopLeft, &look((0., 900.), false, false, later(1200))),
        Some(SCREEN)
    );
    let mut watch = Watch::default();
    assert_eq!(
        watch.tick(BottomRight, &look((3359., -180.), true, true, start)),
        Some(RIGHT)
    );
}

#[test]
fn a_drag_is_a_press_that_wrote_to_the_drag_pasteboard() {
    let mut pointer = Pointer::default();
    assert!(!pointer.dragging(false, 7));
    assert!(!pointer.dragging(true, 7));
    assert!(pointer.dragging(true, 8));
    assert!(!pointer.dragging(false, 8));
    assert!(!pointer.dragging(true, 8));
}

#[test]
fn auto_takes_a_corner_nothing_else_uses() {
    assert_eq!(free(&[], &[]), Some(BottomRight));
    assert_eq!(free(&[BottomRight], &[BottomLeft]), Some(TopRight));
    assert_eq!(free(&[BottomRight, TopLeft], &[BottomLeft, TopRight]), None);
}

#[test]
fn a_screens_center_is_measured_from_the_primary_top() {
    assert_eq!(SCREEN.center_from_top(&SCREEN), (720., 450.));
    assert_eq!(RIGHT.center_from_top(&SCREEN), (2400., 540.));
}

#[test]
fn a_window_moved_to_a_smaller_screen_fits_it() {
    let laptop = Frame {
        x: 0.,
        y: 0.,
        width: 1440.,
        height: 875.,
    };
    // At its size where it fits.
    assert_eq!(placed(laptop, (400., 300.), BottomRight), Frame {
        x: 1032.,
        y: 8.,
        width: 400.,
        height: 300.,
    });
    assert_eq!(placed(laptop, (400., 300.), TopLeft), Frame {
        x: 8.,
        y: 567.,
        width: 400.,
        height: 300.,
    });
    // Grown on a large screen: shrunk to this one, all of it on it.
    let big = placed(laptop, (2400., 1300.), TopRight);
    assert_eq!((big.width, big.height), (1424., 859.));
    assert_eq!((big.x, big.y), (8., 8.));
}
