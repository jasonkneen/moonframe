//! `moonframe variants`: several versions of a whole app, drawn as the
//! real app (its providers, data and window size) and shown side by side,
//! as a browser shows all its tabs, so the user can compare and pick one.
//!
//! A variants folder holds `variants.toml` and one folder per variant
//! (`a/`, `b/`, ...) with only the files that variant changes, laid out
//! like the app's folder; a variant may also run another checkout's app
//! folder or build, to compare branches. Each is drawn by a run of the app
//! of its own (see `child`), with nothing of the user's state, into
//! `shots/`, shown on a page for Sheprd or a browser, or in a Variants tab
//! of the user's window.

mod apply;
mod child;
mod grid;
mod live;
mod page;
mod runs;
mod spec;
mod windows;

pub(crate) use {
    child::{Child, dark_asked, hidden, running, size_asked, title},
    grid::MIN_ZOOM,
    windows::{Step, VariantZoom, live, next_zoom, place, share_zoom, start},
};
use {
    moonframe_core::Roots,
    runs::{Base, Shot},
    spec::{Spec, Variant},
    std::{
        path::{Path, PathBuf},
        process::ExitCode,
        time::{Duration, SystemTime},
    },
};

/// The words `moonframe variants` takes first.
pub(crate) const COMMANDS: &[&str] = &[
    "apply", "check", "close", "draw", "help", "new", "open", "page", "show", "try", "watch",
];

const USAGE: &str = "\
Usage: moonframe variants new DIR [--count N] [--ask TEXT]
                                    start a variants folder: variants.toml and a/,
                                    the app as it is
       moonframe variants show DIR [--only b,c]
                                    open every variant live, the real app in a
                                    window of its own, all in a grid over the
                                    screen, each zoomed out to show all of it
       moonframe variants check DIR
                                    load each variant as the app would, and say
                                    what is wrong with it
       moonframe variants draw DIR [--light | --dark] [--only b,c] [--jobs N]
                                    run the app as each variant, hidden, and draw
                                    it to DIR/shots/b.png, b-dark.png, ...
       moonframe variants page DIR [--open] [draw options]
                                    draw, then write DIR/shots/index.html, every
                                    variant in a grid (--open shows it in Sheprd)
       moonframe variants open DIR [draw options]
                                    draw, then show them in a Variants tab of
                                    the window
       moonframe variants watch DIR [draw options]
                                    draw again each variant whose files change;
                                    an open page and the tab follow
       moonframe variants try DIR LETTER
                                    open one variant live, in a window of its own
       moonframe variants apply DIR LETTER [--into FOLDER] [--dry-run]
                                    copy the variant's files over the app's
       moonframe variants close     close the live windows and the Variants tab

DIR holds variants.toml (ask, size, and one [[variant]] per version: name,
note, folder, app, binary) and a folder per variant with only the files it
changes, laid out like the app's folder. Put --profile and --user before
`variants`; each variant runs that app.";

/// Runs `moonframe variants <words>` over the app's `roots`, with `own` the
/// user's (or the profile's) folder.
pub(crate) fn run(roots: &Roots, own: Option<&Path>, words: &[String]) -> ExitCode {
    match command(roots, own, words) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        },
    }
}

