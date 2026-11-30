use super::*;

fn map(pairs: &[(&str, Data)]) -> Data {
    Data::Map(
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect(),
    )
}

fn field(msg: &Data, key: &str) -> Option<Data> {
    match msg {
        Data::Map(map) => map.get(key).cloned(),
        _ => None,
    }
}

#[test]
fn both_requests_need_a_reply_and_take_nothing_else() {
    assert_eq!(
        selection(&map(&[("reply", Data::from("grab"))])),
        Ok(SelectionRequest {
            reply: Data::from("grab")
        })
    );
    assert_eq!(
        accessibility(&map(&[
            ("prompt", Data::Bool(true)),
            ("reply", Data::from("ax"))
        ])),
        Ok(AccessibilityRequest {
            prompt: true,
            reply: Data::from("ax")
        })
    );
    for (refused, said) in [
        (selection(&map(&[])).map(|_| ()), "needs `reply`"),
        (
            selection(&map(&[("reply", Data::Nil), ("copy", Data::Bool(true))])).map(|_| ()),
            "unknown key `copy`",
        ),
        (
            accessibility(&map(&[("prompt", Data::from("yes")), ("reply", Data::Nil)])).map(|_| ()),
            "true or false",
        ),
        (accessibility(&Data::Bool(true)).map(|_| ()), "takes {"),
    ] {
        let error = refused.unwrap_err().to_string();
        assert!(error.contains(said), "{error}");
    }
}

#[test]
fn the_answer_carries_the_selection_and_where_it_was() {
    let asked = SelectionRequest {
        reply: Data::from("grab"),
    };
    let answer = asked.answer(Ok(FrontSelection {
        app: FrontApp {
            name: "Acme".into(),
            bundle: Some("com.acme.reader".into()),
            pid: 42,
        },
        title: Some("Notes ".repeat(500)),
        url: Some("https://acme.example/notes".into()),
        text: Some("selected words".into()),
        html: Some("<b>selected</b> words".into()),
        rtf: Some("x".repeat(MAX_SELECTION + 1)),
        via: Some("copy"),
    }));
    assert_eq!(field(&answer, "msg"), Some(Data::from("grab")));
    let Some(Data::Map(app)) = field(&answer, "app") else {
        panic!("no app")
    };
    assert_eq!(app.get("bundle"), Some(&Data::from("com.acme.reader")));
    assert_eq!(app.get("pid"), Some(&Data::Integer(42)));
    assert_eq!(field(&answer, "text"), Some(Data::from("selected words")));
    assert_eq!(field(&answer, "via"), Some(Data::from("copy")));
    let Some(Data::String(title)) = field(&answer, "title") else {
        panic!("no title")
    };
    assert_eq!(title.len(), MAX_TITLE);
    // Every field a mod can send on.
    let Data::Map(fields) = &answer else {
        panic!("a map")
    };
    assert!(fields.values().all(|value| match value {
        Data::String(text) => text.len() <= crate::read::MAX_DOCUMENT,
        _ => true,
    }));
    // Too long to carry whole: left out.
    assert_eq!(field(&answer, "rtf"), None);
    let failed = asked.answer(Err("Accessibility is off".into()));
    assert_eq!(
        field(&failed, "error"),
        Some(Data::from("Accessibility is off"))
    );
}

#[test]
fn long_text_is_cut_on_a_characters_edge() {
    let text = "é".repeat(MAX_SELECTION);
    let cut = cut(text, MAX_SELECTION);
    assert!(cut.len() <= MAX_SELECTION);
    assert!(cut.chars().all(|c| c == 'é'));
}
