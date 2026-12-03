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

/// What this run was told.
#[derive(Clone, Debug, Default)]
pub(crate) struct Child {
    overlays: Vec<PathBuf>,
    app: Option<PathBuf>,
    size: Option<(f32, f32)>,
    dark: Option<bool>,
    title: Option<String>,
}

static CHILD: OnceLock<Child> = OnceLock::new();

impl Child {
    /// Whether `flag` is one of the options a variant run takes.
    pub(crate) fn owns(flag: &str) -> bool {
        [OVERLAY, APP, SIZE, LOOK, TITLE].contains(&flag)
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
        Ok(())
    }
}