fn command(roots: &Roots, own: Option<&Path>, words: &[String]) -> Result<(), String> {
    if words
        .iter()
        .any(|word| word == "--profile" || word == "--user")
    {
        return Err(
            "--profile and --user go before `variants`: moonframe --profile NAME variants ..."
                .to_owned(),
        );
    }
    let base = || Base::from_words(std::env::args().skip(1)).map(|base| base.quieting(own));
    match words {
        [command] if command == "help" => {
            println!("{USAGE}");
            Ok(())
        },
        [command] if command == "close" => {
            let closed = windows::close(None);
            if closed > 0 {
                println!("closed {closed} live window(s)");
            }
            live::close(own)
        },
        [command, dir, rest @ ..] if command == "show" => {
            let spec = Spec::read(Path::new(dir))?;
            let flags = Flags::read(rest, false)?;
            if let Some(only) = &flags.only {
                for letter in only {
                    spec.variant(letter)?;
                }
            }
            let wanted: Vec<&Variant> = spec
                .variants
                .iter()
                .filter(|variant| flags.wants(variant))
                .collect();
            windows::show(&base()?, &spec, &wanted)
        },
        [command, dir, rest @ ..] if command == "new" => new(Path::new(dir), rest),
        [command, dir] if command == "check" => check(&base()?, &Spec::read(Path::new(dir))?),
        [command, dir, rest @ ..] if command == "draw" => {
            let spec = Spec::read(Path::new(dir))?;
            draw(&base()?, &spec, &Flags::read(rest, false)?).map(|_| ())
        },
        [command, dir, rest @ ..] if command == "page" => {
            let spec = Spec::read(Path::new(dir))?;
            let flags = Flags::read(rest, true)?;
            draw(&base()?, &spec, &flags)?;
            let page = show_page(&spec)?;
            println!("page: {}", page.display());
            if flags.open {
                show_in_sheprd(&page)?;
            }
            Ok(())
        },
        [command, dir, rest @ ..] if command == "open" => {
            let spec = Spec::read(Path::new(dir))?;
            draw(&base()?, &spec, &Flags::read(rest, false)?)?;
            show_page(&spec)?;
            let file = live::open(&spec, own, &round())?;
            println!(
                "open: a Variants tab shows {} ({})",
                spec.dir.display(),
                file.display()
            );
            Ok(())
        },
        [command, dir, rest @ ..] if command == "watch" => {
            watch(&base()?, Path::new(dir), own, &Flags::read(rest, false)?)
        },
        [command, dir, letter] if command == "try" => {
            let spec = Spec::read(Path::new(dir))?;
            try_live(&base()?, &spec, letter)
        },
        [command, dir, letter, rest @ ..] if command == "apply" => {
            let spec = Spec::read(Path::new(dir))?;
            let (into, dry) = apply_flags(rest)?;
            apply::apply(roots, spec.variant(letter)?, into.as_deref(), dry)
        },
        _ => Err(USAGE.to_owned()),
    }
}

/// A short name for the variants folder `dir`, for its cached files.
pub(crate) fn folder_key(dir: &Path) -> String {
    // FNV-1a: stable across runs, unlike the standard hasher.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in dir.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// New on each call: names a round of pictures.
fn round() -> String {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{:x}", now.as_millis())
}

/// What `draw`, `page`, `open` and `watch` take.
struct Flags {
    looks: Vec<&'static str>,
    only: Option<Vec<String>>,
    jobs: usize,
    open: bool,
}

impl Flags {
    fn read(rest: &[String], page: bool) -> Result<Self, String> {
        let mut flags = Self {
            looks: vec!["light", "dark"],
            only: None,
            jobs: std::thread::available_parallelism()
                .map_or(2, |count| (count.get() / 2).clamp(1, 4)),
            open: false,
        };
        let mut words = rest.iter();
        while let Some(word) = words.next() {
            match word.as_str() {
                "--light" => flags.looks = vec!["light"],
                "--dark" => flags.looks = vec!["dark"],
                "--only" => {
                    let letters = words.next().ok_or("--only needs letters, such as b,c")?;
                    flags.only = Some(
                        letters
                            .split(',')
                            .map(|letter| letter.trim().to_lowercase())
                            .collect(),
                    );
                },
                "--jobs" => {
                    let jobs = words.next().and_then(|jobs| jobs.parse().ok());
                    flags.jobs = jobs
                        .filter(|jobs| (1..=16).contains(jobs))
                        .ok_or("--jobs takes 1 to 16")?;
                },
                "--open" if page => flags.open = true,
                other => return Err(format!("unexpected argument: {other}\n\n{USAGE}")),
            }
        }
        Ok(flags)
    }

    fn wants(&self, variant: &Variant) -> bool {
        self.only
            .as_ref()
            .is_none_or(|only| only.contains(&variant.key()))
    }
}

fn apply_flags(rest: &[String]) -> Result<(Option<PathBuf>, bool), String> {
    let (mut into, mut dry) = (None, false);
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--into" => into = Some(PathBuf::from(words.next().ok_or("--into needs a folder")?)),
            "--dry-run" => dry = true,
            other => return Err(format!("unexpected argument: {other}\n\n{USAGE}")),
        }
    }
    Ok((into, dry))
}

