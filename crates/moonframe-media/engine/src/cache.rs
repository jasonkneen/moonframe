//! Where what is made from a file is kept: a folder per file, named by its
//! path, size and change time, so an edited file gets a fresh one.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

/// The folder everything is cached under: `MOONFRAME_MEDIA_CACHE`, else the
/// user's caches.
pub fn root() -> PathBuf {
    if let Some(dir) = std::env::var_os("MOONFRAME_MEDIA_CACHE") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let caches = if cfg!(target_os = "macos") {
        home.join("Library/Caches")
    } else {
        std::env::var_os("XDG_CACHE_HOME").map_or_else(|| home.join(".cache"), PathBuf::from)
    };
    caches.join("moonframe/media")
}

/// The folder for `path`'s thumbnails and peaks, made if missing.
pub fn folder(path: &str) -> Result<PathBuf, String> {
    let meta = fs::metadata(path).map_err(|error| format!("{path}: {error}"))?;
    let changed = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    let key = fnv(format!("{path}\0{}\0{changed}", meta.len()).as_bytes());
    let dir = root().join(format!("{key:016x}"));
    fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    Ok(dir)
}

/// FNV-1a: stable across builds, unlike the standard hasher.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Writes `bytes` to `path` whole or not at all: a reader never sees half.
pub fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let partial = path.with_extension("partial");
    let mut file =
        fs::File::create(&partial).map_err(|error| format!("{}: {error}", partial.display()))?;
    file.write_all(bytes)
        .and_then(|()| fs::rename(&partial, path))
        .map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::fnv;

    #[test]
    fn keys_are_stable() {
        assert_eq!(fnv(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}
