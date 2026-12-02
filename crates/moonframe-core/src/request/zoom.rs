//! `app:zoom`: the page zoom, one scale for every window of the app, as a
//! settings page's "Page size" sets it: `{ scale = 1.25 }`, 0.8 to 2.
//! The app keeps it across launches and shares it as `app.zoom`.

use {
    super::APP,
    crate::{Data, Error},
};

/// The smallest and largest zoom: 80% and 200%.
pub const MIN_ZOOM: f32 = 0.8;
pub const MAX_ZOOM: f32 = 2.0;

/// `{ scale }`.
pub(super) fn zoom(msg: &Data) -> Result<f32, Error> {
    let fail = |problem: &str| Error::new(format!("`{APP}zoom`: {problem}"));
    let Data::Map(fields) = msg else {
        return Err(fail("takes { scale = <0.8 to 2> }"));
    };
    if let Some(key) = fields.keys().find(|key| key.as_str() != "scale") {
        return Err(fail(&format!("unknown key `{key}`; it takes scale")));
    }
    let scale = match fields.get("scale") {
        Some(Data::Integer(scale)) => *scale as f32,
        Some(Data::Number(scale)) => *scale as f32,
        Some(_) => return Err(fail("`scale` is a number, 0.8 to 2")),
        None => return Err(fail("needs `scale`, 0.8 to 2: 1 for 100%")),
    };
    if !(MIN_ZOOM..=MAX_ZOOM).contains(&scale) {
        return Err(fail(&format!("`scale` {scale} is not within 0.8 to 2")));
    }
    Ok(scale)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn scale(value: Data) -> Data {
        Data::Map([("scale".to_owned(), value)].into())
    }

    #[test]
    fn a_zoom_is_a_scale_from_eighty_to_two_hundred_percent() {
        assert_eq!(zoom(&scale(Data::Number(1.25))), Ok(1.25));
        assert_eq!(zoom(&scale(Data::Integer(2))), Ok(2.));
        assert_eq!(zoom(&scale(Data::Number(0.8))), Ok(0.8));
        for (bad, said) in [
            (scale(Data::Number(0.75)), "not within"),
            (scale(Data::Number(2.05)), "not within"),
            (scale(Data::from("125%")), "is a number"),
            (Data::Map(Default::default()), "needs `scale`"),
            (Data::Number(1.25), "takes { scale"),
            (
                Data::Map(
                    [
                        ("scale".to_owned(), Data::Number(1.)),
                        ("window".to_owned(), Data::from("notes")),
                    ]
                    .into(),
                ),
                "unknown key `window`",
            ),
        ] {
            let error = zoom(&bad).unwrap_err().to_string();
            assert!(error.contains(said), "{error}");
        }
    }
}
