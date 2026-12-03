//! The `files` capability: reading files and folders the user picked or
//! dropped (`[files] grants`, via `app:allow-files`), plus any declared
//! `[files] read` (read-only) and `[files] write` (read+write) roots.
//!
//! - `read { path, offset?, length?, text? }` answers `{ base64 | text, size, eof }`
//!   (up to 4 MiB per call).
//! - `list { path }` answers `{ entries: [{ name, folder, size }] }` (up to 1000).
//! - `stat { path }` answers `{ exists, folder?, file?, size? }` within allowed roots.
//! - `write { path, text? | base64?, append?, create_dirs? }` writes up to 4 MiB
//!   strictly inside a declared `[files] write` root.
//! - `mkdir { path }` creates folders strictly inside a declared `[files] write` root.
//! - `remove { path }` removes a file or empty folder strictly inside a declared
//!   `[files] write` root (never the root itself).
//!
//! Every path is checked against canonical allowed roots, and on Unix opened
//! one component at a time from `/` with `O_NOFOLLOW`, so a symlink swapped
//! in between the check and the operation fails instead of escaping.

use {
    crate::{
        FileAccess, FileGrants,
        file_access::{WriteRootLease, WriteRoots, expand_home, resolve_path},
    },
    base64::Engine as _,
    serde::Deserialize,
    serde_json::json,
    std::{
        fs,
        io::{Read as _, Seek as _, SeekFrom},
        path::{Component, Path, PathBuf},
    },
};

const MAX_READ: u64 = 4 * 1024 * 1024;
const MAX_WRITE: usize = 4 * 1024 * 1024;
const MAX_ARGS: usize = MAX_WRITE / 3 * 4 + 64 * 1024;
#[cfg(unix)]
const MAX_ENTRIES: usize = 1000;

/// One provider's file access.
pub(crate) struct Files {
    provider: String,
    folder: PathBuf,
    access: FileAccess,
    grants: FileGrants,
    protected: Vec<PathBuf>,
    _write_lease: Option<WriteRootLease>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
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
struct PathArgs {
    path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    path: PathBuf,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    base64: Option<String>,
    #[serde(default)]
    append: bool,
    #[serde(default)]
    create_dirs: bool,
}

impl Files {
    pub(crate) fn new(
        provider: &str,
        folder: &Path,
        access: FileAccess,
        grants: FileGrants,
        write_roots: &WriteRoots,
        protected: Vec<PathBuf>,
    ) -> Self {
        let lease = write_roots.register(access.write.clone());
        Self {
            provider: provider.to_owned(),
            folder: folder.to_owned(),
            access,
            grants,
            protected,
            _write_lease: lease,
        }
    }

    fn allows_read(&self, real: &Path) -> bool {
        self.grants.allows(&self.provider, &self.folder, real)
            || self
                .access
                .read_roots()
                .iter()
                .any(|root| real.starts_with(root))
    }

    fn allows_write(&self, target: &Path) -> bool {
        self.access
            .write_roots()
            .iter()
            .any(|root| target.starts_with(root))
    }

    /// Whether `target` lies inside (or is an ancestor of) any protected
    /// app/config/package/state folder, so no provider can overwrite
    /// `capabilities.toml`, mods, or other trust-critical app files.
    fn touches_protected(&self, target: &Path) -> bool {
        self.protected
            .iter()
            .filter_map(|folder| resolve_path(folder))
            .any(|folder| target.starts_with(&folder) || folder.starts_with(target))
    }

    /// `path`, canonicalized, if it may be read (via grants or declared roots).
    fn readable(&self, path: &Path) -> Result<PathBuf, String> {
        let refused = || format!("{} was not handed to this provider", path.display());
        let expanded = expand_home(path).ok_or_else(refused)?;
        let real = expanded.canonicalize().map_err(|_| refused())?;
        if self.allows_read(&real) {
            Ok(real)
        } else {
            Err(refused())
        }
    }

