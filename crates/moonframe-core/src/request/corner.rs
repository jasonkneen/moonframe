//! `app:corner`: a screen corner that opens one of the app's mod windows,
//! for things dropped on it or a look: resting the pointer there a moment,
//! or dragging a file or text there, opens the mod `window` at that corner,
//! whose view takes the drop (`drop` on a row or column). `{ at, window }`
//! claims a corner for the sending mod, `{ release = true }` gives it back.

use {
    super::APP,
    crate::{Data, Error, ScreenCorner},
};

/// Which corner: one of the four, or `auto`, one macOS's Hot Corners leave
/// free.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CornerAt {
    Corner(ScreenCorner),
    Auto,
}

/// `app:corner`'s request.
#[derive(Clone, Debug, PartialEq)]
pub enum CornerRequest {
    /// The corner the sending mod watches, and the mod whose window opens.
    Claim { at: CornerAt, window: String },
    /// Stop watching the sending mod's corner.
    Release,
}

/// `{ at, window }` or `{ release = true }`.
pub(super) fn corner(msg: &Data) -> Result<CornerRequest, Error> {
    let fail = |problem: &str| Error::new(format!("`{APP}corner`: {problem}"));
    let usage = "takes { at = \"bottom-right\" (top-left, top-right, bottom-left, auto), window = \"<mod>\" } or { release = true }";
    let Data::Map(fields) = msg else {
        return Err(fail(usage));
    };
    if let Some(key) = fields
        .keys()
        .find(|key| !matches!(key.as_str(), "at" | "window" | "release"))
    {
        return Err(fail(&format!(
            "unknown key `{key}`; it takes at, window and release"
        )));
    }
    if let Some(release) = fields.get("release") {
        return match (release, fields.len()) {
            (Data::Bool(true), 1) => Ok(CornerRequest::Release),
            _ => Err(fail("`release = true` stands alone")),
        };
    }
    let at = match fields.get("at") {
        Some(Data::String(at)) if at == "auto" => CornerAt::Auto,
        Some(Data::String(at)) => {
            CornerAt::Corner(ScreenCorner::parse(at).ok_or_else(|| fail(usage))?)
        },
        _ => return Err(fail(usage)),
    };
    // The mods `app:window` opens, as it checks them.
    let window = match fields.get("window") {
        Some(Data::String(window)) => {
            super::window::mod_window(window).map_err(|problem| fail(&problem))?
        },
        _ => return Err(fail("`window` names the mod to open there")),
    };
    Ok(CornerRequest::Claim { at, window })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, Data)]) -> Data {
        Data::Map(
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
        )
    }

    #[test]
    fn a_corner_is_claimed_for_a_window_and_released() {
        assert_eq!(
            corner(&map(&[
                ("at", Data::from("bottom-right")),
                ("window", Data::from("drop"))
            ])),
            Ok(CornerRequest::Claim {
                at: CornerAt::Corner(ScreenCorner::BottomRight),
                window: "drop".into()
            })
        );
        assert_eq!(
            corner(&map(&[
                ("at", Data::from("auto")),
                ("window", Data::from("drop"))
            ])),
            Ok(CornerRequest::Claim {
                at: CornerAt::Auto,
                window: "drop".into()
            })
        );
        // A namespaced mod, as `app:window` takes.
        assert!(
            corner(&map(&[
                ("at", Data::from("auto")),
                ("window", Data::from("user:notes"))
            ]))
            .is_ok()
        );
        assert_eq!(
            corner(&map(&[("release", Data::Bool(true))])),
            Ok(CornerRequest::Release)
        );
        for (bad, said) in [
            (
                map(&[("at", Data::from("middle")), ("window", Data::from("drop"))]),
                "takes {",
            ),
            (map(&[("at", Data::from("auto"))]), "`window` names"),
            (
                map(&[
                    ("at", Data::from("auto")),
                    ("window", Data::from("Drop Zone")),
                ]),
                "not a mod's name",
            ),
            (
                map(&[("at", Data::from("auto")), ("window", Data::from("shell"))]),
                "the main window",
            ),
            (
                map(&[
                    ("release", Data::Bool(true)),
                    ("window", Data::from("drop")),
                ]),
                "stands alone",
            ),
            (map(&[("edge", Data::from("left"))]), "unknown key `edge`"),
        ] {
            let error = corner(&bad).unwrap_err().to_string();
            assert!(error.contains(said), "{error}");
        }
    }
}
