//! What the user chose, as a package was installed, about each of its
//! providers' capabilities: `capabilities.toml` in the folder packages go
//! in (the profile's own).
//!
//! ```toml
//! [[provider]]
//! name = "chat-zulip"
//! folder = "packages/github.com/acme/chat/providers/chat-zulip"
//!
//! [provider.capabilities.http]
//! on = true
//! what = "web requests to api.zulip.com"
//! ```
//!
//! Answers belong to a provider in its folder, so two packages with a
//! provider of the same name never share them. A provider an installed
//! package brought may use only what was answered `on` about the reach it
//! has now (`what`): one turned off, never answered, or whose reach changed
//! since (a linked folder edited in place) is taken from it before it
//! starts, and its calls answer so; `moonframe mod update` asks again. The
//! user's own providers and the app's have no entry, and are never asked
//! about.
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
# What each installed package's providers may do, as answered when it was
# installed. Set `on` to true to turn one on, or false to turn it off: it
# counts from the provider's next start. `what` is what you were asked to
# allow; a provider whose reach no longer matches it may not use it until
# `moonframe mod update` asks again.
";

/// Answers, one entry per provider of an installed package: its name, its
/// folder ([`place`]), and its capabilities' answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choices {
    #[serde(default, rename = "provider")]
    providers: Vec<Entry>,
}

/// One installed provider's answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    folder: String,
    #[serde(default)]
    capabilities: BTreeMap<String, Answer>,
}

/// One answer: whether it is on, and what the user was asked to allow.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub on: bool,
    #[serde(default)]
    pub what: String,
}