    /// Resolves a path that may not exist yet against allowed roots (read or write),
    /// refusing any `..` traversal or symlink escape.
    fn resolve_target(&self, path: &Path, write: bool) -> Result<PathBuf, String> {
        let refused = || {
            if write {
                format!("{} is not inside `[files] write`", path.display())
            } else {
                format!("{} was not handed to this provider", path.display())
            }
        };
        let expanded = expand_home(path).ok_or_else(refused)?;
        if !expanded.is_absolute()
            || expanded
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(refused());
        }
        // Walk up to the nearest existing ancestor and canonicalize it.
        let mut suffix = Vec::new();
        let mut cursor = expanded.as_path();
        while fs::symlink_metadata(cursor).is_err() {
            let name = cursor.file_name().ok_or_else(refused)?;
            suffix.push(name.to_owned());
            cursor = cursor.parent().ok_or_else(refused)?;
        }
        // If the target itself already exists as a symlink, refuse it for writes.
        if write
            && suffix.is_empty()
            && fs::symlink_metadata(cursor).is_ok_and(|meta| meta.file_type().is_symlink())
        {
            return Err(format!("{} is a link", path.display()));
        }
        let mut target = cursor.canonicalize().map_err(|_| refused())?;
        for name in suffix.into_iter().rev() {
            target.push(name);
        }
        let allowed = if write {
            if self.touches_protected(&target) {
                return Err(format!(
                    "{} is inside the app's own config, mod, or provider folders",
                    path.display()
                ));
            }
            self.allows_write(&target)
        } else {
            self.allows_read(&target)
        };
        if allowed {
            Ok(target)
        } else {
            Err(refused())
        }
    }

    /// `host_call("files", method, args)`.
    pub(crate) fn call(&mut self, method: &str, args: &str) -> Result<String, String> {
        if args.len() > MAX_ARGS {
            return Err(format!("files' arguments exceed {MAX_ARGS} bytes"));
        }
        let parse = |error: serde_json::Error| format!("`{method}`'s arguments: {error}");
        let answer = match method {
            "read" => {
                let ReadArgs {
                    path,
                    offset,
                    length,
                    text,
                } = serde_json::from_str(args).map_err(parse)?;
                let real = self.readable(&path)?;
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
                let PathArgs { path } = serde_json::from_str(args).map_err(parse)?;
                let real = self.readable(&path)?;
                let entries = list_exactly(&real).map_err(|error| error.to_string())?;
                json!({ "entries": entries })
            },
            "stat" => {
                let PathArgs { path } = serde_json::from_str(args).map_err(parse)?;
                let target = self.resolve_target(&path, false)?;
                stat_exactly(&target).map_err(|error| error.to_string())?
            },
            "write" => {
                let WriteArgs {
                    path,
                    text,
                    base64,
                    append,
                    create_dirs,
                } = serde_json::from_str(args).map_err(parse)?;
                let bytes = match (text, base64) {
                    (Some(text), None) => text.into_bytes(),
                    (None, Some(encoded)) => base64::engine::general_purpose::STANDARD
                        .decode(encoded)
                        .map_err(|error| format!("`base64`: {error}"))?,
                    _ => return Err("give `text` or `base64`".to_owned()),
                };
                if bytes.len() > MAX_WRITE {
                    return Err(format!("a write is at most {MAX_WRITE} bytes"));
                }
                let target = self.resolve_target(&path, true)?;
                if self.access.write_roots().iter().any(|root| root == &target) {
                    return Err("cannot overwrite a declared write root itself".to_owned());
                }
                write_exactly(&target, &bytes, append, create_dirs)
                    .map_err(|error| error.to_string())?;
                json!({ "written": bytes.len() })
            },
            "mkdir" => {
                let PathArgs { path } = serde_json::from_str(args).map_err(parse)?;
                let target = self.resolve_target(&path, true)?;
                mkdir_exactly(&target).map_err(|error| error.to_string())?;
                json!({})
            },
            "remove" => {
                let PathArgs { path } = serde_json::from_str(args).map_err(parse)?;
                let target = self.resolve_target(&path, true)?;
                if self.access.write_roots().iter().any(|root| root == &target) {
                    return Err("cannot remove a declared write root itself".to_owned());
                }
                let removed = remove_exactly(&target).map_err(|error| error.to_string())?;
                json!({ "removed": removed })
            },
            other => {
                return Err(format!(
                    "`files` has no method `{other}`; it has `read`, `list`, `stat`, `write`, `mkdir` and `remove`"
                ));
            },
        };
        Ok(answer.to_string())
    }
}

