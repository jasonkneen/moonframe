//! The `files` capability: reading the files and folders the user picked
//! or dropped, once a mod its provider.toml names handed them over
//! (`app:allow-files`; see file_access.rs). Nothing else of the machine's.
//!
//! - `read { path, offset?, length? }` answers `{ base64, size, eof }`:
//!   up to `length` bytes (4 MiB at most) from `offset`, and the file's
//!   size. With `text = true`, `text` instead when they are UTF-8.
//! - `list { path }` answers `{ entries }` of a folder handed over, or one
//!   inside it: `{ name, folder, size }`, up to 1000.
//!
//! A path is followed to the file it names before it is checked, so a link
//! inside a folder handed over leads nowhere outside it. On Unix what was
//! checked is then opened one name at a time from `/`, never following a
//! link, so a file or folder swapped for a link between the check and the
//! read fails rather than leads elsewhere.

use {
    crate::FileGrants,
    base64::Engine as _,
    serde::Deserialize,
    serde_json::json,
    std::{
        fs,
        io::{Read as _, Seek as _, SeekFrom},
        path::{Path, PathBuf},
    },
};

const MAX_READ: u64 = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 1000;

/// One provider's reading.
pub(crate) struct Files {
    provider: String,
    folder: PathBuf,
    grants: FileGrants,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    path: PathBuf,
    #[serde(default)]
    offset: u64,
    #[serde(default)]
    length: Option<u64>,
    #[serde(default)]
    text: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    path: PathBuf,
}

impl Files {
    pub(crate) fn new(provider: &str, folder: &Path, grants: FileGrants) -> Self {
        Self {
            provider: provider.to_owned(),
            folder: folder.to_owned(),
            grants,
        }
    }

    /// `path`, followed to what it names, if it was handed over.
    fn handed(&self, path: &Path) -> Result<PathBuf, String> {
        let refused = || format!("{} was not handed to this provider", path.display());
        let real = path.canonicalize().map_err(|_| refused())?;
        if self.grants.allows(&self.provider, &self.folder, &real) {
            Ok(real)
        } else {
            Err(refused())
        }
    }

    /// `host_call("files", method, args)`.
    pub(crate) fn call(&mut self, method: &str, args: &str) -> Result<String, String> {
        let parse = |error: serde_json::Error| format!("`{method}`'s arguments: {error}");
        let answer = match method {
            "read" => {
                let Read {
                    path,
                    offset,
                    length,
                    text,
                } = serde_json::from_str(args).map_err(parse)?;
                let real = self.handed(&path)?;
                let mut file = open_exactly(&real, false).map_err(|error| error.to_string())?;
                let size = file.metadata().map_err(|error| error.to_string())?.len();
                let length = length.unwrap_or(MAX_READ).min(MAX_READ);
                file.seek(SeekFrom::Start(offset))
                    .map_err(|error| error.to_string())?;
                let mut bytes = Vec::new();
                file.take(length)
                    .read_to_end(&mut bytes)
                    .map_err(|error| error.to_string())?;
                let eof = offset.saturating_add(bytes.len() as u64) >= size;
                match (text, String::from_utf8(bytes)) {
                    (true, Ok(text)) => json!({ "text": text, "size": size, "eof": eof }),
                    (_, Ok(text)) => json!({
                        "base64": base64::engine::general_purpose::STANDARD.encode(text),
                        "size": size,
                        "eof": eof,
                    }),
                    (_, Err(bytes)) => json!({
                        "base64": base64::engine::general_purpose::STANDARD.encode(bytes.into_bytes()),
                        "size": size,
                        "eof": eof,
                    }),
                }
            },
            "list" => {
                let List { path } = serde_json::from_str(args).map_err(parse)?;
                let real = self.handed(&path)?;
                let entries = list_exactly(&real).map_err(|error| error.to_string())?;
                json!({ "entries": entries })
            },
            other => {
                return Err(format!(
                    "`files` has no method `{other}`; it has `read` and `list`"
                ));
            },
        };
        Ok(answer.to_string())
    }
}

