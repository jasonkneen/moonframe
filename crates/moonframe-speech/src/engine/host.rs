//! Engines the app that embeds Moonframe answers in its own Rust: a
//! transcription service behind the app's own key and client, chosen as any
//! other engine and falling back to them when it is not ready.

use {
    super::Cancel,
    std::{fmt, path::Path, sync::Arc},
};

/// A speech engine the app answers itself, registered with
/// `Moonframe::speech_engine`. Both calls run off the window's thread, and
/// may take their time.
pub trait SpeechEngine: Send + Sync + 'static {
    /// Whether it can run now: `Err` says why not, as the user reads it
    /// ("No key: sign in from Settings").
    fn status(&self) -> Result<(), String>;

    /// The words in the WAV file at `wav` (16-bit mono PCM), or why there
    /// are none. Check `cancel` while waiting: once it is set, the take was
    /// thrown away and the answer is not read.
    fn transcribe(&self, wav: &Path, cancel: &Cancel) -> Result<String, String>;

    /// Whether the voice leaves this machine, as a mod shows it. Assumed so,
    /// unless the engine says otherwise.
    fn remote(&self) -> bool {
        true
    }
}

/// An app's engine with the name and title `app.speech` lists it by.
#[derive(Clone)]
pub struct HostEngine {
    pub(crate) name: String,
    pub(crate) title: String,
    pub(crate) engine: Arc<dyn SpeechEngine>,
}

impl HostEngine {
    /// The name it is listed and asked for by.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn new(name: &str, title: &str, engine: impl SpeechEngine) -> Self {
        Self {
            name: name.to_owned(),
            title: title.to_owned(),
            engine: Arc::new(engine),
        }
    }
}

impl fmt::Debug for HostEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostEngine")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}
