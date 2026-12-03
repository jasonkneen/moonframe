//! Which files a provider with the `files` capability may access:
//! - files and folders the user picked or dropped, handed over by a mod its
//!   provider.toml names (`[files] grants`, via `app:allow-files`);
//! - optional declared read-only paths (`[files] read`);
//! - optional declared read+write paths (`[files] write`).
//!
//! ```toml
//! capabilities = ["files"]
//!
//! [files]
//! grants = ["importer"]         # mods that may hand it picked files
//! read = ["~/Library/Messages"] # optional declared read-only roots
//! write = ["~/Documents/Out"]   # optional declared read+write roots
//! ```
//!
//! File operations live in `files.rs` (the `files` feature). This part is
//! always built, so a manifest reads the same with or without the feature.

use {
    serde::Deserialize,
    std::{
        collections::{BTreeMap, BTreeSet},
        env,
        path::{Component, Path, PathBuf},
        sync::{Arc, Mutex, PoisonError},
    },
};

/// Most files and folders a provider may be handed in one run.
const MAX_PATHS: usize = 4096;
/// Most declared read or write roots in `[files]`.
const MAX_DECLARED: usize = 64;

/// A provider's `[files]` table, checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileAccess {
    /// The mods that may hand it files with `app:allow-files`.
    pub grants: Vec<String>,
    /// Declared read-only roots (`~/...` or absolute paths).
    pub read: Vec<String>,
    /// Declared read+write roots (`~/...` or absolute paths).
    pub write: Vec<String>,
}

/// The table as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FilesFile {
    #[serde(default)]
    grants: Vec<String>,
    #[serde(default)]
    read: Vec<String>,
    #[serde(default)]
    write: Vec<String>,
}

impl FileAccess {
    pub(crate) fn read(file: FilesFile) -> Result<Self, String> {
        if let Some(name) = file
            .grants
            .iter()
            .find(|name| !moonframe_core::entries::module_name(name))
        {
            return Err(format!(
                "`[files] grants` lists mods by name; `{name}` is not one"
            ));
        }
        validate_declared("read", &file.read)?;
        validate_declared("write", &file.write)?;
        if file.grants.is_empty() && file.read.is_empty() && file.write.is_empty() {
            return Err(NEEDS_GRANTS.to_owned());
        }
        Ok(Self {
            grants: file.grants,
            read: file.read,
            write: file.write,
        })
    }

    /// Declared roots that allow reading (both `read` and `write`), resolved.
    #[cfg_attr(not(feature = "files"), allow(dead_code))]
    pub(crate) fn read_roots(&self) -> Vec<PathBuf> {
        self.read
            .iter()
            .chain(&self.write)
            .filter_map(|raw| resolve_root(raw))
            .collect()
    }

    /// Declared roots that allow writing (`write` only), resolved.
    #[cfg_attr(not(feature = "files"), allow(dead_code))]
    pub(crate) fn write_roots(&self) -> Vec<PathBuf> {
        self.write
            .iter()
            .filter_map(|raw| resolve_root(raw))
            .collect()
    }
}

fn validate_declared(field: &str, paths: &[String]) -> Result<(), String> {
    if paths.len() > MAX_DECLARED {
        return Err(format!(
            "`[files] {field}` names at most {MAX_DECLARED} paths"
        ));
    }
    for raw in paths {
        if raw.is_empty() || raw.contains('\0') {
            return Err(format!("`[files] {field}`: empty or invalid path"));
        }
        let body = if let Some(rest) = raw.strip_prefix("~/") {
            if rest.starts_with(['/', '\\']) || Path::new(rest).is_absolute() {
                return Err(format!(
                    "`[files] {field}`: `{raw}` must not have leading `/` after `~/`"
                ));
            }
            Path::new(rest)
        } else if Path::new(raw).is_absolute() {
            Path::new(raw)
        } else {
            return Err(format!(
                "`[files] {field}`: `{raw}` must be an absolute path or start with `~/`"
            ));
        };
        if body
            .components()
            .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(format!("`[files] {field}`: `{raw}` may not contain `..`"));
        }
        if !body
            .components()
            .any(|part| matches!(part, Component::Normal(_)))
        {
            return Err(format!(
                "`[files] {field}`: `{raw}` is too wide; name a specific folder or file"
            ));
        }
    }
    Ok(())
}

