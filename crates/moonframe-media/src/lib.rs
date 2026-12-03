//! Playing and exporting an edit document ([`moonframe_edit::Document`]).
//!
//! The engine that decodes, plays and encodes is a program of its own
//! (`engine/`, which links FFmpeg); this crate is what it shares with the
//! app and what can be tested without it:
//!
//! - [`timeline`]: what shows and what sounds at a moment of a document:
//!   the video layers, bottom up, and the audio spans with their gain.
//! - [`clock`]: the playback clock, which is the sound being played.
//! - [`picture`]: fitting and blending layers into a frame.
//! - [`peaks`]: a waveform's peaks from samples.
//! - `native` (the `native` feature): the `media` provider, which starts
//!   the engine and relays its messages, as `app.media`.

// keep-sorted start
pub mod clock;
#[cfg(feature = "native")]
mod native;
pub mod peaks;
pub mod picture;
pub mod timeline;
// keep-sorted end

#[cfg(feature = "native")]
pub use native::native;

/// The ring `ui.video { source = RING }` shows the preview from.
pub const RING: &str = "moonframe-media";

/// What an engine binary is called, beside the app or on the `PATH`.
pub const ENGINE: &str = "moonframe-media-engine";
