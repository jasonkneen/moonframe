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
            for (capability, what) in asks {
                let same = choices
                    .get(provider, capability)
                    .is_some_and(|answer| answer.what == *what);
                let key = (provider.clone(), capability.clone(), what.clone());
                let stands = match contents.asking {
                    Asking::Update => same,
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
                choices.set(provider, capability, on, what);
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

/// Asks in the terminal, a provider at a time; Enter allows.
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
        print!("  Allow it? [Y/n] ");
        let _ = io::stdout().flush();
        let mut answer = String::new();
        io::stdin()
            .lock()
            .read_line(&mut answer)
            .map_err(|error| error.to_string())?;
        Ok(!matches!(
            answer.trim().to_ascii_lowercase().as_str(),
            "n" | "no"
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use {super::*, moonframe_providers::CAPABILITIES_FILE, std::fs};

    /// A package with one wasm provider, `chat`, listing `capabilities`.
    fn package(folder: &Path, capabilities: &str) -> Contents {
        write(folder, capabilities, "['api.example.com']")
    }

    fn write(folder: &Path, capabilities: &str, hosts: &str) -> Contents {
        let dir = folder.join("providers/chat");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("provider.toml"),
            format!("kind = 'wasm'\ncapabilities = [{capabilities}]\n[http]\nhosts = {hosts}\n"),
        )
        .unwrap();
        fs::write(dir.join("Cargo.toml"), "[package]\nname = 'chat'\n").unwrap();
        Contents::read(folder, "chat").unwrap()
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
        let choices = Choices::read(&user).unwrap();
        assert_eq!(choices.refused("chat"), ["http"]);
        assert_eq!(
            choices
                .get("chat", "moonframe.view")
                .map(|answer| answer.on),
            Some(true)
        );

        // An update asks only about what is new.
        let updated = package(&source, "'http', 'moonframe.view', 'moonframe.page'");
        let mut asked = Vec::new();
        choose(&updated, &user, false, &mut |_, capability, _| {
            asked.push(capability.to_owned());
            Ok(true)
        })
        .unwrap();
        assert_eq!(asked, ["moonframe.page"]);
        assert_eq!(Choices::read(&user).unwrap().refused("chat"), ["http"]);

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
    fn a_new_install_is_asked_about_whatever_was_answered_before() {
        let dir = tempfile::tempdir().unwrap();
        let (source, user) = (dir.path().join("source"), dir.path().join("profile"));
        choose(&package(&source, "'http'"), &user, false, &mut |_, _, _| {
            Ok(true)
        })
        .unwrap();
        // Another package's provider of the same name, reaching the same.
        let mut other = package(&dir.path().join("other"), "'http'");
        other.asking = Asking::Fresh;
        let mut asked = 0;
        choose(&other, &user, false, &mut |_, _, _| {
            asked += 1;
            Ok(false)
        })
        .unwrap();
        assert_eq!(asked, 1);
        assert_eq!(Choices::read(&user).unwrap().refused("chat"), ["http"]);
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
        // A hosts line no other test uses: answered for another package of
        // the same provider name, in an earlier command.
        let shipped = write(&source, "'http'", "['only-shipped.example.com']");
        let (_, asks) = &shipped.asks[0];
        let mut earlier = Choices::default();
        earlier.set("chat", "http", true, &asks[0].1);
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
        assert_eq!(Choices::read(&user).unwrap().refused("chat"), ["http"]);
    }

    #[test]
    fn yes_allows_every_capability_without_asking() {
        let dir = tempfile::tempdir().unwrap();
        let (source, user) = (dir.path().join("source"), dir.path().join("profile"));
        let contents = package(&source, "'http'");
        choose(&contents, &user, true, &mut |_, _, _| panic!("asked")).unwrap();
        let choices = Choices::read(&user).unwrap();
        assert_eq!(
            choices.get("chat", "http").map(|answer| answer.on),
            Some(true)
        );
        // Nothing to ask leaves no file.
        let quiet = package(&dir.path().join("quiet"), "'system'");
        let none = dir.path().join("none");
        choose(&quiet, &none, false, &mut |_, _, _| panic!("asked")).unwrap();
        assert!(!none.join(CAPABILITIES_FILE).exists());
    }
}
