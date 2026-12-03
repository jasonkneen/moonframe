//! Running the app as one variant: drawn to a picture, checked, or opened
//! live to try. Each run is this executable (or the variant's own build)
//! with the app's own options, the `--variant-*` ones, and a state folder
//! of its own, so it never reads or writes the user's.

use {
    super::{
        child,
        spec::{Spec, Variant},
    },
    std::{
        path::{Path, PathBuf},
        process::{Command, Stdio},
        sync::Mutex,
        time::{Duration, Instant},
    },
};

/// How long a run may take beyond its delay before it is stopped: a first
/// run builds providers, but a window that never draws must not linger.
const GRACE: Duration = Duration::from_secs(60);

/// The executable and the options that pick the app (`DIR`, `--user`,
/// `--no-user`, `--profile`), as this run was given them.
#[derive(Clone, Debug)]
pub(crate) struct Base {
    exe: PathBuf,
    args: Vec<String>,
    /// Laid under every variant: blank stand-ins for the throwaway mods
    /// that show variants and mockups, so no variant draws them.
    quiet: Option<PathBuf>,
}

impl Base {
    /// This process's, from `words` (its arguments, without the program).
    /// Only the app's own options count: the command and what follows it
    /// (`variants page DIR`) are dropped, as are options for this run only.
    pub(crate) fn from_words(words: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        Ok(Self {
            exe,
            args: app_options(words),
            quiet: None,
        })
    }

    /// These, quieting the throwaway mods the user's folder `own` holds.
    pub(crate) fn quieting(mut self, own: Option<&Path>) -> Self {
        self.quiet = own.and_then(quiet_layer);
        self
    }

    /// The command for `variant` of `spec` in `look`, its state in `state`.
    fn command(&self, spec: &Spec, variant: &Variant, look: Option<&str>, state: &Path) -> Command {
        let exe = variant.binary.as_deref().unwrap_or(&self.exe);
        let mut command = Command::new(exe);
        command.args(&self.args);
        if let Some(quiet) = &self.quiet {
            command.arg(child::OVERLAY).arg(quiet);
        }
        if let Some(overlay) = variant.overlay() {
            command.arg(child::OVERLAY).arg(overlay);
        }
        if let Some(app) = &variant.app {
            command.arg(child::APP).arg(app);
        }
        let (width, height) = spec.size;
        command
            .arg(child::SIZE)
            .arg(format!("{}x{}", width.round(), height.round()))
            .arg(child::TITLE)
            .arg(format!("{} {}", variant.letter, variant.name));
        if let Some(look) = look {
            command.arg(child::LOOK).arg(look);
        }
        // Everything the app keeps goes under XDG_STATE_HOME: its saved
        // state, window place, inbox and providers' data.
        command.env("XDG_STATE_HOME", state);
        command
    }
}

/// The mods `moonframe variants open` and `moonframe mockup open` write into
/// the user's folder: a variant drawn with them would show itself.
const THROWAWAY: &[&str] = &["mockup", "variants"];

/// A folder of blank mods standing in for those of [`THROWAWAY`] that
/// `own` holds, in the cache, where a run opened to try lives on.
fn quiet_layer(own: &Path) -> Option<PathBuf> {
    let present: Vec<&str> = THROWAWAY
        .iter()
        .copied()
        .filter(|name| own.join("mods").join(name).join("main.luau").is_file())
        .collect();
    if present.is_empty() {
        return None;
    }
    let layer = crate::paths::cache().join("variants").join("quiet");
    for name in present {
        let folder = layer.join("mods").join(name);
        std::fs::create_dir_all(&folder).ok()?;
        std::fs::write(folder.join("main.luau"), "-- Hidden in variant runs.\nreturn mod { view = function() return ui.column {} end }\n").ok()?;
    }
    Some(layer)
}

/// The options among `words` that pick the app, up to its command.
fn app_options(words: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut kept = Vec::new();
    let mut words = words.into_iter();
    let mut folder = false;
    while let Some(word) = words.next() {
        match word.as_str() {
            "--user" | "--profile" => {
                kept.push(word);
                kept.extend(words.next());
            },
            "--no-user" => kept.push(word),
            // Options of this run alone, with a value to drop too.
            "--component" | "--variant-overlay" | "--variant-app" | "--variant-size"
            | "--variant-look" | "--variant-title" | "--variant-cell" | "--variant-sync" => {
                words.next();
            },
            flag if flag.starts_with('-') => {},
            "variants" | "variant" => break,
            _ if !folder => {
                folder = true;
                kept.push(word);
            },
            _ => break,
        }
    }
    kept
}

/// A run's output, kept for when it fails.
fn log_in(dir: &Path) -> Result<(PathBuf, Stdio, Stdio), String> {
    let path = dir.join("run.log");
    let file = std::fs::File::create(&path).map_err(|error| error.to_string())?;
    let copy = file.try_clone().map_err(|error| error.to_string())?;
    Ok((path, Stdio::from(file), Stdio::from(copy)))
}