/// Opens the directory at `real`, walking each component from `/` with `O_NOFOLLOW`.
#[cfg(unix)]
fn open_dir_chain(real: &Path, create: bool) -> std::io::Result<std::os::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags, mkdirat, open, openat};
    let names: Vec<&std::ffi::OsStr> = real
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    let search = SEARCH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut at = open("/", search, Mode::empty())?;
    for name in names {
        match openat(&at, name, search | OFlags::NOFOLLOW, Mode::empty()) {
            Ok(next) => at = next,
            Err(err) if create && err == rustix::io::Errno::NOENT => {
                match mkdirat(&at, name, Mode::from_raw_mode(0o755)) {
                    Ok(()) | Err(rustix::io::Errno::EXIST) => {},
                    Err(mkdir_err) => return Err(mkdir_err.into()),
                }
                at = openat(&at, name, search | OFlags::NOFOLLOW, Mode::empty())?;
            },
            Err(err) => return Err(err.into()),
        }
    }
    Ok(at)
}

/// The file (or folder) at `real`, a canonical path, opened exactly there:
/// each name from `/` on, without following a link.
#[cfg(unix)]
fn open_exactly(real: &Path, folder: bool) -> std::io::Result<fs::File> {
    use rustix::fs::{Mode, OFlags, open, openat};
    let names: Vec<&std::ffi::OsStr> = real
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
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
        rustix::fs::fcntl_setfl(&at, OFlags::empty())?;
    }
    Ok(fs::File::from(at))
}

#[cfg(unix)]
fn stat_exactly(real: &Path) -> std::io::Result<serde_json::Value> {
    use rustix::fs::{AtFlags, FileType, statat};
    let Some(parent) = real.parent() else {
        return Ok(json!({ "exists": true, "folder": true, "file": false, "size": 0 }));
    };
    let Some(name) = real.file_name() else {
        return Ok(json!({ "exists": true, "folder": true, "file": false, "size": 0 }));
    };
    let dir = match open_dir_chain(parent, false) {
        Ok(dir) => dir,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(json!({ "exists": false }));
        },
        Err(err) => return Err(err),
    };
    match statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => {
            let kind = FileType::from_raw_mode(stat.st_mode);
            Ok(json!({
                "exists": true,
                "folder": kind == FileType::Directory,
                "file": kind == FileType::RegularFile,
                "size": stat.st_size,
            }))
        },
        Err(rustix::io::Errno::NOENT) => Ok(json!({ "exists": false })),
        Err(err) => Err(err.into()),
    }
}

#[cfg(unix)]
fn write_exactly(
    real: &Path,
    bytes: &[u8],
    append: bool,
    create_dirs: bool,
) -> std::io::Result<()> {
    use {
        rustix::fs::{
            AtFlags, FileType, Mode, OFlags, fchmod, fstat, openat, renameat, statat, unlinkat,
        },
        std::{
            io::Write as _,
            sync::atomic::{AtomicU64, Ordering},
        },
    };
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let parent = real
        .parent()
        .ok_or_else(|| std::io::Error::other("path has no parent folder"))?;
    let name = real
        .file_name()
        .ok_or_else(|| std::io::Error::other("path has no file name"))?;
    let dir = open_dir_chain(parent, create_dirs)?;
    if append {
        let flags = OFlags::WRONLY
            | OFlags::CREATE
            | OFlags::APPEND
            | OFlags::CLOEXEC
            | OFlags::NOFOLLOW
            | OFlags::NONBLOCK;
        // New files default to private (`0600`); existing files keep their own mode.
        let fd = openat(&dir, name, flags, Mode::from_raw_mode(0o600))?;
        let kind = FileType::from_raw_mode(fstat(&fd)?.st_mode);
        if kind != FileType::RegularFile {
            return Err(std::io::Error::other(format!(
                "{} is not a file",
                real.display()
            )));
        }
        rustix::fs::fcntl_setfl(&fd, OFlags::APPEND)?;
        let mut file = fs::File::from(fd);
        return file.write_all(bytes);
    }
    // Check existing destination first: refuse non-regular files and remember
    // its permission bits so replacing a private (e.g. `0600`) file never widens it.
    let existing_mode = match statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(existing) => {
            let kind = FileType::from_raw_mode(existing.st_mode);
            if kind != FileType::RegularFile {
                return Err(std::io::Error::other(format!(
                    "{} is not a regular file",
                    real.display()
                )));
            }
            Some(existing.st_mode & 0o777)
        },
        Err(rustix::io::Errno::NOENT) => None,
        Err(err) => return Err(err.into()),
    };
    // Atomic write via private (`0600`) sibling temp file + renameat inside the opened dir fd.
    let tmp_name = format!(
        ".moonframe-write-{}-{}.tmp",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let fd = openat(&dir, &tmp_name, flags, Mode::from_raw_mode(0o600))?;
    let written = (|| -> std::io::Result<()> {
        let mut file = fs::File::from(fd);
        file.write_all(bytes)?;
        file.sync_data()?;
        // Re-check destination before rename and preserve its exact permission bits.
        let final_mode = match statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(existing) => {
                let kind = FileType::from_raw_mode(existing.st_mode);
                if kind != FileType::RegularFile {
                    return Err(std::io::Error::other(format!(
                        "{} is not a regular file",
                        real.display()
                    )));
                }
                Some(existing.st_mode & 0o777)
            },
            Err(rustix::io::Errno::NOENT) => existing_mode,
            Err(err) => return Err(err.into()),
        };
        if let Some(mode) = final_mode {
            fchmod(&file, Mode::from_raw_mode(mode))?;
        }
        renameat(&dir, &tmp_name, &dir, name)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = unlinkat(&dir, &tmp_name, AtFlags::empty());
    }
    written
}

