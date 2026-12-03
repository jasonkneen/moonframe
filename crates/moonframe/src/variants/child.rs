//! A variant run: the window `moonframe variants` starts for one variant,
//! told by `--variant-*` options. It reads the app's folders with the
//! variant's changes, keeps nothing (no state, settings or window place,
//! terminals only its own shells), and opens at the variant's size in the
//! appearance asked for, so each one is drawn the same way.

use {
    moonframe_packages::paths::{Variant, set_variant},
    std::{path::PathBuf, sync::OnceLock},
};

/// The options a variant run takes. Not in `--help`: `moonframe variants`
/// passes them.
pub(crate) const OVERLAY: &str = "--variant-overlay";
pub(crate) const APP: &str = "--variant-app";
pub(crate) const SIZE: &str = "--variant-size";
pub(crate) const LOOK: &str = "--variant-look";
pub(crate) const TITLE: &str = "--variant-title";
/// `I/N`: a live window, in cell I (from 0) of a grid of N over the screen.
pub(crate) const CELL: &str = "--variant-cell";
/// A file every live window of one variants folder zooms together by.
pub(crate) const SYNC: &str = "--variant-sync";

/// What this run was told.
#[derive(Clone, Debug, Default)]
pub(crate) struct Child {
    overlays: Vec<PathBuf>,
    app: Option<PathBuf>,
    size: Option<(f32, f32)>,
    dark: Option<bool>,
    title: Option<String>,
    cell: Option<(usize, usize)>,
    sync: Option<PathBuf>,
}

static CHILD: OnceLock<Child> = OnceLock::new();

impl Child {
    /// Whether `flag` is one of the options a variant run takes.
    pub(crate) fn owns(flag: &str) -> bool {
        [OVERLAY, APP, SIZE, LOOK, TITLE, CELL, SYNC].contains(&flag)
    }

    /// Takes the option `flag` and its value, if it is one of ours.
    pub(crate) fn take(&mut self, flag: &str, value: Option<String>) -> Result<bool, String> {
        if !Self::owns(flag) {
            return Ok(false);
        }
        let value = value.ok_or_else(|| format!("{flag} needs a value"))?;
        match flag {
            OVERLAY => self.overlays.push(PathBuf::from(value)),
            APP => self.app = Some(PathBuf::from(value)),
            SIZE => self.size = Some(size(&value)?),
            LOOK => {
                self.dark = Some(match value.as_str() {
                    "dark" => true,
                    "light" => false,
                    other => return Err(format!("{LOOK} is light or dark, not {other}")),
                });
            },
            CELL => self.cell = Some(cell(&value)?),
            SYNC => self.sync = Some(PathBuf::from(value)),
            _ => self.title = Some(value),
        }
        Ok(true)
    }

    /// Makes this run a variant run, when it was given any option of ours.
    pub(crate) fn start(self) {
        if self.overlays.is_empty() && self.app.is_none() && self.size.is_none() {
            return;
        }
        set_variant(Variant {
            overlays: self.overlays.clone(),
            app: self.app.clone(),
        });
        let _ = CHILD.set(self);
    }
}

/// `3/10`: cell 3 of 10.
fn cell(value: &str) -> Result<(usize, usize), String> {
    let parsed = value
        .split_once('/')
        .and_then(|(index, count)| Some((index.parse().ok()?, count.parse().ok()?)));
    match parsed {
        Some((index, count)) if index < count && count <= 26 => Ok((index, count)),
        _ => Err(format!("{CELL} is INDEX/COUNT, such as 0/4, not {value}")),
    }
}

/// `1280x800`.
fn size(value: &str) -> Result<(f32, f32), String> {
    let parsed = value
        .split_once('x')
        .and_then(|(width, height)| Some((width.parse().ok()?, height.parse().ok()?)));
    match parsed {
        Some((width, height)) if width >= 1. && height >= 1. => Ok((width, height)),
        _ => Err(format!(
            "{SIZE} is WIDTHxHEIGHT, such as 1280x800, not {value}"
        )),
    }
}

fn child() -> Option<&'static Child> {
    CHILD.get()
}

/// Whether this is a variant run, which keeps nothing.
pub(crate) fn running() -> bool {
    child().is_some()
}

/// The window's size for this variant.
pub(crate) fn size_asked() -> Option<(f32, f32)> {
    child().and_then(|child| child.size)
}

/// Dark (`Some(true)`) or light, when the run was told.
pub(crate) fn dark_asked() -> Option<bool> {
    child().and_then(|child| child.dark)
}

/// The window's title: the app's, with the variant's after it.
pub(crate) fn title(app: String) -> String {
    match child().and_then(|child| child.title.as_deref()) {
        Some(variant) => format!("{app} · {variant}"),
        None => app,
    }
}

/// The grid cell of a live window: `(index, count)`.
pub(crate) fn cell_asked() -> Option<(usize, usize)> {
    child().and_then(|child| child.cell)
}

/// The file live windows of one folder zoom together by.
pub(crate) fn sync_file() -> Option<&'static std::path::Path> {
    child().and_then(|child| child.sync.as_deref())
}

/// Whether the window is only drawn to a picture, never shown: a variant
/// run told to capture itself.
pub(crate) fn hidden() -> bool {
    running() && std::env::var_os("MOONFRAME_CAPTURE").is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_ours_or_not() -> Result<(), String> {
        let mut child = Child::default();
        assert!(!child.take("--user", Some("x".into()))?);
        assert!(child.take(SIZE, Some("1440x900".into()))?);
        assert!(child.take(LOOK, Some("dark".into()))?);
        assert_eq!(child.size, Some((1440., 900.)));
        assert_eq!(child.dark, Some(true));
        assert!(child.take(SIZE, Some("big".into())).is_err());
        assert!(child.take(LOOK, Some("dim".into())).is_err());
        assert!(child.take(OVERLAY, None).is_err());
        assert!(child.take(CELL, Some("2/4".into()))?);
        assert_eq!(child.cell, Some((2, 4)));
        assert!(child.take(CELL, Some("4/4".into())).is_err());
        Ok(())
    }
}
