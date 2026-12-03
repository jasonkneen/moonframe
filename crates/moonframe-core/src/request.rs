//! What a module asks of the app itself, from `update` (or a control's
//! `msg`), by sending to `app:<what>`: `{ to = "app:command", msg =
//! "minimize" }`. The workspace checks each request and keeps it for the
//! app to carry out; a request it cannot read is the sender's error.
//! Previews (the Components window) ask nothing: their sends to the app go
//! nowhere, as their commands do.

use crate::{Command, Data, Error};

// keep-sorted start
mod allow_files;
mod allow_http;
mod awake;
mod capture;
mod corner;
mod devtools;
mod dock;
mod edit;
mod guard;
mod hotkey;
mod icon;
mod mailto;
mod pdf;
mod pick;
mod pick_block;
mod selection;
mod share;
mod status_item;
mod text;
mod variants;
mod window;
mod zoom;
// keep-sorted end

pub use {
    allow_files::AllowFiles,
    allow_http::AllowHttp,
    awake::Awake,
    capture::{Capture, Captured},
    corner::{CornerAt, CornerRequest},
    devtools::{Devtools, DevtoolsPlace, MAX_SOURCE},
    dock::Dock,
    edit::{Edit, EditChange, Splice},
    guard::Guard,
    hotkey::Hotkey,
    icon::{AppIcon, ICON_TYPES},
    pdf::{Paper, Pdf, PdfSource, public_address},
    pick::{Pick, PickKind},
    pick_block::{PickBlock, PickedBlock},
    selection::{AccessibilityRequest, FrontApp, FrontSelection, MAX_SELECTION, SelectionRequest},
    share::Share,
    status_item::{StatusEntry, StatusIcon, StatusItem, StatusLook},
    text::{Selected, TextOf, TextRequest},
    variants::TryVariant,
    window::{ScratchWindow, WindowRequest},
    zoom::{MAX_ZOOM, MIN_ZOOM},
};

/// How a message names the app rather than a mod: `to = "app:command"`.
pub const APP: &str = "app:";

