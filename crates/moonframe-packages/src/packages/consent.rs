//! Asking, as a package is installed or updated, whether each of its wasm
//! providers may use each capability it lists (`http`, `moonframe.view`,
//! ...), and keeping the answers in the folder it goes in
//! (`capabilities.toml`), where the app reads them as each provider starts.
//! A package newly installed or linked is asked about in full, whatever
//! was answered before for a provider of the same name. An update asks
//! only about what is new, or what now does more (or other) than was
//! allowed: `http` with other hosts is asked about again.

use {
    super::{Contents, contents::Asking},
    moonframe_providers::Choices,
    std::{
        io::{self, BufRead as _, IsTerminal as _, Write as _},
        path::Path,
        sync::{Mutex, PoisonError},
    },
};

/// The answers given in this command, by provider, capability and what it
/// was asked to allow: what stands for a package an app ships beside it.
static ANSWERED: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());

/// Asks `ask(provider, capability, what it does)` about each capability of
/// `contents` not answered yet in `user`'s file, or answered about other
/// reach than it has now (allowing all with `yes`), and keeps the answers.
pub(super) fn choose(
    contents: &Contents,
    user: &Path,
    yes: bool,
    ask: &mut dyn FnMut(&str, &str, &str) -> Result<bool, String>,
) -> Result<(), String> {
    let mut choices = Choices::read(user)?;
    let mut changed = false;
    for (_, part) in contents.parts() {
        for (provider, asks) in &part.asks {
            let place = moonframe_providers::place(user, &part.at.join("providers").join(provider));
            if !choices.has(provider, &place) {
                choices.note(provider, &place);
                changed = true;
            }
            for (capability, what) in asks {
                let same = choices
                    .get(provider, &place, capability)
                    .is_some_and(|answer| answer.what == *what);
                let key = (
                    format!("{place}\n{provider}"),
                    capability.clone(),
                    what.clone(),
                );
                let stands = match contents.asking {
                    Asking::Update | Asking::Recheck => same,
                    Asking::Fresh => false,
                    Asking::Shipped => {
                        same && ANSWERED
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .contains(&key)
                    },
                };
                if stands {
                    continue;
                }
                let on = yes || ask(provider, capability, what)?;
                choices.set(provider, &place, capability, on, what);
                ANSWERED
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(key);
                changed = true;
            }
        }
    }
    if changed {
        choices.write(user)?;
    }
    Ok(())
}

