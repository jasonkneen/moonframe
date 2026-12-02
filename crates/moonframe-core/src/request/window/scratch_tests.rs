use super::*;

/// An absolute folder on any platform: Windows wants a drive.
const NOTES: &str = if cfg!(windows) {
    "C:/tmp/snap/notes"
} else {
    "/tmp/snap/notes"
};

fn map(pairs: &[(&str, Data)]) -> Data {
    Data::Map(
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect(),
    )
}

#[test]
fn a_folder_opens_with_scratch_state_a_title_and_a_close_message() {
    let asked = window(&map(&[
        ("open", Data::from(NOTES)),
        ("state", Data::from("scratch")),
        ("title", Data::from("Notes (trying)")),
        ("closed", Data::from("tried")),
        ("send", Data::from("start")),
    ]));
    assert_eq!(
        asked,
        Ok(WindowRequest::Scratch(ScratchWindow {
            folder: PathBuf::from(NOTES),
            title: Some("Notes (trying)".to_owned()),
            send: Some(Data::from("start")),
            place: None,
            size: None,
            closed: Some(Data::from("tried")),
        }))
    );
}

#[test]
fn a_folder_needs_scratch_state_and_its_keys_need_a_folder() {
    for (msg, said) in [
        (
            map(&[("open", Data::from(NOTES))]),
            "state = \"scratch\"",
        ),
        (
            map(&[
                ("open", Data::from(NOTES)),
                ("state", Data::from("kept")),
            ]),
            "state = \"scratch\"",
        ),
        (
            map(&[
                ("open", Data::from(NOTES)),
                ("state", Data::from("scratch")),
                ("title", Data::from("")),
            ]),
            "`title` is text",
        ),
        (
            map(&[
                ("open", Data::from("notes")),
                ("state", Data::from("scratch")),
            ]),
            "`state` goes with a folder",
        ),
        (
            map(&[("open", Data::from("notes")), ("closed", Data::from("x"))]),
            "`closed` goes with a folder",
        ),
        (
            map(&[
                ("open", Data::from("snap/notes")),
                ("state", Data::from("scratch")),
            ]),
            "`state` goes with a folder",
        ),
    ] {
        let Err(error) = window(&msg) else {
            panic!("{msg:?} was taken");
        };
        assert!(error.to_string().contains(said), "{error}");
    }
}
