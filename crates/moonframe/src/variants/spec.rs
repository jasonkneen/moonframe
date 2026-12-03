//! `variants.toml`: what the user asked for, the size to draw at, and each
//! variant in order: its name, its note, the folder of files it changes,
//! and, to compare checkouts, another app folder or binary to run.
//!
//! ```toml
//! ask = "a busier status bar"
//! size = [1280, 800]
//!
//! [[variant]]
//! name = "Now"
//! note = "Today's app, for comparison."
//!
//! [[variant]]
//! name = "Pills"
//! note = "Each value in a pill."
//! # folder = "b"   (the default: the variant's letter)
//!
//! [[variant]]
//! name = "Branch feat/x"
//! app = "../../worktree-x/app"
//! ```

use {
    serde::Deserialize,
    std::path::{Path, PathBuf},
};

/// The file a variants folder holds.
pub(super) const FILE: &str = "variants.toml";
/// The window's size when the file names none.
const SIZE: (f32, f32) = (1280., 800.);
/// How long a run waits before it is drawn, for providers to answer.
const DELAY_MS: u64 = 2500;
/// More than this many is not a choice any more.
const MAX: usize = 26;

/// A variants folder, read.
#[derive(Clone, Debug)]
pub(super) struct Spec {
    /// The variants folder itself, absolute.
    pub(super) dir: PathBuf,
    pub(super) ask: Option<String>,
    pub(super) size: (f32, f32),
    pub(super) delay_ms: u64,
    pub(super) variants: Vec<Variant>,
}

/// One version of the app.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Variant {
    /// `A`, `B`, ... by position.
    pub(super) letter: char,
    pub(super) name: String,
    pub(super) note: Option<String>,
    /// The files it changes, laid out like the app's folder; absent or
    /// empty for the app as it is.
    pub(super) folder: PathBuf,
    /// Another checkout's app folder, read in place of the app's own.
    pub(super) app: Option<PathBuf>,
    /// Another build of Moonframe to run it with (another checkout's
    /// `target/debug/moonframe`); it must know `--variant-overlay`.
    pub(super) binary: Option<PathBuf>,
}

impl Variant {
    /// `a`, `b`, ...: its folder's and its pictures' names.
    pub(super) fn key(&self) -> String {
        self.letter.to_ascii_lowercase().to_string()
    }

    /// Its overlay, when the folder is there to lay over the app.
    pub(super) fn overlay(&self) -> Option<&Path> {
        Some(self.folder.as_path()).filter(|folder| folder.is_dir())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    ask: Option<String>,
    size: Option<[f32; 2]>,
    delay: Option<u64>,
    #[serde(default, rename = "variant")]
    variants: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    note: Option<String>,
    folder: Option<String>,
    app: Option<String>,
    binary: Option<String>,
}

impl Spec {
    /// Reads `dir/variants.toml`.
    pub(super) fn read(dir: &Path) -> Result<Self, String> {
        let dir = std::path::absolute(dir).map_err(|error| error.to_string())?;
        let path = dir.join(FILE);
        let text = std::fs::read_to_string(&path).map_err(|error| {
            format!(
                "{}: {error} (a variants folder holds a {FILE}; `moonframe variants new DIR` makes one)",
                path.display()
            )
        })?;
        Self::parse(&dir, &text).map_err(|error| format!("{}: {error}", path.display()))
    }