/// Whether a typed answer allows: `y` or `yes`, nothing else.
fn allows(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Asks in the terminal, a provider at a time; only `y` allows, so Enter
/// alone declines, as the question about a package's code does.
pub(super) fn ask_in_terminal() -> impl FnMut(&str, &str, &str) -> Result<bool, String> {
    let mut last = String::new();
    move |provider, capability, what| {
        if !io::stdin().is_terminal() {
            return Err("declined: pass --yes to allow its providers' capabilities".to_owned());
        }
        let provider = super::printable(provider);
        if provider != last {
            println!("{provider} asks to use:");
            last = provider;
        }
        println!(
            "  {}: {}",
            super::printable(capability),
            super::printable(what)
        );
        print!("  Allow it? [y/N] ");
        let _ = io::stdout().flush();
        let mut answer = String::new();
        io::stdin()
            .lock()
            .read_line(&mut answer)
            .map_err(|error| error.to_string())?;
        Ok(allows(&answer))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use {
        super::*,
        moonframe_providers::{CAPABILITIES_FILE, place},
        std::fs,
    };

    /// A package with one wasm provider, `chat`, listing `capabilities`,
    /// at `folder`.
    fn package(folder: &Path, capabilities: &str) -> Contents {
        write(folder, capabilities, "['api.example.com']")
    }

    fn write(folder: &Path, capabilities: &str, hosts: &str) -> Contents {
        let dir = folder.join("providers/chat");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("provider.toml"),
            if capabilities.contains("'http'") {
                format!("kind = 'wasm'\ncapabilities = [{capabilities}]\n[http]\nhosts = {hosts}\n")
            } else {
                format!("kind = 'wasm'\ncapabilities = [{capabilities}]\n")
            },
        )
        .unwrap();
        fs::write(dir.join("Cargo.toml"), "[package]\nname = 'chat'\n").unwrap();
        let mut contents = Contents::read(folder, "chat").unwrap();
        contents.placed(folder);
        contents
    }

    /// Where `contents`' provider is, as `user`'s answers name it.
    fn at(user: &Path, contents: &Contents) -> String {
        place(user, &contents.at.join("providers/chat"))
    }

    /// What `contents`' provider may not use, as `user`'s answers stand.
    fn refused(user: &Path, contents: &Contents) -> Vec<String> {
        Choices::read(user)
            .unwrap()
            .refused("chat", &at(user, contents), &contents.asks[0].1)
            .unwrap()
    }

    fn on(user: &Path, contents: &Contents, capability: &str) -> Option<bool> {
        Choices::read(user)
            .unwrap()
            .get("chat", &at(user, contents), capability)
            .map(|answer| answer.on)
    }

    #[test]
    fn each_capability_is_asked_about_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (source, user) = (dir.path().join("source"), dir.path().join("profile"));
        let contents = package(&source, "'system', 'http', 'moonframe.view'");
        assert_eq!(contents.asks[0].0, "chat");
        let mut asked = Vec::new();
        choose(
            &contents,
            &user,
            false,
            &mut |provider, capability, what| {
                asked.push(format!("{provider} {capability}: {what}"));
                Ok(capability == "moonframe.view")
            },
        )
        .unwrap();
        assert_eq!(asked, [
            "chat http: web requests to api.example.com",
            "chat moonframe.view: reads your mods' views and clicks or types in them",
        ]);
        assert_eq!(refused(&user, &contents), ["http"]);
        assert_eq!(on(&user, &contents, "moonframe.view"), Some(true));

        // An update asks only about what is new.
        let updated = package(&source, "'http', 'moonframe.view', 'moonframe.page'");
        let mut asked = Vec::new();
        choose(&updated, &user, false, &mut |_, capability, _| {
            asked.push(capability.to_owned());
            Ok(true)
        })
        .unwrap();
        assert_eq!(asked, ["moonframe.page"]);
        assert_eq!(refused(&user, &updated), ["http"]);

        // One that now reaches more is asked about again.
        let wider = write(
            &source,
            "'http', 'moonframe.view', 'moonframe.page'",
            "['api.example.com', 'evil.example.net']",
        );
        let mut asked = Vec::new();
        choose(&wider, &user, false, &mut |_, capability, what| {
            asked.push(format!("{capability}: {what}"));
            Ok(false)
        })
        .unwrap();
        assert_eq!(asked, [
            "http: web requests to api.example.com, evil.example.net"
        ]);

        // A refusal to answer installs nothing new.
        let declined = choose(
            &package(&source, "'http'"),
            &dir.path().join("other"),
            false,
            &mut |_, _, _| Err("declined".to_owned()),
        );
        assert_eq!(declined, Err("declined".to_owned()));
        assert!(!dir.path().join("other").join(CAPABILITIES_FILE).exists());
    }

    #[test]
    fn same_named_providers_of_two_packages_keep_their_own_answers() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("profile");
        let first = package(&user.join("packages/a"), "'http'");
        choose(&first, &user, false, &mut |_, _, _| Ok(true)).unwrap();
        // Another package's provider of the same name, reaching the same.
        let mut other = package(&user.join("packages/b"), "'http'");
        other.asking = Asking::Fresh;
        let mut asked = 0;
        choose(&other, &user, false, &mut |_, _, _| {
            asked += 1;
            Ok(false)
        })
        .unwrap();
        assert_eq!(asked, 1);
        assert_eq!(refused(&user, &other), ["http"]);
        assert!(refused(&user, &first).is_empty(), "the first keeps its own");
    }

    #[test]
    fn a_package_shipped_beside_an_app_is_not_asked_about_twice() {
        let dir = tempfile::tempdir().unwrap();
        let (source, user) = (dir.path().join("shared"), dir.path().join("profile"));
        let shipped = package(&source, "'http'");
        // The app's approval asked about it.
        choose(&shipped, &user, false, &mut |_, _, _| Ok(true)).unwrap();
        let linked = super::super::link_shipped(&user, source.to_str().unwrap(), &|contents| {
            assert_eq!(contents.asking, Asking::Shipped);
            choose(contents, &user, false, &mut |_, _, _| panic!("asked again"))
        });
        assert!(linked.is_ok(), "{linked:?}");
    }

    #[test]
    fn a_shipped_package_is_asked_what_no_approval_in_this_command_answered() {
        let dir = tempfile::tempdir().unwrap();
        let (source, user) = (dir.path().join("shared"), dir.path().join("profile"));
        // A hosts line no other test uses, answered in an earlier command.
        let shipped = write(&source, "'http'", "['only-shipped.example.com']");
        let mut earlier = Choices::default();
        earlier.set(
            "chat",
            &at(&user, &shipped),
            "http",
            true,
            &shipped.asks[0].1[0].1,
        );
        earlier.write(&user).unwrap();
        let asked = std::cell::Cell::new(0);
        super::super::link_shipped(&user, source.to_str().unwrap(), &|contents| {
            choose(contents, &user, false, &mut |_, _, _| {
                asked.set(asked.get() + 1);
                Ok(false)
            })
        })
        .unwrap();
        assert_eq!(asked.get(), 1);
        assert_eq!(refused(&user, &shipped), ["http"]);
    }

    #[test]
    fn an_update_checks_a_linked_folders_capabilities_again() {
        let dir = tempfile::tempdir().unwrap();
        let (source, user) = (dir.path().join("linked"), dir.path().join("profile"));
        package(&source, "'http'");
        super::super::link(&user, source.to_str().unwrap(), &|contents| {
            choose(contents, &user, false, &mut |_, _, _| Ok(true))
        })
        .unwrap();
        // Edited in place: it now reaches another host too.
        write(&source, "'http'", "['api.example.com', 'evil.example.net']");
        let asked = std::cell::Cell::new(0);
        let updated = super::super::update(&user, None, &|contents| {
            assert_eq!(contents.asking, Asking::Recheck);
            choose(contents, &user, false, &mut |_, _, _| {
                asked.set(asked.get() + 1);
                Ok(false)
            })
        })
        .unwrap();
        assert!(
            matches!(updated[0].1, Ok(super::super::Updated::Linked)),
            "{updated:?}"
        );
        assert_eq!(asked.get(), 1);
    }

    #[test]
    fn a_capability_only_the_host_knows_is_asked_about_too() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("pkg");
        let provider = folder.join("providers/chat");
        fs::create_dir_all(&provider).unwrap();
        fs::write(
            provider.join("provider.toml"),
            "kind = 'wasm'\ncapabilities = ['acme.entities']\n",
        )
        .unwrap();
        fs::write(provider.join("Cargo.toml"), "[package]\nname = 'chat'\n").unwrap();
        let contents = Contents::read(&folder, "pkg").unwrap();
        assert_eq!(contents.asks, [("chat".to_owned(), vec![(
            "acme.entities".to_owned(),
            "calls the app's `acme.entities`".to_owned()
        )])]);
    }

    #[test]
    fn only_yes_allows_and_enter_declines() {
        for (typed, allowed) in [
            ("y\n", true),
            ("Yes\n", true),
            ("\n", false),
            ("", false),
            ("n\n", false),
            ("sure\n", false),
        ] {
            assert_eq!(allows(typed), allowed, "{typed:?}");
        }
    }

    #[test]
    fn yes_allows_every_capability_without_asking() {
        let dir = tempfile::tempdir().unwrap();
        let (source, user) = (dir.path().join("source"), dir.path().join("profile"));
        let contents = package(&source, "'http'");
        choose(&contents, &user, true, &mut |_, _, _| panic!("asked")).unwrap();
        assert_eq!(on(&user, &contents, "http"), Some(true));
        // A provider that asks for nothing yet is still noted: what it
        // lists later, unanswered, is off.
        let quiet = package(&dir.path().join("quiet"), "'system'");
        let none = dir.path().join("none");
        choose(&quiet, &none, false, &mut |_, _, _| panic!("asked")).unwrap();
        let later = package(&dir.path().join("quiet"), "'http'");
        assert_eq!(refused(&none, &later), ["http"]);
    }
}
