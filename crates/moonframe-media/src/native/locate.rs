//! Finding the engine's program, and building it from source when this
//! is a checkout of Moonframe and no built one is newer than its source.

use {
    crate::ENGINE,
    std::{
        path::{Path, PathBuf},
        process::Command,
        time::SystemTime,
    },
};

/// Where the engine is, in the order looked at:
///
/// 1. `MOONFRAME_MEDIA_ENGINE`, a path to it;
/// 2. the bundle's payload folder (`PAYLOAD=DIR just bundle-app`);
/// 3. beside the app's own executable;
/// 4. built from this checkout's source, into the user's caches;
/// 5. on the `PATH`.
pub(super) fn find() -> Result<Found, String> {
    if let Some(path) = std::env::var_os("MOONFRAME_MEDIA_ENGINE") {
        return Ok(Found::Ready(PathBuf::from(path)));
    }
    let beside = [
        moonframe_providers::payload().map(Path::to_owned),
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_owned)),
    ];
    if let Some(path) = beside
        .into_iter()
        .flatten()
        .map(|dir| dir.join(ENGINE))
        .find(|path| path.is_file())
    {
        return Ok(Found::Ready(path));
    }
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("engine");
    if source.join("Cargo.toml").is_file() {
        return Ok(Found::Source(source));
    }
    on_path().map(Found::Ready).ok_or_else(|| {
        format!("no {ENGINE}: put it beside the app or on the PATH, or set MOONFRAME_MEDIA_ENGINE")
    })
}

pub(super) enum Found {
    Ready(PathBuf),
    /// Its source: [`build`] makes it.
    Source(PathBuf),
}

fn on_path() -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(ENGINE))
        .find(|path| path.is_file())
}

/// Where a build from source goes: the user's caches, out of the checkout.
fn target() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let caches = if cfg!(target_os = "macos") {
        home.join("Library/Caches")
    } else {
        std::env::var_os("XDG_CACHE_HOME").map_or_else(|| home.join(".cache"), PathBuf::from)
    };
    caches.join("moonframe/media-engine")
}

/// The engine built from `source`, building it first if it is missing or
/// older than its source (or the shared crates it uses). Slow the first
/// time: FFmpeg's bindings compile.
pub(super) fn build(source: &Path) -> Result<PathBuf, String> {
    let target = target();
    let binary = target.join("release").join(ENGINE);
    let built = modified(&binary);
    let crates = source
        .parent()
        .and_then(Path::parent)
        .map(Path::to_owned)
        .unwrap_or_default();
    let sources = [
        source.join("src"),
        source.join("Cargo.toml"),
        crates.join("moonframe-media/src"),
        crates.join("moonframe-edit/src"),
        crates.join("moonframe-frames/src"),
    ];
    let stale = built.is_none_or(|built| {
        sources
            .iter()
            .any(|path| newest(path).is_some_and(|time| time > built))
    });
    if !stale {
        return Ok(binary);
    }
    // Started from the Finder, the app has a bare PATH.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    dirs.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        home.join(".cargo/bin"),
    ]);
    let path = std::env::join_paths(dirs).map_err(|error| error.to_string())?;
    let output = Command::new("cargo")
        .args(["build", "--quiet", "--release", "--manifest-path"])
        .arg(source.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .env("PATH", path)
        .output()
        .map_err(|error| {
            format!("building the media engine needs Rust (https://rustup.rs): {error}")
        })?;
    if output.status.success() {
        return Ok(binary);
    }
    let error = String::from_utf8_lossy(&output.stderr);
    if built.is_some() {
        tracing::warn!("the media engine did not build; using the one built before: {error}");
        return Ok(binary);
    }
    let hint = if error.contains("pkg-config") || error.contains("libav") {
        "it needs FFmpeg: brew install ffmpeg pkg-config. "
    } else {
        ""
    };
    let last = error
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    Err(format!("the media engine did not build: {hint}{last}"))
}

fn modified(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|meta| meta.modified()).ok()
}

/// The newest change in a file or anywhere in a folder.
fn newest(path: &Path) -> Option<SystemTime> {
    let own = modified(path);
    let Ok(entries) = std::fs::read_dir(path) else {
        return own;
    };
    entries
        .flatten()
        .filter_map(|entry| newest(&entry.path()))
        .chain(own)
        .max()
}
