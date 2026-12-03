//! `app:variants`: opens one version of the app live, from a variants
//! folder `moonframe variants` drew, in a window of its own: `{ try =
//! "/abs/design/bar.variants", variant = "b" }`. The app takes it only in
//! Developer Mode, from the Variants tab's own mod, for the folder that
//! tab was written for, and never for a variant naming another build.

use {
    super::APP,
    crate::{Data, Error},
};

/// Longest folder path it takes.
const MAX_PATH: usize = 4096;

/// What `app:variants` asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct TryVariant {
    /// The variants folder, absolute.
    pub dir: String,
    /// Its letter: `b` or `B`.
    pub variant: String,
}

pub(super) fn variants(msg: &Data) -> Result<TryVariant, Error> {
    let fail = |problem: &str| Error::new(format!("`{APP}variants`: {problem}"));
    let Data::Map(fields) = msg else {
        return Err(fail(
            "takes { try = <variants folder>, variant = <letter> }",
        ));
    };
    if let Some(key) = fields
        .keys()
        .find(|key| !["try", "variant"].contains(&key.as_str()))
    {
        return Err(fail(&format!(
            "unknown key `{key}`; it takes try and variant"
        )));
    }
    let dir = match fields.get("try") {
        Some(Data::String(dir))
            if dir.len() <= MAX_PATH && std::path::Path::new(dir).is_absolute() =>
        {
            dir.clone()
        },
        _ => return Err(fail("`try` is the variants folder's absolute path")),
    };
    let variant = match fields.get("variant") {
        Some(Data::String(letter))
            if letter.len() == 1 && letter.chars().all(|c| c.is_ascii_alphabetic()) =>
        {
            letter.clone()
        },
        _ => return Err(fail("`variant` is one letter: \"b\"")),
    };
    Ok(TryVariant { dir, variant })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use {super::*, std::collections::BTreeMap};

    fn ask(pairs: &[(&str, &str)]) -> Result<TryVariant, Error> {
        let fields: BTreeMap<String, Data> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), Data::from(*value)))
            .collect();
        variants(&Data::Map(fields.into_iter().collect()))
    }

    #[test]
    fn takes_a_folder_and_a_letter() {
        let asked = ask(&[("try", "/v/bar.variants"), ("variant", "b")]).unwrap();
        assert_eq!(asked.dir, "/v/bar.variants");
        assert_eq!(asked.variant, "b");
        assert!(
            ask(&[("try", "bar.variants"), ("variant", "b")]).is_err(),
            "relative"
        );
        assert!(
            ask(&[("try", "/v"), ("variant", "bb")]).is_err(),
            "two letters"
        );
        assert!(
            ask(&[("try", "/v"), ("variant", "b"), ("x", "y")]).is_err(),
            "unknown key"
        );
        assert!(variants(&Data::from("b")).is_err());
    }
}
