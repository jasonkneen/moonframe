//! A variant run (`moonframe variants`): the app as it is, with a folder of
//! changed files laid over it, another checkout's app folder in place of
//! its own, or both, so several versions of one app can be drawn and
//! compared side by side.

use {
    super::Folders,
    moonframe_core::Roots,
    std::{path::PathBuf, sync::OnceLock},
};

/// What a variant run changes in the app's folders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Variant {
    /// Laid over every layer, in order: only the files this variant
    /// changes, laid out like the app's folder (`mods/status/main.luau`,
    /// `style.luau`).
    pub overlays: Vec<PathBuf>,
    /// Read in place of the app's own folder: the same app in another
    /// checkout or worktree.
    pub app: Option<PathBuf>,
}

static VARIANT: OnceLock<Variant> = OnceLock::new();

/// Makes this run a variant run; only the first call counts.
pub fn set_variant(variant: Variant) {
    let _ = VARIANT.set(variant);
}

/// This run's variant, if it is one.
pub fn variant() -> Option<&'static Variant> {
    VARIANT.get()
}

impl Folders {
    /// `roots` as this run's variant changes them, if it is one.
    pub(super) fn with_variant(&self, roots: Roots) -> Roots {
        match variant() {
            Some(variant) => self.changed_by(roots, variant),
            None => roots,
        }
    }

    /// `roots` with `variant`'s app folder read in place of the app's own
    /// (the profile's app, the host's, else the built-in one), and its
    /// overlays on top.
    fn changed_by(&self, roots: Roots, variant: &Variant) -> Roots {
        let roots = match &variant.app {
            Some(other) => {
                let own = self.app().unwrap_or_else(|| self.builtin.clone());
                roots.moved(&own, other)
            },
            None => roots,
        };
        variant
            .overlays
            .iter()
            .fold(roots, |roots, overlay| roots.over(overlay.clone()))
    }
}

#[cfg(test)]
mod tests {
    use {super::*, std::path::Path};

    fn folders(builtin: &Path, user: &Path) -> Folders {
        Folders {
            builtin: builtin.to_owned(),
            host: None,
            user: Some(user.to_owned()),
            profile: None,
            bundled: None,
        }
    }

    #[test]
    fn the_overlay_goes_on_top_and_the_other_app_replaces_the_builtin() {
        let folders = folders(Path::new("/app"), Path::new("/user"));
        let roots = folders.changed_by(folders.own_roots(), &Variant {
            overlays: vec!["/quiet".into(), "/variants/b".into()],
            app: Some("/other/app".into()),
        });
        let layers: Vec<&Path> = roots.layers().collect();
        assert_eq!(layers, [
            Path::new("/other/app"),
            Path::new("/user"),
            Path::new("/quiet"),
            Path::new("/variants/b")
        ]);
    }

    #[test]
    fn no_variant_changes_nothing() {
        let folders = folders(Path::new("/app"), Path::new("/user"));
        let roots = folders.changed_by(folders.own_roots(), &Variant::default());
        assert_eq!(roots, folders.own_roots());
    }
}