/// The file (or folder) at `real`, a canonical path, opened exactly there:
/// each name from `/` on, without following a link.
#[cfg(unix)]
fn open_exactly(real: &Path, folder: bool) -> std::io::Result<fs::File> {
    use rustix::fs::{Mode, OFlags, open, openat};
    let names: Vec<&std::ffi::OsStr> = real
        .components()
        .filter_map(|part| match part {
            std::path::Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    let mut at = open(
        "/",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    for (index, name) in names.iter().enumerate() {
        let mut flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        if folder || index + 1 < names.len() {
            flags |= OFlags::DIRECTORY;
        }
        at = openat(&at, *name, flags, Mode::empty())?;
    }
    Ok(fs::File::from(at))
}

#[cfg(not(unix))]
fn open_exactly(real: &Path, _folder: bool) -> std::io::Result<fs::File> {
    fs::File::open(real)
}

/// What the folder at `real` holds, read from the folder opened exactly
/// there: up to [`MAX_ENTRIES`].
#[cfg(unix)]
fn list_exactly(real: &Path) -> std::io::Result<Vec<serde_json::Value>> {
    use rustix::fs::{AtFlags, Dir, FileType, statat};
    let folder = std::os::fd::OwnedFd::from(open_exactly(real, true)?);
    let mut entries = Vec::new();
    for entry in Dir::read_from(&folder)? {
        if entries.len() == MAX_ENTRIES {
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        if name.to_bytes() == b"." || name.to_bytes() == b".." {
            continue;
        }
        let Ok(stat) = statat(&folder, name, AtFlags::SYMLINK_NOFOLLOW) else {
            continue;
        };
        entries.push(json!({
            "name": String::from_utf8_lossy(name.to_bytes()),
            "folder": FileType::from_raw_mode(stat.st_mode) == FileType::Directory,
            "size": stat.st_size,
        }));
    }
    Ok(entries)
}

#[cfg(not(unix))]
fn list_exactly(real: &Path) -> std::io::Result<Vec<serde_json::Value>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(real)? {
        if entries.len() == MAX_ENTRIES {
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        entries.push(json!({
            "name": entry.file_name().to_string_lossy(),
            "folder": meta.is_dir(),
            "size": meta.len(),
        }));
    }
    Ok(entries)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use {super::*, serde_json::Value};

    fn call(files: &mut Files, method: &str, args: Value) -> Result<Value, String> {
        files
            .call(method, &args.to_string())
            .map(|text| serde_json::from_str(&text).unwrap())
    }

    #[test]
    fn only_what_was_handed_over_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let picked = dir.path().join("picked");
        fs::create_dir_all(picked.join("inner")).unwrap();
        fs::write(picked.join("notes.txt"), "hello world").unwrap();
        fs::write(picked.join("inner/blob.bin"), [0xff, 0, 1]).unwrap();
        fs::write(dir.path().join("secret.txt"), "no").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path().join("secret.txt"), picked.join("escape")).unwrap();
        let grants = FileGrants::default();
        let me = Path::new("/providers/importer");
        let mut files = Files::new("importer", me, grants.clone());
        let notes = picked.join("notes.txt");
        let error = call(&mut files, "read", json!({ "path": notes })).unwrap_err();
        assert!(error.contains("was not handed"), "{error}");

        grants
            .add("importer", me, &[picked.canonicalize().unwrap()])
            .unwrap();
        assert_eq!(
            call(&mut files, "read", json!({ "path": notes, "text": true })).unwrap(),
            json!({ "text": "hello world", "size": 11, "eof": true })
        );
        assert_eq!(
            call(
                &mut files,
                "read",
                json!({ "path": notes, "offset": 6, "length": 3 })
            )
            .unwrap(),
            json!({ "base64": "d29y", "size": 11, "eof": false })
        );
        assert_eq!(
            call(
                &mut files,
                "read",
                json!({ "path": picked.join("inner/blob.bin"), "text": true })
            )
            .unwrap()["base64"],
            "/wAB"
        );
        let listed = call(&mut files, "list", json!({ "path": picked })).unwrap();
        assert_eq!(
            listed["entries"].as_array().unwrap().len(),
            if cfg!(unix) {
                3
            } else {
                2
            }
        );
        for outside in [dir.path().join("secret.txt"), picked.join("../secret.txt")] {
            let error = call(&mut files, "read", json!({ "path": outside })).unwrap_err();
            assert!(error.contains("was not handed"), "{error}");
        }
        #[cfg(unix)]
        assert!(
            call(&mut files, "read", json!({ "path": picked.join("escape") }))
                .unwrap_err()
                .contains("was not handed"),
            "a link leads nowhere outside"
        );
        // Another package's provider of the same name was handed nothing.
        let mut other = Files::new("importer", Path::new("/elsewhere"), grants);
        assert!(call(&mut other, "read", json!({ "path": notes })).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_swapped_for_a_link_after_the_check_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let picked = dir.path().join("picked");
        fs::create_dir_all(picked.join("inner")).unwrap();
        fs::write(picked.join("inner/notes.txt"), "mine").unwrap();
        fs::create_dir_all(dir.path().join("elsewhere")).unwrap();
        fs::write(dir.path().join("elsewhere/notes.txt"), "secret").unwrap();
        let checked = picked.join("inner/notes.txt").canonicalize().unwrap();
        assert_eq!(fs::read_to_string(checked.clone()).unwrap(), "mine");
        let mut opened = String::new();
        open_exactly(&checked, false)
            .unwrap()
            .read_to_string(&mut opened)
            .unwrap();
        assert_eq!(opened, "mine");
        // Between the check and the open, `inner` becomes a link elsewhere.
        fs::rename(picked.join("inner"), dir.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("elsewhere"), picked.join("inner")).unwrap();
        assert!(
            open_exactly(&checked, false).is_err(),
            "the link is not followed"
        );
        assert!(list_exactly(&picked.join("inner").canonicalize().unwrap()).is_ok());
        assert!(list_exactly(&picked.canonicalize().unwrap().join("inner")).is_err());
    }
}