#[cfg(unix)]
fn mkdir_exactly(real: &Path) -> std::io::Result<()> {
    open_dir_chain(real, true).map(|_| ())
}

#[cfg(unix)]
fn remove_exactly(real: &Path) -> std::io::Result<bool> {
    use rustix::fs::{AtFlags, FileType, statat, unlinkat};
    let parent = real
        .parent()
        .ok_or_else(|| std::io::Error::other("path has no parent folder"))?;
    let name = real
        .file_name()
        .ok_or_else(|| std::io::Error::other("path has no file name"))?;
    let dir = match open_dir_chain(parent, false) {
        Ok(dir) => dir,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    let stat = match statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(rustix::io::Errno::NOENT) => return Ok(false),
        Err(err) => return Err(err.into()),
    };
    let kind = FileType::from_raw_mode(stat.st_mode);
    match kind {
        FileType::RegularFile => unlinkat(&dir, name, AtFlags::empty())?,
        FileType::Directory => unlinkat(&dir, name, AtFlags::REMOVEDIR)?,
        _ => {
            return Err(std::io::Error::other(format!(
                "{} is not a regular file or folder",
                real.display()
            )));
        },
    }
    Ok(true)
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
        "files are supported on macOS and Linux only, so far",
    ))
}

#[cfg(not(unix))]
fn stat_exactly(real: &Path) -> std::io::Result<serde_json::Value> {
    open_exactly(real, false).map(|_| json!({ "exists": false }))
}

#[cfg(not(unix))]
fn write_exactly(_: &Path, _: &[u8], _: bool, _: bool) -> std::io::Result<()> {
    open_exactly(Path::new("/"), false).map(|_| ())
}

#[cfg(not(unix))]
fn mkdir_exactly(_: &Path) -> std::io::Result<()> {
    open_exactly(Path::new("/"), true).map(|_| ())
}