/// Expands a leading `~/` against the user's home directory, refusing extra
/// leading separators (`~//...`) that would discard the home prefix.
#[cfg_attr(not(any(feature = "files", feature = "exec")), allow(dead_code))]
pub(crate) fn expand_home(raw: &Path) -> Option<PathBuf> {
    let text = raw.to_str()?;
    if let Some(rest) = text.strip_prefix("~/") {
        if rest.starts_with(['/', '\\']) || Path::new(rest).is_absolute() {
            return None;
        }
        let home = env::var_os("HOME")
            .or_else(|| env::var_os("USERPROFILE"))
            .map(PathBuf::from)?;
        Some(home.join(rest))
    } else {
        Some(raw.to_owned())
    }
}

/// Canonicalizes an existing path, or canonicalizes its nearest existing
/// ancestor and appends the remaining normal components.
#[cfg_attr(not(any(feature = "files", feature = "exec")), allow(dead_code))]
pub(crate) fn resolve_path(expanded: &Path) -> Option<PathBuf> {
    if let Ok(real) = expanded.canonicalize() {
        return Some(real);
    }
    let mut suffix = Vec::new();
    let mut cursor = expanded;
    while !cursor.exists() {
        let name = cursor.file_name()?;
        suffix.push(name.to_owned());
        cursor = cursor.parent()?;
    }
    let mut real = cursor.canonicalize().ok()?;
    for name in suffix.into_iter().rev() {
        real.push(name);
    }
    Some(real)
}

#[cfg_attr(not(any(feature = "files", feature = "exec")), allow(dead_code))]
fn resolve_root(raw: &str) -> Option<PathBuf> {
    let expanded = expand_home(Path::new(raw))?;
    resolve_path(&expanded)
}

/// What a provider with `files` and no grants or paths is told.
pub(crate) const NEEDS_GRANTS: &str = "`files` needs `[files]` with `grants`, `read`, or `write`";

/// All `[files] write` roots declared across every discovered provider AND
/// every still-running worker (including retained fallback workers after a
/// failed reload), shared with `exec` so neither a provider nor a sibling can
/// plant and run a binary.
#[derive(Clone, Default)]
pub(crate) struct WriteRoots(Arc<Mutex<WriteRootsState>>);

#[derive(Default)]
struct WriteRootsState {
    discovered: Vec<String>,
    active: BTreeMap<u64, Vec<String>>,
    next_id: u64,
}

/// RAII lease keeping a running `Files` worker's write roots registered until
/// that worker actually drops.
#[cfg_attr(not(feature = "files"), allow(dead_code))]
pub(crate) struct WriteRootLease {
    id: u64,
    roots: WriteRoots,
}

impl Drop for WriteRootLease {
    fn drop(&mut self) {
        self.roots
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .active
            .remove(&self.id);
    }
}

impl WriteRoots {
    pub(crate) fn refresh(
        &self,
        found: &BTreeMap<String, (PathBuf, Result<crate::Manifest, moonframe_core::Error>)>,
    ) {
        let mut roots = Vec::new();
        for (_, manifest) in found.values() {
            if let Ok(manifest) = manifest
                && let Some(files) = &manifest.files
            {
                roots.extend(files.write.iter().cloned());
            }
        }
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .discovered = roots;
    }

    /// Registers a running worker's write roots until the returned lease drops.
    #[cfg_attr(not(feature = "files"), allow(dead_code))]
    pub(crate) fn register(&self, roots: Vec<String>) -> Option<WriteRootLease> {
        if roots.is_empty() {
            return None;
        }
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.next_id += 1;
        let id = state.next_id;
        state.active.insert(id, roots);
        Some(WriteRootLease {
            id,
            roots: self.clone(),
        })
    }

    #[cfg(all(test, feature = "exec", unix))]
    pub(crate) fn from_raw(roots: Vec<String>) -> Self {
        Self(Arc::new(Mutex::new(WriteRootsState {
            discovered: roots,
            active: BTreeMap::new(),
            next_id: 0,
        })))
    }