    fn parse(dir: &Path, text: &str) -> Result<Self, String> {
        let file: File = toml::from_str(text).map_err(|error| error.to_string())?;
        if file.variants.is_empty() {
            return Err("no [[variant]] listed: add one table per version".to_owned());
        }
        if file.variants.len() > MAX {
            return Err(format!("{} variants: at most {MAX}", file.variants.len()));
        }
        let size = match file.size {
            Some([width, height])
                if (320. ..=4096.).contains(&width) && (240. ..=4096.).contains(&height) =>
            {
                (width, height)
            },
            Some(_) => return Err("size is [width, height], each 240 to 4096 points".to_owned()),
            None => SIZE,
        };
        let resolve = |path: &str| -> PathBuf {
            let path = Path::new(path);
            match path.strip_prefix("~") {
                Ok(rest) => std::env::home_dir().unwrap_or_default().join(rest),
                Err(_) => dir.join(path),
            }
        };
        let variants = file
            .variants
            .into_iter()
            .zip('A'..='Z')
            .map(|(entry, letter)| {
                if entry.name.trim().is_empty() {
                    return Err(format!("variant {letter} needs a `name`"));
                }
                let key = letter.to_ascii_lowercase().to_string();
                let folder = resolve(entry.folder.as_deref().unwrap_or(&key));
                let app = entry.app.as_deref().map(resolve);
                if let Some(app) = &app
                    && !app.join("main.luau").is_file()
                {
                    return Err(format!(
                        "variant {letter}: app {} has no main.luau (name an app folder, such as another worktree's app/)",
                        app.display()
                    ));
                }
                let binary = entry.binary.as_deref().map(resolve);
                if let Some(binary) = &binary
                    && !binary.is_file()
                {
                    return Err(format!(
                        "variant {letter}: no binary at {} (build that checkout first)",
                        binary.display()
                    ));
                }
                Ok(Variant {
                    letter,
                    name: entry.name,
                    note: entry.note.filter(|note| !note.trim().is_empty()),
                    folder,
                    app,
                    binary,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            dir: dir.to_owned(),
            ask: file.ask,
            size,
            delay_ms: file.delay.unwrap_or(DELAY_MS).min(60_000),
            variants,
        })
    }

    /// The variant `letter` (`b` or `B`).
    pub(super) fn variant(&self, letter: &str) -> Result<&Variant, String> {
        self.variants
            .iter()
            .find(|variant| variant.key().eq_ignore_ascii_case(letter))
            .ok_or_else(|| {
                let letters: Vec<String> = self.variants.iter().map(Variant::key).collect();
                format!(
                    "no variant `{letter}`: this folder has {}",
                    letters.join(", ")
                )
            })
    }

    /// Where pictures and the page go: `shots/` in the variants folder.
    pub(super) fn shots(&self) -> PathBuf {
        self.dir.join("shots")
    }
}

/// A `variants.toml` for `count` variants, the first the app as it is.
pub(super) fn template(ask: &str, count: usize) -> String {
    let mut text = format!(
        "# Versions of the app to compare side by side: `moonframe variants page DIR --open`.\n\
         # Each variant's folder (a/, b/, ...) holds only the files it changes,\n\
         # laid out like the app's folder (mods/<mod>/main.luau, style.luau,\n\
         # components/<name>.luau). `app = \"PATH\"` runs another checkout's app\n\
         # folder instead, to compare branches.\n\
         ask = {}\n\
         size = [1280, 800]\n",
        toml_string(ask)
    );
    for (index, letter) in ('A'..='Z').take(count.clamp(1, MAX)).enumerate() {
        if index == 0 {
            text.push_str(
                "\n[[variant]]\nname = \"Now\"\nnote = \"The app as it is, for comparison.\"\n",
            );
        } else {
            text.push_str(&format!(
                "\n[[variant]]\nname = {}\n# note = \"what it tries, and what it gives up\"\n",
                toml_string(&format!("Variant {letter}"))
            ));
        }
    }
    text
}

/// `text` as a TOML string.
fn toml_string(text: &str) -> String {
    toml::Value::String(text.to_owned()).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_folders_and_defaults() -> Result<(), String> {
        let spec = Spec::parse(
            Path::new("/v"),
            "ask = \"x\"\n[[variant]]\nname = \"Now\"\n[[variant]]\nname = \"Pills\"\nfolder = \"pills\"\n",
        )?;
        assert_eq!(spec.size, SIZE);
        assert_eq!(spec.variants[0].letter, 'A');
        assert_eq!(spec.variants[0].folder, PathBuf::from("/v/a"));
        assert_eq!(spec.variants[1].folder, PathBuf::from("/v/pills"));
        assert_eq!(spec.variant("B")?.name, "Pills");
        assert!(spec.variant("c").is_err());
        Ok(())
    }

    #[test]
    fn refuses_what_it_cannot_run() {
        let parse = |text: &str| Spec::parse(Path::new("/v"), text);
        assert!(parse("ask = \"x\"").is_err(), "no variants");
        assert!(parse("[[variant]]\nname = \" \"").is_err(), "no name");
        assert!(
            parse("[[variant]]\nname = \"a\"\nfolder2 = \"x\"").is_err(),
            "unknown key"
        );
        assert!(
            parse("size = [10, 10]\n[[variant]]\nname = \"a\"").is_err(),
            "tiny"
        );
        assert!(
            parse("[[variant]]\nname = \"a\"\napp = \"nowhere\"").is_err(),
            "no app there"
        );
    }

    #[test]
    fn the_template_reads_back() -> Result<(), String> {
        let spec = Spec::parse(Path::new("/v"), &template("a \"busier\" bar", 4))?;
        assert_eq!(spec.variants.len(), 4);
        assert_eq!(spec.ask.as_deref(), Some("a \"busier\" bar"));
        assert_eq!(spec.variants[0].name, "Now");
        assert_eq!(spec.variants[3].name, "Variant D");
        Ok(())
    }
}