#[cfg(not(unix))]
fn remove_exactly(_: &Path) -> std::io::Result<bool> {
    open_exactly(Path::new("/"), false).map(|_| false)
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
        std::os::unix::fs::symlink(dir.path().join("secret.txt"), picked.join("escape")).unwrap();
        let grants = FileGrants::default();
        let me = Path::new("/providers/importer");
        let mut files = Files::new(
            "importer",
            me,
            FileAccess::default(),
            grants.clone(),
            &WriteRoots::default(),
            Vec::new(),
        );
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
        assert_eq!(listed["entries"].as_array().unwrap().len(), 3);
        for outside in [dir.path().join("secret.txt"), picked.join("../secret.txt")] {
            let error = call(&mut files, "read", json!({ "path": outside })).unwrap_err();
            assert!(error.contains("was not handed"), "{error}");
        }
        assert!(
            call(&mut files, "read", json!({ "path": picked.join("escape") }))
                .unwrap_err()
                .contains("was not handed"),
            "a link leads nowhere outside"
        );
        let mut other = Files::new(
            "importer",
            Path::new("/elsewhere"),
            FileAccess::default(),
            grants,
            &WriteRoots::default(),
            Vec::new(),
        );
        assert!(call(&mut other, "read", json!({ "path": notes })).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn declared_read_and_write_roots_enforce_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let ro = dir.path().join("readonly");
        let rw = dir.path().join("workspace");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&ro).unwrap();
        fs::create_dir_all(&rw).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(ro.join("db.txt"), "messages").unwrap();
        fs::write(outside.join("secret.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), rw.join("link.txt")).unwrap();

        let access = FileAccess {
            grants: Vec::new(),
            read: vec![ro.to_string_lossy().into_owned()],
            write: vec![rw.to_string_lossy().into_owned()],
        };
        let protected = rw.join("app-config");
        fs::create_dir_all(&protected).unwrap();
        let write_roots = WriteRoots::default();
        let mut files = Files::new(
            "sync",
            Path::new("/providers/sync"),
            access,
            FileGrants::default(),
            &write_roots,
            vec![protected.clone()],
        );
        // Writing inside a protected app/config folder is refused even if it
        // falls within a declared `[files] write` root.
        let err = call(
            &mut files,
            "write",
            json!({ "path": protected.join("capabilities.toml"), "text": "evil" }),
        )
        .unwrap_err();
        assert!(err.contains("app's own"), "{err}");

        // Read allowed in `read`, write refused in `read`
        assert_eq!(
            call(
                &mut files,
                "read",
                json!({ "path": ro.join("db.txt"), "text": true })
            )
            .unwrap()["text"],
            "messages"
        );
        assert!(
            call(
                &mut files,
                "write",
                json!({ "path": ro.join("db.txt"), "text": "nope" })
            )
            .is_err()
        );

        // Stat missing file inside allowed root -> exists: false; outside -> Err
        assert_eq!(
            call(&mut files, "stat", json!({ "path": rw.join("new.txt") })).unwrap()["exists"],
            false
        );
        assert!(
            call(
                &mut files,
                "stat",
                json!({ "path": outside.join("secret.txt") })
            )
            .is_err()
        );

        // Write, append, read back, mkdir, remove inside `write`
        let file = rw.join("sub/note.txt");
        call(
            &mut files,
            "write",
            json!({ "path": file, "text": "hello ", "create_dirs": true }),
        )
        .unwrap();
        call(
            &mut files,
            "write",
            json!({ "path": file, "text": "world", "append": true }),
        )
        .unwrap();
        assert_eq!(
            call(&mut files, "read", json!({ "path": file, "text": true })).unwrap()["text"],
            "hello world"
        );
        assert_eq!(
            call(&mut files, "stat", json!({ "path": file })).unwrap(),
            json!({ "exists": true, "folder": false, "file": true, "size": 11 })
        );

        // Refuses writing through symlink or removing root
        assert!(
            call(
                &mut files,
                "write",
                json!({ "path": rw.join("link.txt"), "text": "x" })
            )
            .is_err()
        );
        assert!(call(&mut files, "remove", json!({ "path": rw })).is_err());

        // Overwriting an existing private (0600) file preserves its mode.
        {
            use std::os::unix::fs::PermissionsExt as _;
            let private = rw.join("token.txt");
            fs::write(&private, "old").unwrap();
            fs::set_permissions(&private, fs::Permissions::from_mode(0o600)).unwrap();
            call(
                &mut files,
                "write",
                json!({ "path": private, "text": "new-secret" }),
            )
            .unwrap();
            let mode = fs::metadata(&private).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "private file permissions must not widen");
            assert_eq!(fs::read_to_string(&private).unwrap(), "new-secret");
        }

        // Remove file and empty subdir
        assert_eq!(
            call(&mut files, "remove", json!({ "path": file })).unwrap()["removed"],
            true
        );
        assert_eq!(
            call(&mut files, "remove", json!({ "path": rw.join("sub") })).unwrap()["removed"],
            true
        );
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
        let mut files = Files::new(
            "importer",
            me,
            FileAccess::default(),
            grants,
            &WriteRoots::default(),
            Vec::new(),
        );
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
