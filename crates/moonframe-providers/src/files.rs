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
//! read fails rather than leads elsewhere. Elsewhere (Windows) nothing is
//! read: there is no such open there yet.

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
// Only Unix lists folders, so far.
#[cfg(unix)]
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
    // Folders on the way are opened to search them by name only, as a
    // plain open of the path would: listing them needs no permission.
    let search = SEARCH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut at = open("/", search, Mode::empty())?;
    for (index, name) in names.iter().enumerate() {
        let last = index + 1 == names.len();
        let flags = match (last, folder) {
            (false, _) => search | OFlags::NOFOLLOW,
            (true, true) => OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            // Non-blocking, so a named pipe never holds the open: what was
            // opened is then refused unless it is a regular file.
            (true, false) => OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        };
        at = openat(&at, *name, flags, Mode::empty())?;
    }
    if names.is_empty() && folder {
        at = open(
            "/",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
    }
    if !folder {
        let kind = rustix::fs::FileType::from_raw_mode(rustix::fs::fstat(&at)?.st_mode);
        if kind != rustix::fs::FileType::RegularFile {
            return Err(std::io::Error::other(format!(
                "{} is not a file",
                real.display()
            )));
        }
        // Reads of a regular file wait for the disk as usual.
        rustix::fs::fcntl_setfl(&at, OFlags::empty())?;
    }
    Ok(fs::File::from(at))
}

/// How a folder on the way is opened: to search it, not to read it.
#[cfg(any(target_os = "linux", target_os = "android"))]
const SEARCH: rustix::fs::OFlags = rustix::fs::OFlags::PATH;
#[cfg(target_vendor = "apple")]
const SEARCH: rustix::fs::OFlags = rustix::fs::OFlags::from_bits_retain(libc::O_SEARCH as u32);
#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_vendor = "apple"))
))]
const SEARCH: rustix::fs::OFlags = rustix::fs::OFlags::RDONLY;

/// No open that refuses links on the way exists here yet: nothing is read.
#[cfg(not(unix))]
fn open_exactly(_: &Path, _folder: bool) -> std::io::Result<fs::File> {
    Err(std::io::Error::other(
        "files are read on macOS and Linux only, so far",
    ))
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
    open_exactly(real, true).map(|_| Vec::new())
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

    #[cfg(unix)]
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

    #[cfg(unix)]
    #[test]
    fn a_folder_that_may_be_searched_but_not_listed_is_passed_through() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        fs::create_dir_all(locked.join("inner")).unwrap();
        fs::write(locked.join("inner/notes.txt"), "readable").unwrap();
        let real = locked.join("inner/notes.txt").canonicalize().unwrap();
        // Search, but no listing: as a shared folder of mode 0711 is to others.
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o311)).unwrap();
        let mut text = String::new();
        let opened = open_exactly(&real, false).map(|mut file| file.read_to_string(&mut text));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        opened.unwrap().unwrap();
        assert_eq!(text, "readable");
    }

    #[cfg(not(unix))]
    #[test]
    fn nothing_is_read_where_no_exact_open_exists() {
        let dir = tempfile::tempdir().unwrap();
        let picked = dir.path().join("notes.txt");
        fs::write(&picked, "hello").unwrap();
        let real = picked.canonicalize().unwrap();
        let grants = FileGrants::default();
        let me = Path::new("/providers/importer");
        grants
            .add("importer", me, std::slice::from_ref(&real))
            .unwrap();
        let mut files = Files::new("importer", me, grants);
        for method in ["read", "list"] {
            let error = call(&mut files, method, json!({ "path": picked })).unwrap_err();
            assert!(error.contains("macOS and Linux only"), "{method}: {error}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_named_pipe_is_refused_rather_than_waited_on() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("notes.txt");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        if !made.is_ok_and(|status| status.success()) {
            return;
        }
        let real = pipe.canonicalize().unwrap();
        let started = std::time::Instant::now();
        let error = open_exactly(&real, false).unwrap_err();
        assert!(error.to_string().contains("is not a file"), "{error}");
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }
}