/// `variants new DIR`: the file, and a folder per variant.
fn new(dir: &Path, rest: &[String]) -> Result<(), String> {
    let (mut count, mut ask) = (2, None);
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--count" => {
                count = words
                    .next()
                    .and_then(|count| count.parse().ok())
                    .filter(|count| (1..=26).contains(count))
                    .ok_or("--count takes 1 to 26")?;
            },
            "--ask" => ask = Some(words.next().ok_or("--ask needs the request")?.clone()),
            other => return Err(format!("unexpected argument: {other}\n\n{USAGE}")),
        }
    }
    let file = dir.join(spec::FILE);
    if file.exists() {
        return Err(format!("{} is there already", file.display()));
    }
    std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let ask = ask.unwrap_or_else(|| "what to compare".to_owned());
    std::fs::write(&file, spec::template(&ask, count))
        .map_err(|error| format!("{}: {error}", file.display()))?;
    for letter in ('a'..='z').take(count) {
        let folder = dir.join(letter.to_string());
        std::fs::create_dir_all(&folder)
            .map_err(|error| format!("{}: {error}", folder.display()))?;
    }
    println!(
        "new: {} with {count} variants; put each one's changed files in its folder",
        file.display()
    );
    Ok(())
}

/// Each variant's problems, past the ones every variant has (the app's
/// own, which no variant brought).
fn check(base: &Base, spec: &Spec) -> Result<(), String> {
    let mut reports = Vec::new();
    for variant in &spec.variants {
        reports.push((variant, runs::check(base, spec, variant)?));
    }
    let shared: Vec<String> = match reports.split_first() {
        Some(((_, first), rest)) if !rest.is_empty() => first
            .iter()
            .filter(|line| rest.iter().all(|(_, other)| other.contains(line)))
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    let mut broken = 0;
    for line in &shared {
        eprintln!("every variant: {line}");
    }
    for (variant, problems) in &reports {
        let own: Vec<&String> = problems
            .iter()
            .filter(|line| !shared.contains(line))
            .collect();
        if own.is_empty() {
            println!("{} {}: ok", variant.letter, variant.name);
            continue;
        }
        broken += 1;
        for line in own {
            eprintln!("{} {}: {line}", variant.letter, variant.name);
        }
    }
    match (broken, shared.is_empty()) {
        (0, true) => Ok(()),
        (0, false) => Err("the app itself has problems (listed for every variant)".to_owned()),
        (count, _) => Err(format!("{count} variant(s) to fix first")),
    }
}

/// Draws the variants `flags` picks; fails if any could not be drawn,
/// after drawing the rest.
fn draw(base: &Base, spec: &Spec, flags: &Flags) -> Result<(), String> {
    if !cfg!(feature = "capture") && spec.variants.iter().all(|variant| variant.binary.is_none()) {
        return Err(
            "this build draws no pictures: in the moonframe repository run `just variants ...` \
             (a build with the `capture` feature)"
                .to_owned(),
        );
    }
    if let Some(only) = &flags.only {
        for letter in only {
            spec.variant(letter)?;
        }
    }
    let out = spec.shots();
    std::fs::create_dir_all(&out).map_err(|error| format!("{}: {error}", out.display()))?;
    let shots: Vec<Shot<'_>> = spec
        .variants
        .iter()
        .filter(|variant| flags.wants(variant))
        .flat_map(|variant| {
            let out = &out;
            flags.looks.iter().map(move |look| Shot {
                variant,
                look,
                png: out.join(runs::png_name(variant, look)),
            })
        })
        .collect();
    let failures = runs::draw_all(base, spec, &shots, flags.jobs);
    for failure in &failures {
        eprintln!("{failure}");
    }
    match failures.len() {
        0 => Ok(()),
        count => Err(format!("{count} picture(s) could not be drawn")),
    }
}

/// Writes the page over what is drawn in `shots/` now.
fn show_page(spec: &Spec) -> Result<PathBuf, String> {
    let out = spec.shots();
    let drawn = |variant: &Variant, look: &str| {
        let name = runs::png_name(variant, look);
        out.join(&name).is_file().then_some(name)
    };
    let tiles: Vec<page::Tile> = spec
        .variants
        .iter()
        .map(|variant| page::Tile {
            letter: variant.letter,
            key: variant.key(),
            name: variant.name.clone(),
            note: variant.note.clone(),
            light: drawn(variant, "light"),
            dark: drawn(variant, "dark"),
        })
        .collect();
    page::write(spec, &tiles, &round())
}

/// Opens `page` in a Sheprd browser tab beside the agent's terminal: with
/// the CLI Sheprd puts in Herdr panes, else the app's own (a chat of
/// Sheprd's runs with a shim that shows no files).
fn show_in_sheprd(page: &Path) -> Result<(), String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let tools = [
        home.join(".local/state/herdr/gpui/bin/herdr-gpui"),
        PathBuf::from("/Applications/Sheprd.app/Contents/MacOS/sheprd"),
    ];
    let mut tried = false;
    for tool in tools.iter().filter(|tool| tool.is_file()) {
        tried = true;
        let opened = std::process::Command::new(tool)
            .args(["browser", "open"])
            .arg(page)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if opened {
            println!("opened {} in a Sheprd tab", page.display());
            return Ok(());
        }
    }
    Err(match tried {
        true => format!(
            "Sheprd could not open {}: open it in a browser",
            page.display()
        ),
        false => format!(
            "Sheprd is not installed here: open {} in a browser",
            page.display()
        ),
    })
}

