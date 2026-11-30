//! `app:selection` and `app:accessibility`'s work: what the app in front has
//! selected, read as a person would copy it (⌘C, the pasteboard put back
//! as it was) or else through Accessibility, with where it was. Both need
//! macOS's Accessibility permission for this app.

#[cfg(target_os = "macos")]
mod macos;

use {
    moonframe_core::FrontSelection,
    std::sync::atomic::{AtomicBool, Ordering},
};

/// A read is under way: it holds the pasteboard until it puts it back.
static READING: AtomicBool = AtomicBool::new(false);

/// Holds [`READING`] for one read, across every window.
pub(crate) struct Turn(());

impl Turn {
    /// The turn to read, unless a read is under way.
    pub(crate) fn take() -> Option<Self> {
        READING
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
            .then(|| Self(()))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        READING.store(false, Ordering::SeqCst);
    }
}

/// Whether this app may read other apps; with `prompt`, macOS asks the user
/// (once it is turned on, the app may need to be opened again).
pub(crate) fn trusted(prompt: bool) -> bool {
    #[cfg(target_os = "macos")]
    return macos::trusted(prompt);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = prompt;
        false
    }
}

/// What the app in front has selected, and where. Blocks a moment while it
/// copies: run it off the window's thread.
pub(crate) fn read() -> Result<FrontSelection, String> {
    #[cfg(target_os = "macos")]
    return macos::read();
    #[cfg(not(target_os = "macos"))]
    Err("reading another app's selection is macOS's alone, so far".into())
}

/// What a copy put on the pasteboard.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Default, PartialEq)]
struct Copied {
    text: Option<String>,
    html: Option<String>,
    rtf: Option<String>,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Copied {
    /// Nothing worth having: the app copied nothing (no selection), or only
    /// blank text.
    fn is_empty(&self) -> bool {
        let blank =
            |text: &Option<String>| text.as_deref().is_none_or(|text| text.trim().is_empty());
        blank(&self.text) && blank(&self.html) && blank(&self.rtf)
    }
}

/// Whether a copy's `text` holds what Accessibility said was `selected`
/// (its start, spaces aside): an app copies its selection, so a copy
/// without it is another app's write.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn holds(text: Option<&str>, selected: &str) -> bool {
    let plain = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let selected: String = plain(selected).chars().take(200).collect();
    text.is_some_and(|text| plain(text).contains(&selected))
}

/// Whether a copy whose text is `text` is the app's own: one write right
/// after it was asked, which only the app can vouch for, as macOS names no
/// pasteboard's writer. Its own mark does (`own_mark`, nspasteboard.org's
/// source naming its bundle), or holding what Accessibility read as its
/// selection, `before` the copy or else `now` (it may have changed). With
/// neither, another app's write in that moment cannot be ruled out, and
/// the copy is not taken.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn vouched(
    text: Option<&str>,
    own_mark: bool,
    before: Option<&str>,
    now: impl FnOnce() -> Option<String>,
) -> bool {
    own_mark
        || before.is_some_and(|selected| holds(text, selected))
        || now().is_some_and(|selected| holds(text, &selected))
}

/// Whether `url`, an app's window or page address, is one to tell: a web
/// address or a file, not an app's own scheme or `about:`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn telling(url: &str) -> bool {
    moonframe_core::is_remote_url(url) || moonframe_core::is_file_url(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_read_at_a_time() {
        let first = Turn::take();
        assert!(first.is_some());
        // Refused, and refused again: a refusal leaves the turn held.
        assert!(Turn::take().is_none());
        assert!(Turn::take().is_none());
        drop(first);
        assert!(Turn::take().is_some());
    }

    #[test]
    fn a_copy_of_nothing_but_blanks_is_nothing() {
        assert!(Copied::default().is_empty());
        assert!(
            Copied {
                text: Some("  \n".into()),
                ..Copied::default()
            }
            .is_empty()
        );
        assert!(
            !Copied {
                html: Some("<b>acme</b>".into()),
                ..Copied::default()
            }
            .is_empty()
        );
    }

    #[test]
    fn a_copy_is_the_apps_only_when_it_holds_its_selection() {
        assert!(holds(Some("The Acme\n  briefing, page 2"), "Acme briefing"));
        assert!(holds(Some(&"word ".repeat(400)), &"word ".repeat(300)));
        // Another app's write in the meantime.
        assert!(!holds(Some("hunter2"), "Acme briefing"));
        assert!(!holds(None, "Acme briefing"));
    }

    #[test]
    fn only_a_copy_the_app_vouches_for_is_taken() {
        let text = Some("The Acme briefing");
        let never = || -> Option<String> { panic!("not asked") };
        assert!(vouched(text, false, Some("Acme briefing"), never));
        assert!(vouched(text, true, None, never));
        // Selected anew between the look and the copy.
        assert!(vouched(text, false, Some("old"), || Some("Acme".into())));
        // Nothing to vouch for it: not taken, whoever wrote it.
        assert!(!vouched(text, false, None, || None));
        assert!(!vouched(Some("hunter2"), false, Some("Acme"), || Some(
            "Acme".into()
        )));
    }

    #[test]
    fn only_web_and_file_addresses_are_told() {
        assert!(telling("https://acme.example/page"));
        assert!(telling("file:///Users/acme/notes.md"));
        assert!(!telling("about:blank"));
        assert!(!telling("acme-app://open"));
    }
}