/// Writes `text` to `file`, readable by the user alone (`0600` on Unix):
/// it names the servers the user signs in to. Written beside it first and
/// moved into place, so a reader never sees half of it, and one that was
/// readable by others is replaced by one that is not.
pub(crate) fn write_private(file: &Path, text: &str) -> std::io::Result<()> {
    use std::{
        io::Write as _,
        sync::atomic::{AtomicU64, Ordering},
    };
    // A name of its own for each write, so two commands saving at once
    // never write into, or move, each other's file: the last to finish
    // wins whole.
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let written = file.with_extension(format!(
        "{}.{}.new",
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let done = options
        .open(&written)
        .and_then(|mut out| out.write_all(text.as_bytes()))
        .and_then(|()| fs::rename(&written, file));
    if done.is_err() {
        let _ = fs::remove_file(&written);
    }
    done
}

/// Where a provider's folder is, as answers name it: relative to the
/// folder packages go in (`user`) when it is inside it, so a profile made
/// under another name and moved keeps its answers; else whole.
pub fn place(user: &Path, folder: &Path) -> String {
    let normal = |path: &Path| {
        let mut normal = PathBuf::new();
        for part in path.components() {
            match part {
                std::path::Component::CurDir => {},
                std::path::Component::ParentDir => {
                    normal.pop();
                },
                part => normal.push(part),
            }
        }
        normal
    };
    let folder = normal(folder);
    let inside = |user: &Path, folder: &Path| {
        folder
            .strip_prefix(user)
            .ok()
            .map(|inside| inside.to_string_lossy().replace('\\', "/"))
    };
    inside(&normal(user), &folder)
        .or_else(|| {
            let user = user.canonicalize().ok()?;
            let folder = folder.canonicalize().ok()?;
            inside(&user, &folder)
        })
        .unwrap_or_else(|| {
            folder
                .canonicalize()
                .unwrap_or(folder)
                .to_string_lossy()
                .into_owned()
        })
}

impl Choices {
    /// The answers in `folder`'s file; none if there is none. One that
    /// cannot be read is an error, so nothing is turned on by mistake.
    pub fn read(folder: &Path) -> Result<Self, String> {
        let file = folder.join(FILE);
        match fs::read_to_string(&file) {
            Ok(text) => {
                toml::from_str(&text).map_err(|error| format!("{}: {error}", file.display()))
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{}: {error}", file.display())),
        }
    }

    /// Writes them to `folder`'s file, making the folder if need be.
    pub fn write(&self, folder: &Path) -> Result<(), String> {
        fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        let file = folder.join(FILE);
        let text = toml::to_string(self).map_err(|error| error.to_string())?;
        write_private(&file, &format!("{HEADER}\n{text}"))
            .map_err(|error| format!("{}: {error}", file.display()))
    }

    fn entry(&self, provider: &str, place: &str) -> Option<&Entry> {
        self.providers
            .iter()
            .find(|entry| entry.name == provider && entry.folder == place)
    }

    /// Whether `provider`, at `place`, is one an installed package brought.
    pub fn has(&self, provider: &str, place: &str) -> bool {
        self.entry(provider, place).is_some()
    }

    /// Notes `provider`, at `place`, as one an installed package brought:
    /// what its provider.toml lists that has no answer is then off.
    pub fn note(&mut self, provider: &str, place: &str) {
        if self.entry(provider, place).is_none() {
            self.providers.push(Entry {
                name: provider.to_owned(),
                folder: place.to_owned(),
                capabilities: BTreeMap::new(),
            });
        }
    }

    /// The answer about the `capability` of `provider` at `place`.
    pub fn get(&self, provider: &str, place: &str, capability: &str) -> Option<&Answer> {
        self.entry(provider, place)?.capabilities.get(capability)
    }

    pub fn set(&mut self, provider: &str, place: &str, capability: &str, on: bool, what: &str) {
        self.note(provider, place);
        if let Some(entry) = self
            .providers
            .iter_mut()
            .find(|entry| entry.name == provider && entry.folder == place)
        {
            entry.capabilities.insert(capability.to_owned(), Answer {
                on,
                what: what.to_owned(),
            });
        }
    }

    /// The capabilities of `provider` at `place` that may not be used,
    /// of those it lists now (`asked`, with what each lets it do): turned
    /// off, never answered, or answered about other reach than it has now.
    /// None for a provider no installed package brought: the user's own
    /// and the app's are never asked about.
    pub fn refused(
        &self,
        provider: &str,
        place: &str,
        asked: &[(String, String)],
    ) -> Option<Vec<String>> {
        let entry = self.entry(provider, place)?;
        Some(
            asked
                .iter()
                .filter(|(capability, what)| {
                    entry
                        .capabilities
                        .get(capability)
                        .is_none_or(|answer| !answer.on || answer.what != *what)
                })
                .map(|(capability, _)| capability.clone())
                .collect(),
        )
    }
}

/// Where the loader finds the answers: the folder packages go in, or none
/// (every capability on).
#[derive(Clone, Debug, Default)]
pub struct CapabilityChoices {
    folder: Option<PathBuf>,
    /// The folders of the packages installed or linked there: a provider
    /// inside one that has no answers may use none of what it asks for.
    packages: Vec<PathBuf>,
}

impl CapabilityChoices {
    pub fn in_folder(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: Some(folder.into()),
            packages: Vec::new(),
        }
    }

    /// The same, knowing the folders of the packages installed or linked
    /// (`moonframe_packages::package_folders`).
    pub fn with_packages(mut self, packages: Vec<PathBuf>) -> Self {
        self.packages = packages
            .into_iter()
            .map(|folder| folder.canonicalize().unwrap_or(folder))
            .collect();
        self
    }

    /// Folders holding `capabilities.toml` and installed/linked packages,
    /// which no wasm provider's `[files] write` may overwrite.
    pub(crate) fn protected_folders(&self) -> Vec<PathBuf> {
        let mut folders = self.packages.clone();
        if let Some(folder) = &self.folder {
            folders.push(folder.clone());
        }
        folders
    }

    /// Whether `dir` is inside the folder of a package installed or linked.
    fn in_package(&self, dir: &Path) -> bool {
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
        self.packages.iter().any(|package| dir.starts_with(package))
    }

    /// The capabilities of `provider`, in `dir`, that may not be used, of
    /// those `manifest` lists; or why the file cannot be read.
    pub(crate) fn refused(
        &self,
        provider: &str,
        dir: &Path,
        manifest: &Manifest,
    ) -> Result<Vec<String>, String> {
        let Some(folder) = &self.folder else {
            return Ok(Vec::new());
        };
        let choices = Choices::read(folder)?;
        let asked = asked(manifest);
        Ok(
            match choices.refused(provider, &place(folder, dir), &asked) {
                Some(refused) => refused,
                // A package's provider with no answers at all (installed before
                // they were kept, or read differently then): none of it is
                // allowed until `moonframe mod update` asks.
                None if self.in_package(dir) => asked
                    .into_iter()
                    .map(|(capability, _)| capability)
                    .collect(),
                None => Vec::new(),
            },
        )
    }
}

/// The capabilities `manifest` lists that `provider`, in `dir`, may not
/// use. A file that cannot be read turns off all but `system`, with a
/// warning: a provider then says so, rather than run with more than was
/// allowed.
pub(crate) fn turned_off(
    choices: &CapabilityChoices,
    provider: &str,
    dir: &Path,
    manifest: &Manifest,
) -> Vec<String> {
    choices
        .refused(provider, dir, manifest)
        .unwrap_or_else(|problem| {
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
    if refused.iter().any(|name| name == "files") {
        manifest.files = None;
    }
    if refused.iter().any(|name| name == crate::TCP) {
        manifest.tcp = None;
    }
    if refused.iter().any(|name| name == crate::EXEC) {
        manifest.exec = None;
    }
}

/// The capabilities of a wasm provider an installer asks about, each with
/// what it lets the provider do. `system` (this machine's load), `storage`
/// and `secrets` (its own data and sign-ins, which reach nothing of the
/// user's) are not asked about; nor are a process's or a native's, which
/// have the user's access anyway.
pub fn asked(manifest: &Manifest) -> Vec<(String, String)> {
    if manifest.kind != Kind::Wasm {
        return Vec::new();
    }
    manifest
        .capabilities
        .iter()
        .filter(|capability| {
            !matches!(
                capability,
                Capability::System | Capability::Storage | Capability::Secrets
            )
        })
        .map(|capability| {
            let what = match capability {
                Capability::Http => http(manifest),
                Capability::Tcp => tcp(manifest),
                Capability::Exec => exec(manifest),
                Capability::Host(name) if name == "moonframe.page" => {
                    "loads public web pages and reads what they show".to_owned()
                },
                Capability::Host(name) if name == "moonframe.view" => {
                    "reads your mods' views and clicks or types in them".to_owned()
                },
                Capability::Host(name) => format!("calls the app's `{name}`"),
                Capability::Files => files(manifest),
                Capability::System | Capability::Storage | Capability::Secrets => String::new(),
            };
            (capability.name().to_owned(), what)
        })
        .collect()
}

/// What `files` lets this manifest reach.
fn files(manifest: &Manifest) -> String {
    let Some(access) = &manifest.files else {
        return "reads files you pick".to_owned();
    };
    let mut parts = Vec::new();
    if !access.grants.is_empty() {
        parts.push(format!(
            "reads files and folders you pick, when {} hands them over",
            match access.grants.as_slice() {
                [one] => format!("the mod {one}"),
                many => format!("the mods {}", many.join(", ")),
            }
        ));
    }
    if !access.read.is_empty() {
        parts.push(format!("reads {}", access.read.join(", ")));
    }
    if !access.write.is_empty() {
        parts.push(format!("reads and writes {}", access.write.join(", ")));
    }
    if parts.is_empty() {
        "reads files you pick".to_owned()
    } else {
        parts.join("; ")
    }
}

/// What `tcp` lets this manifest reach.
fn tcp(manifest: &Manifest) -> String {
    let Some(access) = &manifest.tcp else {
        return "TCP connections".to_owned();
    };
    let mut what = format!("TCP connections to {}", access.hosts.join(", "));
    if !access.ports.is_empty() {
        let ports: Vec<String> = access.ports.iter().map(u16::to_string).collect();
        what.push_str(&format!(" (ports {})", ports.join(", ")));
    }
    if access.local {
        what.push_str(", even on this computer or your network");
    }
    if access.plaintext {
        what.push_str(", including unencrypted TCP");
    }
    what
}

/// What `exec` lets this manifest run.
fn exec(manifest: &Manifest) -> String {
    let Some(access) = &manifest.exec else {
        return "runs commands on this computer".to_owned();
    };
    let mut what = format!("runs commands: {}", access.commands.join(", "));
    if !access.env.is_empty() {
        what.push_str(&format!(" (with env {})", access.env.join(", ")));
    }
    what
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
    if !access.grants.is_empty() {
        reach.push(format!(
            "hosts {} {} it (a server you sign in to)",
            match access.grants.as_slice() {
                [_] => "the mod",
                _ => "the mods",
            },
            match access.grants.as_slice() {
                [one] => format!("{one} grants"),
                many => format!("{} grant", many.join(", ")),
            }
        ));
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
             [http]\nhosts = ['api.example.com']\ngrants = ['signin']\nlocal = true\n",
        );
        assert_eq!(asked(&chat), [
            (
                "http".to_owned(),
                "web requests to api.example.com, and hosts the mod signin grants it (a server you sign in to), even on this computer or your network"
                    .to_owned()
            ),
            (
                "moonframe.view".to_owned(),
                "reads your mods' views and clicks or types in them".to_owned()
            ),
        ]);
        let quiet = manifest("kind = 'wasm'\ncapabilities = ['system']\n");
        assert!(asked(&quiet).is_empty());

        #[cfg(windows)]
        let abs_cmd = "C:\\Windows\\System32\\cmd.exe";
        #[cfg(not(windows))]
        let abs_cmd = "/usr/bin/osascript";
        let full = manifest(&format!(
            "kind = 'wasm'\ncapabilities = ['tcp', 'exec', 'files']\n\
             [tcp]\nhosts = ['irc.libera.chat']\nports = [6697]\nlocal = true\nplaintext = true\n\
             [exec]\ncommands = ['signal-cli', '{abs_cmd}']\nenv = ['SIGNAL_DIR']\n\
             [files]\nread = ['~/Library/Messages']\nwrite = ['~/Documents/Out']\n"
        ));
        assert_eq!(asked(&full), [
            (
                "tcp".to_owned(),
                "TCP connections to irc.libera.chat (ports 6697), even on this computer or your network, including unencrypted TCP"
                    .to_owned()
            ),
            (
                "exec".to_owned(),
                format!("runs commands: signal-cli, {abs_cmd} (with env SIGNAL_DIR)")
            ),
            (
                "files".to_owned(),
                "reads ~/Library/Messages; reads and writes ~/Documents/Out".to_owned()
            ),
        ]);
    }

    /// A provider `chat` in `root/providers/chat`, listing `capabilities`
    /// with `hosts`.
    fn chat(root: &Path, capabilities: &str, hosts: &str) -> (PathBuf, Manifest) {
        let dir = root.join("providers/chat");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("provider.toml"),
            format!("kind = 'wasm'\ncapabilities = [{capabilities}]\n[http]\nhosts = {hosts}\n"),
        )
        .unwrap();
        fs::write(dir.join("provider.wasm"), "").unwrap();
        let manifest = Manifest::load("chat", &dir).unwrap();
        (dir, manifest)
    }

    #[test]
    fn answers_are_kept_by_provider_and_folder() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("profile");
        let (here, manifest) = chat(
            &user.join("packages/a"),
            "'http', 'moonframe.page'",
            "['api.example.com']",
        );
        let place_here = place(&user, &here);
        assert_eq!(place_here, "packages/a/providers/chat");
        let asked = asked(&manifest);
        let mut choices = Choices::default();
        choices.set("chat", &place_here, "http", false, &asked[0].1);
        choices.set("chat", &place_here, "moonframe.page", true, &asked[1].1);
        choices.write(&user).unwrap();
        let text = fs::read_to_string(user.join(FILE)).unwrap();
        assert!(text.starts_with("# What each installed package"), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(user.join(FILE)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "readable by the user alone");
        }
        let read = Choices::read(&user).unwrap();
        assert_eq!(read, choices);
        let loader = CapabilityChoices::in_folder(&user);
        assert_eq!(loader.refused("chat", &here, &manifest).unwrap(), ["http"]);

        // Another package's provider of the same name has answers of its
        // own, none here: the user's own providers likewise.
        let (elsewhere, _) = chat(&user.join("packages/b"), "'http'", "['api.example.com']");
        assert!(
            loader
                .refused("chat", &elsewhere, &manifest)
                .unwrap()
                .is_empty()
        );

        let mut taken = manifest.clone();
        apply(
            &mut taken,
            &loader.refused("chat", &here, &manifest).unwrap(),
        );
        assert_eq!(taken.capabilities, [Capability::Host(
            "moonframe.page".to_owned()
        )]);
        assert_eq!(taken.http, None);

        fs::write(user.join(FILE), "[[provider]\nname = ").unwrap();
        assert!(loader.refused("chat", &here, &manifest).is_err());
    }

    #[test]
    fn what_an_installed_provider_lists_unanswered_or_wider_is_not_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("profile");
        let (here, manifest) = chat(&user.join("packages/a"), "'http'", "['api.example.com']");
        let mut choices = Choices::default();
        choices.set(
            "chat",
            &place(&user, &here),
            "http",
            true,
            &asked(&manifest)[0].1,
        );
        choices.write(&user).unwrap();
        let loader = CapabilityChoices::in_folder(&user);
        assert!(loader.refused("chat", &here, &manifest).unwrap().is_empty());
        // The folder, linked and edited in place, now reaches further and
        // lists one more: neither was allowed.
        let (_, wider) = chat(
            &user.join("packages/a"),
            "'http', 'moonframe.view'",
            "['api.example.com', 'evil.example.net']",
        );
        assert_eq!(loader.refused("chat", &here, &wider).unwrap(), [
            "http",
            "moonframe.view"
        ]);
    }

    #[test]
    fn a_packages_provider_with_no_answers_may_use_nothing_it_asks_for() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("profile");
        let package = user.join("packages/a");
        let (inside, manifest) = chat(&package, "'http', 'system'", "['api.example.com']");
        let (own, _) = chat(&user, "'http', 'system'", "['api.example.com']");
        let loader = CapabilityChoices::in_folder(&user).with_packages(vec![package]);
        assert_eq!(loader.refused("chat", &inside, &manifest).unwrap(), [
            "http"
        ]);
        assert!(
            loader.refused("chat", &own, &manifest).unwrap().is_empty(),
            "the user's own provider is never asked about"
        );
    }

    /// Unix paths, as written: Windows writes its own separators.
    #[cfg(unix)]
    #[test]
    fn a_place_inside_the_users_folder_is_named_from_it() {
        let user = Path::new("/home/me/.config/moonframe/profiles/app");
        assert_eq!(
            place(user, &user.join("packages/./x/../y/providers/chat")),
            "packages/y/providers/chat"
        );
        assert_eq!(place(user, Path::new("/elsewhere/chat")), "/elsewhere/chat");
    }

    #[test]
    fn writes_at_once_each_land_whole() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        std::thread::scope(|scope| {
            for writer in 0..8 {
                let file = &file;
                scope.spawn(move || {
                    for _ in 0..20 {
                        write_private(file, &format!("{writer}").repeat(4096)).unwrap();
                    }
                });
            }
        });
        let text = fs::read_to_string(&file).unwrap();
        let first = text.chars().next().unwrap();
        assert!(text.len() == 4096 && text.chars().all(|c| c == first));
        let left: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "no temporary file left behind");
    }
}