    #[cfg_attr(not(feature = "exec"), allow(dead_code))]
    pub(crate) fn resolved(&self) -> Vec<PathBuf> {
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state
            .discovered
            .iter()
            .chain(state.active.values().flatten())
            .filter_map(|raw| resolve_root(raw))
            .collect()
    }
}

/// Files and folders mods handed providers this run, each provider's with
/// its folder: a provider of the same name elsewhere has none of them.
#[derive(Clone, Default)]
pub struct FileGrants {
    inner: Arc<Mutex<BTreeMap<String, Kept>>>,
}

#[derive(Default)]
struct Kept {
    folder: PathBuf,
    paths: BTreeSet<PathBuf>,
}

impl std::fmt::Debug for FileGrants {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileGrants").finish_non_exhaustive()
    }
}

impl FileGrants {
    /// Hands `provider`, in `folder`, the canonical `paths`.
    pub(crate) fn add(
        &self,
        provider: &str,
        folder: &Path,
        paths: &[PathBuf],
    ) -> Result<(), String> {
        let mut granted = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = granted.entry(provider.to_owned()).or_default();
        if kept.folder != folder {
            *kept = Kept {
                folder: folder.to_owned(),
                paths: BTreeSet::new(),
            };
        }
        if kept.paths.len() + paths.len() > MAX_PATHS {
            return Err(format!(
                "`{provider}` was already handed {MAX_PATHS} files and folders"
            ));
        }
        kept.paths.extend(paths.iter().cloned());
        Ok(())
    }

    /// Whether `provider`, in `folder`, was handed `real` (a canonical
    /// path), or a folder holding it.
    pub fn allows(&self, provider: &str, folder: &Path, real: &Path) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(provider)
            .filter(|kept| kept.folder == folder)
            .is_some_and(|kept| kept.paths.iter().any(|path| real.starts_with(path)))
    }
}

impl crate::Providers {
    /// Hands the provider `provider` the files and folders `paths`, for
    /// the mod `from`: only a mod its provider.toml names in `[files]
    /// grants` may, and, for an entry's provider, only one of its
    /// namespace; and only paths the user gave that mod, as `picked`
    /// answers for each (canonical) path: what the user picked (`app:pick`)
    /// or dropped for it. Answers the paths as kept (canonical).
    pub fn allow_files(
        &self,
        from: &str,
        provider: &str,
        paths: &[PathBuf],
        picked: &dyn Fn(&Path) -> bool,
    ) -> Result<Vec<PathBuf>, moonframe_core::Error> {
        let problem = |text: String| moonframe_core::Error::new(text);
        let (folder, manifest) = match self.found.get(provider) {
            Some((folder, Ok(manifest))) => (folder, manifest),
            Some((_, Err(error))) => {
                return Err(problem(format!("provider `{provider}`: {error}")));
            },
            None => return Err(problem(format!("there is no provider `{provider}`"))),
        };
        let grants = manifest
            .files
            .as_ref()
            .map(|access| access.grants.as_slice())
            .unwrap_or_default();
        if grants.is_empty() {
            return Err(problem(format!(
                "`{provider}` takes no files: its provider.toml needs `capabilities = [\"files\"]` and `[files] grants = [\"<mod>\"]`"
            )));
        }
        if !grants
            .iter()
            .map(String::as_str)
            .collect::<crate::Mods>()
            .allows(from)
        {
            return Err(problem(format!(
                "only the mods `{provider}`'s `[files] grants` names may hand it files, not `{from}`"
            )));
        }
        if let Some((namespace, _)) = provider.split_once(':')
            && from.split_once(':').map(|(theirs, _)| theirs) != Some(namespace)
        {
            return Err(problem(format!(
                "only a mod of `{namespace}` may hand `{provider}` files"
            )));
        }
        let real = paths
            .iter()
            .map(|path| {
                path.canonicalize()
                    .ok()
                    .filter(|real| picked(real))
                    .ok_or_else(|| {
                        problem(format!(
                            "the user did not pick {} for this mod",
                            path.display()
                        ))
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.options
            .file_grants
            .add(provider, folder, &real)
            .map_err(problem)?;
        tracing::info!(
            provider,
            from,
            count = real.len(),
            "files handed to a provider"
        );
        Ok(real)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