/// One thing a module asked the app to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// `app:command`: runs an app command, as a control's `command` does,
    /// with the same commands allowed.
    Command(Command),
    /// `app:appearance`: light, dark, or following the system; kept
    /// across launches.
    Appearance(Appearance),
    /// `app:theme`: the theme light windows show, the one dark windows
    /// show, or both, by name; kept across launches. The app checks the
    /// names.
    Theme {
        light: Option<String>,
        dark: Option<String>,
    },
    /// `app:sound`: plays a short sound file from the app's folders, or
    /// the app's own chime.
    Sound(Sound),
    /// `app:notify`: posts a system notification (a toast where there is
    /// none); a click on it brings the window forward and tells the mod
    /// that posted it, on `app/notification`, with its `id`.
    Notify(Notification),
    /// `app:notify` with `{ ask = true }`: asks the user to allow
    /// notifications now, posting none; `app.notifications` says the
    /// answer.
    AskToNotify,
    /// `app:pick`: the system's panel to open files, pick folders or
    /// name a file to save; the answer comes back to the mod that asked.
    Pick(Pick),
    /// `app:pick-block`: the user picks a block of what the window shows
    /// (a text, a markdown paragraph, list item, table cell...), whole.
    PickBlock(PickBlock),
    /// `app:edit`: changes the text of one of the sending mod's fields
    /// around its selection, as a formatting toolbar or a completion does.
    Edit(Edit),
    /// `app:window`: opens a mod in a window of its own, or raises it,
    /// first delivering what it is sent; or closes it.
    Window(WindowRequest),
    /// `app:guard`: holds back closing the main window and quitting, so
    /// a mod can finish something first.
    Guard(Guard),
    /// `app:awake`: keeps the machine, and by default the display, from
    /// sleeping until this mod lets go; `app.awake` says how that stands.
    Awake(Awake),
    /// `app:capture`: an area of the screen the user picks, kept as a
    /// picture, with its text when asked; it goes back to the mod.
    Capture(Capture),
    /// `app:dock`: a badge or a progress bar on the app's Dock icon.
    Dock(Dock),
    /// `app:restart`: starts a provider again, by name.
    Restart(String),
    /// `app:allow-http`: lets a provider with the `http` capability reach
    /// a host the user gave, or no longer.
    AllowHttp(AllowHttp),
    /// `app:allow-files`: hands a provider with the `files` capability
    /// files the user picked for the mod.
    AllowFiles(AllowFiles),
    /// `app:icon`: shows another image as the app's icon in the Dock and
    /// the app switcher, until the app quits or a mod asks again; or the
    /// app's own icon back.
    Icon(AppIcon),
    /// `app:devtools`: where the Developer tools show, and a mod's source
    /// and state for them.
    Devtools(Devtools),
    /// `app:selection`: what the app in front has selected, with where it
    /// was, back to the mod that asked.
    Selection(SelectionRequest),
    /// `app:accessibility`: whether the app may read other apps (macOS's
    /// Accessibility permission), asking the user when told to.
    Accessibility(AccessibilityRequest),
    /// `app:open`: opens a web address (`https://` or `http://`) in the
    /// system's browser: a pull request, a sign-in page.
    Open(String),
    /// `app:share`: the system's share menu for an address, text or
    /// files, at the pointer; what the user picked goes back to the mod.
    Share(Share),
    /// `app:status-item`: the mod's item in the menu bar, with its menu.
    StatusItem(StatusItem),
    /// `app:hotkey`: a system-wide shortcut for the mod, or giving one
    /// back; `app.hotkeys` says which are claimed.
    Hotkey(Hotkey),
    /// `app:corner`: a screen corner that opens one of the app's mod
    /// windows when the pointer rests there or a drag reaches it.
    Corner(CornerRequest),
    /// `app:pdf`: a page rendered to a PDF file under the app's cache or
    /// state; the file's path (or why not) goes back to the mod.
    Pdf(Pdf),
    /// `app:text`: the text a mod or a region draws, and the window's most
    /// recent text selection, back to the mod that asked.
    Text(TextRequest),
    /// `app:zoom`: the page zoom of every window, 0.8 to 2 (1 is 100%);
    /// kept across launches and shared as `app.zoom`.
    Zoom(f32),
    /// `app:variants`: opens one version of the app from a variants
    /// folder live, in a window of its own (Developer Mode only).
    Variants(TryVariant),
}

/// What `app:sound` plays.
#[derive(Clone, Debug, PartialEq)]
pub enum Sound {
    /// `"default"`: a chime the app makes itself.
    Chime,
    /// A file, as `ui.image` names one: relative to the sending mod's
    /// folder, `~/...`, or absolute, and inside the app's folders.
    File(String),
}

/// What `app:notify` posts.
#[derive(Clone, Debug, PartialEq)]
pub struct Notification {
    pub title: String,
    pub body: String,
    /// What the mod hears back when it is clicked.
    pub id: Option<String>,
    /// Whether it takes the place of those the mod posted before with the
    /// same `id`, rather than adding to them.
    pub replace: bool,
}

/// Longest a notification's title, its body and its id can be, in bytes.
pub const MAX_TITLE: usize = 256;
pub const MAX_BODY: usize = 2048;
pub const MAX_ID: usize = 128;
/// Longest a sound file's name can be.
const MAX_PATH: usize = 1024;
/// The sound files `app:sound` plays, by extension.
pub const SOUND_TYPES: &[&str] = &["wav", "aiff", "aif", "caf", "mp3", "m4a"];

tokens! {
    /// Whether the window is light or dark: as the system is (and as it
    /// changes), or always one of them.
    Appearance {
        System = "system",
        Light = "light",
        Dark = "dark",
    }
}

impl Appearance {
    /// The appearance called `name`, as saved.
    pub fn named(name: &str) -> Option<Self> {
        Self::parse(name)
    }

