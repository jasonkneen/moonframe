//! Transcripts kept on disk, so asking again for a file that hasn't
//! changed is instant. One JSON file per media file, named by a hash of its
//! path, holding the path, size and modification time it was made from: a
//! file changed since is heard again.

use {
    super::Transcript,
    serde::{Deserialize, Serialize},
    std::{
        fs,
        path::{Path, PathBuf},
        time::UNIX_EPOCH,
    },
};

/// What a media file was when it was heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    pub(crate) size: u64,
    /// Nanoseconds since 1970: a whole number, which JSON keeps exactly
    /// where a fraction of a second may come back a hair off.
    pub(crate) modified: u64,
}

impl Stamp {
    pub(crate) fn of(path: &Path) -> Result<Self, String> {
        let metadata = fs::metadata(path)
            .map_err(|error| format!("Can't read {}: {error}", path.display()))?;
        if !metadata.is_file() {
            return Err(format!("{} isn't a file", path.display()));
        }
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| {
                u64::try_from(since.as_nanos()).unwrap_or(u64::MAX)
            });
        Ok(Self {
            size: metadata.len(),
            modified,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Entry {
    path: String,
    #[serde(flatten)]
    stamp: Stamp,
    transcript: Transcript,
}

#[derive(Clone, Debug)]
pub(crate) struct Cache {
    dir: PathBuf,
}

impl Cache {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// `$XDG_CACHE_HOME/moonframe/words`, by default under `~/.cache`.
    pub(crate) fn default_dir() -> PathBuf {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
            .unwrap_or_else(std::env::temp_dir)
            .join("moonframe")
            .join("words")
    }

    /// Where the transcript of `path` is kept.
    pub(crate) fn file(&self, path: &str) -> PathBuf {
        self.dir.join(format!("{:016x}.json", fnv(path.as_bytes())))
    }

    /// The transcript kept for `path` as it is now, if any.
    pub(crate) fn read(&self, path: &str, stamp: Stamp) -> Option<Transcript> {
        let bytes = fs::read(self.file(path)).ok()?;
        let entry: Entry = serde_json::from_slice(&bytes).ok()?;
        (entry.path == path && entry.stamp == stamp).then_some(entry.transcript)
    }

    /// Keeps `transcript` for `path`; returns where.
    pub(crate) fn write(
        &self,
        path: &str,
        stamp: Stamp,
        transcript: &Transcript,
    ) -> Result<PathBuf, String> {
        let failed = |error: &dyn std::fmt::Display| format!("Could not keep the words: {error}");
        fs::create_dir_all(&self.dir).map_err(|error| failed(&error))?;
        let entry = Entry {
            path: path.to_owned(),
            stamp,
            transcript: transcript.clone(),
        };
        let text = serde_json::to_vec(&entry).map_err(|error| failed(&error))?;
        let file = self.file(path);
        // Written aside and moved in, so a reader never sees half of it.
        let mut part =
            tempfile::NamedTempFile::new_in(&self.dir).map_err(|error| failed(&error))?;
        std::io::Write::write_all(&mut part, &text).map_err(|error| failed(&error))?;
        part.persist(&file).map_err(|error| failed(&error))?;
        Ok(file)
    }
}

/// FNV-1a: stable across builds, which the standard library's hasher is not.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}