/// `variants try DIR LETTER`.
fn try_live(base: &Base, spec: &Spec, letter: &str) -> Result<(), String> {
    let variant = spec.variant(letter)?;
    let state = crate::paths::cache()
        .join("variants")
        .join(folder_key(&spec.dir))
        .join(variant.key());
    let id = runs::try_live(base, spec, variant, &state)?;
    println!(
        "try: variant {} ({}) opens in a window of its own (process {id}); edits to its folder show live",
        variant.letter, variant.name
    );
    Ok(())
}

/// What a variant's files look like now: their count and newest change.
fn fingerprint(variant: &Variant) -> (usize, Option<SystemTime>) {
    let mut count = 0;
    let mut newest = None;
    let mut folders: Vec<PathBuf> = [Some(variant.folder.clone()), variant.app.clone()]
        .into_iter()
        .flatten()
        .collect();
    while let Some(folder) = folders.pop() {
        let Ok(listing) = std::fs::read_dir(&folder) else {
            continue;
        };
        for item in listing.flatten() {
            let name = item.file_name();
            if name.to_string_lossy().starts_with('.') || name == "target" {
                continue;
            }
            let path = item.path();
            if path.is_dir() {
                folders.push(path);
            } else if let Ok(changed) = item.metadata().and_then(|metadata| metadata.modified()) {
                count += 1;
                newest = newest.max(Some(changed));
            }
        }
    }
    (count, newest)
}