    /// Whether the window is dark in this appearance, when the system's is
    /// `system_dark`.
    pub fn is_dark(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

impl Request {
    /// The request a message to `app:<what>` makes.
    pub fn parse(what: &str, msg: &Data) -> Result<Self, Error> {
        let Some(parse) = parser(what) else {
            return Err(Error::new(format!(
                "no `{APP}{what}`; the app takes {}",
                NAMES
                    .iter()
                    .map(|name| format!("`{APP}{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        };
        parse(msg)
    }
}

/// Reads a request's `msg`.
type Parser = fn(&Data) -> Result<Request, Error>;

/// Each request's name after `app:` and how its `msg` is read, declared
/// once: they make [`NAMES`] and what [`Request::parse`] looks up.
macro_rules! requests {
    ($($name:literal => $parse:expr,)*) => {
        /// What a module can send to, after `app:`.
        pub const NAMES: &[&str] = &[$($name),*];

        fn parser(what: &str) -> Option<Parser> {
            match what {
                $($name => Some($parse),)*
                _ => None,
            }
        }
    };
}

requests! {
    "command" => |msg| token("command", msg, Command::parse, Command::NAMES).map(Request::Command),
    "appearance" => |msg| {
        token("appearance", msg, Appearance::parse, Appearance::NAMES).map(Request::Appearance)
    },
    "theme" => theme,
    "sound" => |msg| sound(msg).map(Request::Sound),
    "notify" => notify,
    "pick" => |msg| pick::pick(msg).map(Request::Pick),
    "pick-block" => |msg| pick_block::pick_block(msg).map(Request::PickBlock),
    "edit" => |msg| edit::edit(msg).map(Request::Edit),
    "window" => |msg| window::window(msg).map(Request::Window),
    "guard" => |msg| guard::guard(msg).map(Request::Guard),
    "awake" => |msg| awake::awake(msg).map(Request::Awake),
    "capture" => |msg| capture::capture(msg).map(Request::Capture),
    "dock" => |msg| dock::dock(msg).map(Request::Dock),
    "restart" => |msg| restart(msg).map(Request::Restart),
    "allow-http" => |msg| allow_http::allow_http(msg).map(Request::AllowHttp),
    "allow-files" => |msg| allow_files::allow_files(msg).map(Request::AllowFiles),
    "open" => |msg| open(msg).map(Request::Open),
    "selection" => |msg| selection::selection(msg).map(Request::Selection),
    "accessibility" => |msg| selection::accessibility(msg).map(Request::Accessibility),
    "icon" => |msg| icon::icon(msg).map(Request::Icon),
    "devtools" => |msg| devtools::devtools(msg).map(Request::Devtools),
    "share" => |msg| share::share(msg).map(Request::Share),
    "status-item" => |msg| status_item::status_item(msg).map(Request::StatusItem),
    "hotkey" => |msg| hotkey::hotkey(msg).map(Request::Hotkey),
    "corner" => |msg| corner::corner(msg).map(Request::Corner),
    "pdf" => |msg| pdf::pdf(msg).map(Request::Pdf),
    "text" => |msg| text::text(msg).map(Request::Text),
    "zoom" => |msg| zoom::zoom(msg).map(Request::Zoom),
    "variants" => |msg| variants::variants(msg).map(Request::Variants),
}

/// Longest address `app:open` opens.
const MAX_URL: usize = 2048;

/// A provider's name.
fn restart(msg: &Data) -> Result<String, Error> {
    match msg {
        Data::String(name) if !name.is_empty() => Ok(name.clone()),
        _ => Err(Error::new(format!(
            "`{APP}restart` takes a provider's name"
        ))),
    }
}

/// A web address or one `mailto:` address, never a file or another
/// program's scheme.
fn open(msg: &Data) -> Result<String, Error> {
    match msg {
        Data::String(url)
            if url.len() <= MAX_URL && (crate::is_remote_url(url) || mailto::is_mailto(url)) =>
        {
            Ok(url.clone())
        },
        _ => Err(Error::new(format!(
            "`{APP}open` takes a web address (https:// or http://, at most {MAX_URL} bytes) or one mailto: address"
        ))),
    }
}

/// `"default"`, or a sound file's path: never an address.
fn sound(msg: &Data) -> Result<Sound, Error> {
    let types = SOUND_TYPES.join(", ");
    let Data::String(name) = msg else {
        return Err(Error::new(format!(
            "`{APP}sound` takes \"default\" or a sound file's path ({types})"
        )));
    };
    if name == "default" {
        return Ok(Sound::Chime);
    }
    if name.contains("://") {
        return Err(Error::new(format!(
            "`{APP}sound`: `{name}` is an address; it plays files in the app's folders"
        )));
    }
    let known = std::path::Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| SOUND_TYPES.contains(&extension.to_lowercase().as_str()));
    if name.is_empty() || name.len() > MAX_PATH || !known {
        return Err(Error::new(format!(
            "`{APP}sound`: `{name}` is not a sound file ({types})"
        )));
    }
    Ok(Sound::File(name.clone()))
}

/// `{ title = "...", body = "...", id = "...", replace = true }`, all but
/// `title` optional; or `{ ask = true }`.
fn notify(msg: &Data) -> Result<Request, Error> {
    let fail = |problem: &str| Error::new(format!("`{APP}notify`: {problem}"));
    let Data::Map(fields) = msg else {
        return Err(fail(
            "takes { title = \"...\", body = \"...\", id = \"...\" } or { ask = true }",
        ));
    };
    if let Some(ask) = fields.get("ask") {
        return match ask {
            Data::Bool(true) if fields.len() == 1 => Ok(Request::AskToNotify),
            Data::Bool(true) => Err(fail("`ask` posts nothing, so it takes no other key")),
            _ => Err(fail("`ask` is `true`")),
        };
    }
    if let Some(key) = fields
        .keys()
        .find(|key| !matches!(key.as_str(), "title" | "body" | "id" | "replace"))
    {
        return Err(fail(&format!(
            "unknown key `{key}`; it takes title, body, id and replace, or ask"
        )));
    }
    let text = |key: &str, max: usize| match fields.get(key) {
        None => Ok(None),
        Some(Data::String(text)) if text.len() <= max => Ok(Some(text.clone())),
        Some(Data::String(_)) => Err(fail(&format!("`{key}` is longer than {max} bytes"))),
        Some(_) => Err(fail(&format!("`{key}` is not a string"))),
    };
    let title = text("title", MAX_TITLE)?.filter(|title| !title.trim().is_empty());
    let id = text("id", MAX_ID)?;
    // It travels with the notification, and comes back as it was.
    if id.as_ref().is_some_and(|id| {
        id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/'))
    }) {
        return Err(fail(&format!(
            "`id` is 1 to {MAX_ID} of a-z, A-Z, 0-9, - _ . : /"
        )));
    }
    let replace = match fields.get("replace") {
        None | Some(Data::Bool(false)) => false,
        Some(Data::Bool(true)) if id.is_some() => true,
        Some(Data::Bool(true)) => return Err(fail("`replace` needs the `id` it replaces")),
        Some(_) => return Err(fail("`replace` is a boolean")),
    };
    Ok(Request::Notify(Notification {
        title: title.ok_or_else(|| fail("needs a `title`"))?,
        body: text("body", MAX_BODY)?.unwrap_or_default(),
        id,
        replace,
    }))
}

/// `{ light = "<theme>", dark = "<theme>" }`, either or both.
fn theme(msg: &Data) -> Result<Request, Error> {
    let fail = || {
        Error::new(format!(
            "`{APP}theme` takes {{ light = \"<theme>\", dark = \"<theme>\" }}, either or both"
        ))
    };
    let Data::Map(fields) = msg else {
        return Err(fail());
    };
    if fields.is_empty() || fields.keys().any(|key| key != "light" && key != "dark") {
        return Err(fail());
    }
    let name = |key: &str| match fields.get(key) {
        None => Ok(None),
        Some(Data::String(name)) => Ok(Some(name.clone())),
        Some(_) => Err(fail()),
    };
    Ok(Request::Theme {
        light: name("light")?,
        dark: name("dark")?,
    })
}

/// `msg` read as one of `names`, for the request `app:<what>`.
fn token<T>(
    what: &str,
    msg: &Data,
    parse: fn(&str) -> Option<T>,
    names: &[&str],
) -> Result<T, Error> {
    let names = names.join(", ");
    match msg {
        Data::String(name) => parse(name).ok_or_else(|| {
            Error::new(format!(
                "`{APP}{what}`: unknown `{name}`; expected one of {names}"
            ))
        }),
        _ => Err(Error::new(format!("`{APP}{what}` takes one of {names}"))),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
