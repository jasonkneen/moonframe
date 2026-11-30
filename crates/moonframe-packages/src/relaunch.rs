//! Starting the app again with the arguments it was started with (the
//! `relaunch` command): a helper waits for this process to leave, so the
//! next one starts after this one has saved, then starts it. A macOS bundle
//! opens again through LaunchServices (`open -n`), as the Finder would open
//! it; a bare executable runs again as it was run.

use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// How long the helper waits for this process to leave, in tenths of a
/// second, before giving up rather than starting a second copy.
#[cfg(unix)]
const WAIT_TENTHS: u32 = 600;

/// Arranges for the app to start again once this process exits; the caller
/// quits next. `Err` when the helper could not be started: then nothing
/// will, and the app should stay.
pub fn after_exit() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    // Paths made absolute: `open` starts the next one in `/`.
    let arguments = launch_args();
    let (program, arguments) = match bundle(&exe) {
        Some(app) => {
            let mut opened: Vec<OsString> =
                vec!["-n".into(), app.into_os_string(), "--args".into()];
            opened.extend(arguments);
            (PathBuf::from("/usr/bin/open"), opened)
        },
        None => (exe, arguments),
    };
    spawn_after(std::process::id(), &program, &arguments)
}

/// The `.app` bundle `exe` runs from (`X.app/Contents/MacOS/x`), on macOS.
fn bundle(exe: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let named = |path: &Path, name: &str| path.file_name().is_some_and(|found| found == name);
    (named(macos, "MacOS")
        && named(contents, "Contents")
        && app.extension().is_some_and(|extension| extension == "app"))
    .then(|| app.to_owned())
}

/// Starts `program` with `arguments` once the process `pid` has exited,
/// from a helper of its own that outlives this one.
#[cfg(unix)]
fn spawn_after(pid: u32, program: &Path, arguments: &[OsString]) -> io::Result<()> {
    use std::os::unix::process::CommandExt as _;
    // `$1` is the process to wait for, the rest what to run.
    let script = format!(
        "pid=$1; shift; n=0; while kill -0 \"$pid\" 2>/dev/null; do n=$((n + 1)); \
         [ \"$n\" -gt {WAIT_TENTHS} ] && exit 1; sleep 0.1; done; exec \"$@\""
    );
    Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg("relaunch")
        .arg(pid.to_string())
        .arg(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Its own group: the app's leaving takes nothing of it along.
        .process_group(0)
        .spawn()
        .map(drop)
}

/// Elsewhere, at once: two copies may run a moment side by side.
#[cfg(not(unix))]
fn spawn_after(_: u32, program: &Path, arguments: &[OsString]) -> io::Result<()> {
    Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

/// This run's arguments, for the new app to open with; see
/// [`relaunch_args`].
pub(crate) fn launch_args() -> Vec<OsString> {
    relaunch_args(
        std::env::args_os().skip(1),
        std::env::current_dir().ok().as_deref(),
    )
}

/// `args` as the relaunched app takes them: but for the process serial
/// number old macOS adds to a Finder launch, and with the paths among them
/// (`--user DIR`, the app folder) made absolute, as `open` starts the app
/// in `/`. Names (`--profile NAME`, `--component NAME`) and flags stay as
/// they are, whatever files the folder holds.
pub(crate) fn relaunch_args(
    args: impl IntoIterator<Item = OsString>,
    cwd: Option<&Path>,
) -> Vec<OsString> {
    /// What the next argument is, after a flag that takes one.
    enum Next {
        Path,
        Name,
    }
    let absolute = |arg: OsString| match cwd {
        Some(cwd) if Path::new(&arg).is_relative() => cwd.join(arg).into_os_string(),
        _ => arg,
    };
    let mut next = None;
    let mut out = Vec::new();
    for arg in args {
        let text = arg.to_string_lossy().into_owned();
        match next.take() {
            Some(Next::Path) => out.push(absolute(arg)),
            Some(Next::Name) => out.push(arg),
            None if text.starts_with("-psn_") => {},
            None => {
                match text.as_str() {
                    "--user" => next = Some(Next::Path),
                    "--profile" | "--component" => next = Some(Next::Name),
                    _ => {},
                }
                // Anything else not a flag is the app folder.
                out.push(if text.starts_with('-') {
                    arg
                } else {
                    absolute(arg)
                });
            },
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_opens_again_and_a_bare_executable_runs_again() {
        let inside = Path::new("/Applications/Acme.app/Contents/MacOS/acme");
        let expected = cfg!(target_os = "macos").then(|| PathBuf::from("/Applications/Acme.app"));
        assert_eq!(bundle(inside), expected);
        assert_eq!(bundle(Path::new("/usr/local/bin/acme")), None);
        assert_eq!(bundle(Path::new("/tmp/Acme/Contents/MacOS/acme")), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_next_one_starts_only_once_this_one_has_left() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("started");
        let mut leaving = Command::new("sleep").arg("0.6").spawn().unwrap();
        spawn_after(leaving.id(), Path::new("/usr/bin/touch"), &[marker
            .clone()
            .into_os_string()])
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            !marker.exists(),
            "started while the old one was still there"
        );
        leaving.wait().unwrap();
        let started = std::time::Instant::now();
        while !marker.exists() && started.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(marker.exists(), "never started");
    }
}
