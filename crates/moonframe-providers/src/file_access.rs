//! Which files a provider with the `files` capability may read: only ones
//! the user picked or dropped, which a mod its provider.toml names handed
//! it (`app:allow-files`). [`Providers::allow_files`](crate::Providers::allow_files)
//! takes the host's own answer to whether the user gave that mod each path,
//! and refuses any it did not.
//! Grants last until the app quits, as the user's picks do.
//!
//! ```toml
//! capabilities = ["files"]
//!
//! [files]
//! grants = ["importer"]   # the mods that may hand it files
//! ```
//!
//! Reading them is `files.rs` (the `files` feature). This part is always
//! built, so a manifest reads the same with or without the feature.

use {
    serde::Deserialize,
    std::{
        collections::{BTreeMap, BTreeSet},
        path::{Path, PathBuf},
        sync::{Arc, Mutex, PoisonError},
    },
};

/// Most files and folders a provider may be handed in one run.
const MAX_PATHS: usize = 4096;

/// A provider's `[files]` table, checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileAccess {
    /// The mods that may hand it files with `app:allow-files`.
    pub grants: Vec<String>,
}

/// The table as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FilesFile {
    #[serde(default)]
    grants: Vec<String>,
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
        if file.grants.is_empty() {
            return Err(NEEDS_GRANTS.to_owned());
        }
        Ok(Self {
            grants: file.grants,
        })
    }
}

/// What a provider with `files` and no way to be handed one is told.
pub(crate) const NEEDS_GRANTS: &str = "`files` needs `[files]` with `grants = [\"<mod>\"]`, the mods that hand it files the user picked";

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
