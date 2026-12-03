//! What the user chose, as a package was installed, about each of its
//! providers' capabilities: `capabilities.toml` in the folder packages go
//! in (the profile's own).
//!
//! ```toml
//! [chat-zulip]
//! http = true
//! "moonframe.view" = false
//! ```
//!
//! A capability set to `false` is taken from the provider before it
//! starts, and its calls answer that it was turned off. One with no answer
//! is on: the user's own providers and the app's are never asked about.
//! The file is read each time a provider starts, so an edit counts from
//! its next start (a reload, or `app:restart`).

use {
    crate::{Capability, Kind, Manifest},
    std::{
        collections::BTreeMap,
        fs,
        path::{Path, PathBuf},
    },
};

/// The file's name, in the folder packages are installed in.
pub const FILE: &str = "capabilities.toml";

const HEADER: &str = "\
# What each installed provider may do, as answered when it was installed.
# Set one to true to turn it on, or false to turn it off: it counts from the
# provider's next start. A capability not listed here is on.
";

/// Answers, by provider, then by capability.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choices(BTreeMap<String, BTreeMap<String, bool>>);

impl Choices {
    /// The answers in `folder`'s file; none if there is none. One that
    /// cannot be read is an error, so nothing is turned on by mistake.
    pub fn read(folder: &Path) -> Result<Self, String> {
        let file = folder.join(FILE);
        match fs::read_to_string(&file) {
            Ok(text) => toml::from_str(&text)
                .map(Self)
                .map_err(|error| format!("{}: {error}", file.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{}: {error}", file.display())),
        }
    }

    /// Writes them to `folder`'s file, making the folder if need be.
    pub fn write(&self, folder: &Path) -> Result<(), String> {
        fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        let file = folder.join(FILE);
        let text = toml::to_string(&self.0).map_err(|error| error.to_string())?;
        fs::write(&file, format!("{HEADER}\n{text}"))
            .map_err(|error| format!("{}: {error}", file.display()))
    }

    /// The answer about `provider`'s `capability`, if there is one.
    pub fn get(&self, provider: &str, capability: &str) -> Option<bool> {
        self.0.get(provider)?.get(capability).copied()
    }

    pub fn set(&mut self, provider: &str, capability: &str, on: bool) {
        self.0
            .entry(provider.to_owned())
            .or_default()
            .insert(capability.to_owned(), on);
    }

    /// The capabilities turned off for `provider`.
    pub fn refused(&self, provider: &str) -> Vec<String> {
        self.0
            .get(provider)
            .map(|answers| {
                answers
                    .iter()
                    .filter(|(_, on)| !**on)
                    .map(|(name, _)| name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Where the loader finds the answers: the folder packages go in, or none
/// (every capability on).
#[derive(Clone, Debug, Default)]
pub struct CapabilityChoices {
    folder: Option<PathBuf>,
}

impl CapabilityChoices {
    pub fn in_folder(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: Some(folder.into()),
        }
    }

    /// The capabilities turned off for `provider`, or why the file cannot
    /// be read.
    pub(crate) fn refused(&self, provider: &str) -> Result<Vec<String>, String> {
        match &self.folder {
            Some(folder) => Choices::read(folder).map(|choices| choices.refused(provider)),
            None => Ok(Vec::new()),
        }
    }
}

/// The capabilities `manifest` lists that are turned off for `provider`.
/// A file that cannot be read turns off all but `system`, with a warning:
/// a provider then says so, rather than run with more than was allowed.
pub(crate) fn turned_off(
    choices: &CapabilityChoices,
    provider: &str,
    manifest: &Manifest,
) -> Vec<String> {
    choices.refused(provider).unwrap_or_else(|problem| {
        tracing::warn!(provider, "capabilities turned off, {problem}");
        manifest
            .capabilities
            .iter()
            .filter(|capability| **capability != Capability::System)
            .map(|capability| capability.name().to_owned())
            .collect()
    })
}

/// Takes `refused` from what `manifest` grants.
pub(crate) fn apply(manifest: &mut Manifest, refused: &[String]) {
    manifest
        .capabilities
        .retain(|capability| !refused.iter().any(|name| name == capability.name()));
    if refused.iter().any(|name| name == crate::HTTP) {
        manifest.http = None;
    }
}

/// The capabilities of a wasm provider an installer asks about, each with
/// what it lets the provider do. `system` (this machine's load) is not
/// asked about; nor are a process's or a native's, which have the user's
/// access anyway.
pub fn asked(manifest: &Manifest) -> Vec<(String, String)> {
    if manifest.kind != Kind::Wasm {
        return Vec::new();
    }
    manifest
        .capabilities
        .iter()
        .filter(|capability| **capability != Capability::System)
        .map(|capability| {
            let what = match capability {
                Capability::Http => http(manifest),
                Capability::Host(name) if name == "moonframe.page" => {
                    "loads public web pages and reads what they show".to_owned()
                },
                Capability::Host(name) if name == "moonframe.view" => {
                    "reads your mods' views and clicks or types in them".to_owned()
                },
                Capability::Host(name) => format!("calls the app's `{name}`"),
                Capability::System => String::new(),
            };
            (capability.name().to_owned(), what)
        })
        .collect()
}

/// What `http` lets this manifest reach.
fn http(manifest: &Manifest) -> String {
    let Some(access) = &manifest.http else {
        return "web requests".to_owned();
    };
    let mut reach = Vec::new();
    if !access.hosts.is_empty() {
        reach.push(access.hosts.join(", "));
    }
    if access.grants {
        reach.push("hosts a mod grants it (a server you sign in to)".to_owned());
    }
    let mut what = format!("web requests to {}", reach.join(", and "));
    if access.local {
        what.push_str(", even on this computer or your network");
    }
    what
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn manifest(toml: &str) -> Manifest {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("provider.toml"), toml).unwrap();
        fs::write(dir.path().join("provider.wasm"), "").unwrap();
        Manifest::load("chat", dir.path()).unwrap()
    }

    #[test]
    fn an_installer_is_told_what_each_capability_does() {
        let chat = manifest(
            "kind = 'wasm'\ncapabilities = ['system', 'http', 'moonframe.view']\n\
             [http]\nhosts = ['api.example.com']\ngrants = true\nlocal = true\n",
        );
        assert_eq!(asked(&chat), [
            (
                "http".to_owned(),
                "web requests to api.example.com, and hosts a mod grants it (a server you sign in to), even on this computer or your network"
                    .to_owned()
            ),
            (
                "moonframe.view".to_owned(),
                "reads your mods' views and clicks or types in them".to_owned()
            ),
        ]);
        let quiet = manifest("kind = 'wasm'\ncapabilities = ['system']\n");
        assert!(asked(&quiet).is_empty());
    }

    #[test]
    fn answers_are_kept_and_a_refused_capability_is_taken_away() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("profile");
        assert_eq!(Choices::read(&folder).unwrap(), Choices::default());
        let mut choices = Choices::default();
        choices.set("chat", "http", false);
        choices.set("chat", "moonframe.page", true);
        choices.write(&folder).unwrap();
        let text = fs::read_to_string(folder.join(FILE)).unwrap();
        assert!(text.starts_with("# What each installed provider"), "{text}");
        let read = Choices::read(&folder).unwrap();
        assert_eq!(read, choices);
        assert_eq!(read.get("chat", "http"), Some(false));
        assert_eq!(read.get("chat", "system"), None);
        let loader = CapabilityChoices::in_folder(&folder);
        assert_eq!(loader.refused("chat").unwrap(), ["http"]);
        assert!(loader.refused("other").unwrap().is_empty());

        let mut chat = manifest(
            "kind = 'wasm'\ncapabilities = ['http', 'moonframe.page']\n[http]\ngrants = true\n",
        );
        apply(&mut chat, &read.refused("chat"));
        assert_eq!(chat.capabilities, [Capability::Host(
            "moonframe.page".to_owned()
        )]);
        assert_eq!(chat.http, None);

        fs::write(folder.join(FILE), "[chat\nhttp = ").unwrap();
        assert!(loader.refused("chat").is_err());
    }
}