/// `variants watch DIR`: draws everything once, then again whatever
/// changes, until stopped.
fn watch(base: &Base, dir: &Path, own: Option<&Path>, flags: &Flags) -> Result<(), String> {
    let tab = live::mod_file(own).ok().filter(|file| file.is_file());
    let refresh = |spec: &Spec| -> Result<(), String> {
        show_page(spec)?;
        if tab.is_some() {
            live::open(spec, own, &round())?;
        }
        Ok(())
    };
    let mut spec = Spec::read(dir)?;
    let modified = |path: &Path| {
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
    };
    let mut file_seen = modified(&dir.join(spec::FILE));
    let mut seen: Vec<_> = spec.variants.iter().map(fingerprint).collect();
    if let Err(problem) = draw(base, &spec, flags) {
        eprintln!("{problem}");
    }
    refresh(&spec)?;
    println!(
        "watching {}: edit a variant's files and it is drawn again (Ctrl-C stops)",
        spec.dir.display()
    );
    loop {
        std::thread::sleep(Duration::from_millis(700));
        let file_now = modified(&dir.join(spec::FILE));
        let changed: Vec<String> = if file_now != file_seen {
            file_seen = file_now;
            match Spec::read(dir) {
                Ok(read) => spec = read,
                Err(problem) => {
                    eprintln!("{problem}");
                    continue;
                },
            }
            seen = spec.variants.iter().map(fingerprint).collect();
            spec.variants.iter().map(Variant::key).collect()
        } else {
            let now: Vec<_> = spec.variants.iter().map(fingerprint).collect();
            let changed = spec
                .variants
                .iter()
                .zip(seen.iter().zip(&now))
                .filter(|(_, (before, after))| before != after)
                .map(|(variant, _)| variant.key())
                .collect();
            seen = now;
            changed
        };
        if changed.is_empty() {
            continue;
        }
        println!("drawing {} again", changed.join(", "));
        let only = Flags {
            looks: flags.looks.clone(),
            only: Some(changed),
            jobs: flags.jobs,
            open: false,
        };
        if let Err(problem) = draw(base, &spec, &only) {
            eprintln!("{problem}");
        }
        if let Err(problem) = refresh(&spec) {
            eprintln!("{problem}");
        }
    }
}

/// `app:variants` from a mod: opens a variant live, as `variants try`
/// does. Only in Developer Mode, only from the Variants tab's own mod
/// (`from`), only for the folder `moonframe variants open` wrote that mod
/// for in the user's folder `own`, and never a variant that runs another
/// build or app folder: those start with `moonframe variants try`, which
/// the user (or their agent) runs.
pub(crate) fn try_from_window(
    from: &str,
    dir: &str,
    letter: &str,
    own: Option<&Path>,
) -> Result<(), String> {
    if crate::release() {
        return Err("variants open only in Developer Mode".to_owned());
    }
    if from != "variants" && !from.starts_with("variants#") {
        return Err("only the Variants tab opens variants".to_owned());
    }
    if !live::wrote_for(own, Path::new(dir)) {
        return Err(format!(
            "{dir} is not the variants folder the Variants tab shows"
        ));
    }
    let spec = Spec::read(Path::new(dir))?;
    let variant = spec.variant(letter)?;
    if variant.binary.is_some() || variant.app.is_some() {
        return Err(format!(
            "variant {} runs another checkout: open it with `moonframe variants try {dir} {}`",
            variant.letter,
            variant.key()
        ));
    }
    let base = Base::from_words(std::env::args().skip(1))?.quieting(own);
    try_live(&base, &spec, letter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_keys_are_stable_and_distinct() {
        assert_eq!(folder_key(Path::new("/a")), folder_key(Path::new("/a")));
        assert_ne!(folder_key(Path::new("/a")), folder_key(Path::new("/b")));
    }

    #[test]
    fn flags_pick_looks_letters_and_jobs() -> Result<(), String> {
        let words = ["--dark", "--only", "B, c", "--jobs", "3"].map(str::to_owned);
        let flags = Flags::read(&words, false)?;
        assert_eq!(flags.looks, vec!["dark"]);
        assert_eq!(flags.only, Some(vec!["b".to_owned(), "c".to_owned()]));
        assert_eq!(flags.jobs, 3);
        assert!(Flags::read(&["--open".to_owned()], false).is_err());
        assert!(Flags::read(&["--open".to_owned()], true)?.open);
        assert!(Flags::read(&["--jobs".to_owned(), "99".to_owned()], false).is_err());
        Ok(())
    }

    #[test]
    fn new_makes_a_folder_that_reads_back() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let target = dir.path().join("bar.variants");
        let words = ["--count", "3", "--ask", "a busier bar"].map(str::to_owned);
        new(&target, &words)?;
        let spec = Spec::read(&target)?;
        assert_eq!(spec.variants.len(), 3);
        assert!(target.join("c").is_dir());
        assert!(new(&target, &[]).is_err(), "never over an existing one");
        Ok(())
    }
}
