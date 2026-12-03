//! Video editing primitives.
//!
//! - [`model`]: an edit document: the sequence's format, its media, tracks
//!   of clips (media, titles, captions) and markers. Plain data, read and
//!   written as JSON (`plans/cutaway.md` has the format).
//! - [`ops`]: operations on it (insert, remove, move, trim, split, cut a
//!   range, set properties, tracks, markers), each all or nothing, with
//!   times snapped to frames.
//! - [`Editor`]: a document with undo and redo.
//! - `view` (the `view` feature): a GPUI multitrack timeline that draws a
//!   document, scrubs, zooms and scrolls, and tells its owner each edit
//!   gesture as an operation rather than changing the document itself.
//!
//! Nothing here knows about Moonframe: an engine, an MCP server or any
//! gpui-kit app can use it.

// keep-sorted start
pub mod captions;
mod editor;
pub mod model;
pub mod ops;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
#[cfg(feature = "view")]
pub mod view;
// keep-sorted end

pub use {
    editor::{Editor, Step},
    model::{Clip, Document, EPSILON, Marker, Media, Track, TrackKind},
    ops::{Edge, Op, apply, apply_all},
};
