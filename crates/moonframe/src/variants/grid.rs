//! Where each live variant's window goes: the screen cut into a grid of
//! cells, as many columns as fit the variants largest, and the zoom at
//! which the variant's whole size fits its cell, so every window shows the
//! real app, whole, at once.

use std::cell::Cell as Slot;

/// Space between cells and around the grid, in points.
const GAP: f32 = 10.;
/// The smallest zoom a variant window takes.
pub(crate) const MIN_ZOOM: f32 = 0.25;

/// One window's place on the screen, in points, and its zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Cell {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) zoom: f32,
}

/// The cell `index` (from 0) of `count` on `screen` (`x, y, width,
/// height`, the part windows may use) for a variant drawn at `size`.
pub(crate) fn cell(
    screen: (f32, f32, f32, f32),
    index: usize,
    count: usize,
    size: (f32, f32),
) -> Cell {
    let count = count.max(1);
    let (sx, sy, sw, sh) = screen;
    // The columns that give each cell the largest zoom.
    let (columns, zoom) = (1..=count)
        .map(|columns| {
            let rows = count.div_ceil(columns);
            let width = (sw - GAP * (columns as f32 + 1.)) / columns as f32;
            let height = (sh - GAP * (rows as f32 + 1.)) / rows as f32;
            (columns, (width / size.0).min(height / size.1))
        })
        .fold((1, f32::MIN), |best, next| {
            if next.1 > best.1 {
                next
            } else {
                best
            }
        });
    let zoom = zoom.clamp(MIN_ZOOM, 1.);
    let rows = count.div_ceil(columns);
    let cell_width = (sw - GAP * (columns as f32 + 1.)) / columns as f32;
    let cell_height = (sh - GAP * (rows as f32 + 1.)) / rows as f32;
    let (column, row) = (index % columns, index / columns);
    Cell {
        x: sx + GAP + column as f32 * (cell_width + GAP),
        y: sy + GAP + row as f32 * (cell_height + GAP),
        // The variant's shape at that zoom, no larger than its cell.
        width: (size.0 * zoom).min(cell_width).max(1.),
        height: (size.1 * zoom).min(cell_height).max(1.),
        zoom,
    }
}

thread_local! {
    /// The zoom this window fits its cell at, once placed.
    static FIT: Slot<Option<f32>> = const { Slot::new(None) };
}

/// Notes the zoom at which this window fits its cell.
pub(crate) fn set_fit(zoom: f32) {
    FIT.set(Some(zoom));
}

/// The zoom at which this window fits its cell: 100% when it has none.
pub(crate) fn fit() -> f32 {
    FIT.get().unwrap_or(1.)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (f32, f32, f32, f32) = (0., 25., 1512., 920.);
    const SIZE: (f32, f32) = (1280., 800.);

    #[test]
    fn cells_fill_the_screen_without_overlapping() {
        for count in [1, 2, 4, 6, 10, 26] {
            let cells: Vec<Cell> = (0..count)
                .map(|index| cell(SCREEN, index, count, SIZE))
                .collect();
            for (index, one) in cells.iter().enumerate() {
                assert!(one.x >= SCREEN.0 && one.y >= SCREEN.1, "{count}: {one:?}");
                assert!(
                    one.x + one.width <= SCREEN.0 + SCREEN.2 + 0.5,
                    "{count}: {one:?}"
                );
                assert!(
                    one.y + one.height <= SCREEN.1 + SCREEN.3 + 0.5,
                    "{count}: {one:?}"
                );
                for other in &cells[index + 1..] {
                    let apart = one.x + one.width <= other.x
                        || other.x + other.width <= one.x
                        || one.y + one.height <= other.y
                        || other.y + other.height <= one.y;
                    assert!(apart, "{count}: {one:?} and {other:?} overlap");
                }
            }
        }
    }

    #[test]
    fn the_zoom_shows_the_whole_variant_and_never_enlarges_it() {
        let one = cell(SCREEN, 0, 1, SIZE);
        assert_eq!(one.zoom, 1., "one variant fits at 100%");
        let four = cell(SCREEN, 3, 4, SIZE);
        assert!(four.zoom < 0.6 && four.zoom > 0.5, "{four:?}");
        assert!((four.width / four.zoom - SIZE.0).abs() < 1.);
        let many = cell(SCREEN, 25, 26, SIZE);
        assert_eq!(many.zoom, MIN_ZOOM);
    }
}