/// The last lines of `log`, to say why a run failed.
fn tail(log: &Path) -> String {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    lines[lines.len().saturating_sub(8)..].join("\n")
}

/// One picture to draw.
pub(super) struct Shot<'a> {
    pub(super) variant: &'a Variant,
    /// `light` or `dark`.
    pub(super) look: &'static str,
    pub(super) png: PathBuf,
}

/// The file a variant's picture goes to in `look`: `b.png`, `b-dark.png`.
pub(super) fn png_name(variant: &Variant, look: &str) -> String {
    match look {
        "dark" => format!("{}-dark.png", variant.key()),
        _ => format!("{}.png", variant.key()),
    }
}

/// Draws every shot, `jobs` at a time, each in a hidden window of its own;
/// says which failed and why.
pub(super) fn draw_all(base: &Base, spec: &Spec, shots: &[Shot<'_>], jobs: usize) -> Vec<String> {
    let next = Mutex::new(shots.iter());
    let failures = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..jobs.max(1) {
            scope.spawn(|| {
                loop {
                    let Some(shot) = next.lock().ok().and_then(|mut next| next.next()) else {
                        return;
                    };
                    let label = format!(
                        "{} {} ({})",
                        shot.variant.letter, shot.variant.name, shot.look
                    );
                    match draw(base, spec, shot) {
                        Ok(()) => println!("{label}: {}", shot.png.display()),
                        Err(problem) => {
                            if let Ok(mut failures) = failures.lock() {
                                failures.push(format!("{label}: {problem}"));
                            }
                        },
                    }
                }
            });
        }
    });
    failures.into_inner().unwrap_or_default()
}

/// Runs the app as `shot`'s variant until it has drawn itself to the PNG.
fn draw(base: &Base, spec: &Spec, shot: &Shot<'_>) -> Result<(), String> {
    let work = tempfile::tempdir().map_err(|error| error.to_string())?;
    let _ = std::fs::remove_file(&shot.png);
    let (log, out, err) = log_in(work.path())?;
    let mut command = base.command(spec, shot.variant, Some(shot.look), work.path());
    command
        .arg("--background")
        .env("MOONFRAME_CAPTURE", &shot.png)
        .env("MOONFRAME_CAPTURE_DELAY", spec.delay_ms.to_string())
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    let mut process = command.spawn().map_err(|error| error.to_string())?;
    let deadline = Instant::now() + Duration::from_millis(spec.delay_ms) + GRACE;
    let status = loop {
        if let Some(status) = process.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if Instant::now() > deadline {
            let _ = process.kill();
            let _ = process.wait();
            return Err(format!(
                "drew nothing in time; is it a build with the `capture` feature (`just variants`)?\n{}",
                tail(&log)
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if shot.png.is_file() {
        return Ok(());
    }
    Err(format!(
        "the run ended ({status}) without a picture\n{}",
        tail(&log)
    ))
}

/// `--check` as `variant`: the problems it reports, one per line.
pub(super) fn check(base: &Base, spec: &Spec, variant: &Variant) -> Result<Vec<String>, String> {
    let work = tempfile::tempdir().map_err(|error| error.to_string())?;
    let output = base
        .command(spec, variant, None, work.path())
        .arg("--check")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let problems: Vec<String> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty() && !line.starts_with("ok"))
        .map(str::to_owned)
        .collect();
    match (output.status.success(), problems.is_empty()) {
        (false, true) => Ok(vec![format!("the check failed ({})", output.status)]),
        _ => Ok(problems),
    }
}

/// Opens `variant` live in a window of its own, to click around in; its
/// state lives in `state` and is thrown away with the variants folder's
/// cache. Returns at once.
pub(super) fn try_live(
    base: &Base,
    spec: &Spec,
    variant: &Variant,
    state: &Path,
) -> Result<u32, String> {
    launch(base, spec, variant, state, &[])
}

/// Starts `variant` live with `extra` options (its grid cell, the zoom it
/// shares), its state in `state`; returns its process id at once.
pub(super) fn launch(
    base: &Base,
    spec: &Spec,
    variant: &Variant,
    state: &Path,
    extra: &[String],
) -> Result<u32, String> {
    std::fs::create_dir_all(state).map_err(|error| format!("{}: {error}", state.display()))?;
    let (_, out, err) = log_in(state)?;
    let child = base
        .command(spec, variant, None, state)
        .args(extra)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .spawn()
        .map_err(|error| error.to_string())?;
    Ok(child.id())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn only_the_options_that_pick_the_app_are_passed_on() {
        assert_eq!(
            app_options(words("--profile notes --background variants page /v")),
            words("--profile notes")
        );
        assert_eq!(
            app_options(words("--user /u ./app --dev variants try /v b")),
            words("--user /u ./app")
        );
        assert_eq!(
            app_options(words("--component tabs --no-user --variant-size 10x10")),
            words("--no-user")
        );
        assert!(app_options(words("variants check /v")).is_empty());
    }
}
