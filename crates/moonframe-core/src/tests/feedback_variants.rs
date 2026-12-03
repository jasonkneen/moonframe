//! The sparkle window's Build variants: the shipped feedback mod starts an
//! agent that builds versions of the picked element, not one that changes
//! the app.

use super::*;

const FEEDBACK: &str = include_str!("../../../../app/mods/feedback/main.luau");

fn map(fields: &[(&str, Data)]) -> Data {
    Data::Map(
        fields
            .iter()
            .map(|(key, value)| ((*key).into(), value.clone()))
            .collect(),
    )
}

fn fixture() -> (tempfile::TempDir, Workspace) {
    let dir = app(&[("feedback", FEEDBACK)]);
    write(
        dir.path(),
        "main.luau",
        r#"return mod { view = function() return ui.mount "feedback" end }"#,
    );
    let workspace = Workspace::open(dir.path(), false);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    (dir, workspace)
}

/// Picks `element` as the window's Inspect would.
fn pick(workspace: &mut Workspace, element: &str) {
    let asker = ("asker", Data::from("feedback-window"));
    for pick in [
        map(&[asker.clone(), ("picking", Data::Bool(true))]),
        map(&[
            asker.clone(),
            ("picked", Data::Bool(true)),
            ("element", element.into()),
            ("report", format!("picked {element}").into()),
        ]),
    ] {
        workspace.send("feedback", "feedback", map(&[("inspected", pick)]));
    }
}

/// What the mod asked the `acp` provider to start, if anything.
fn started(workspace: &mut Workspace) -> Option<Data> {
    workspace
        .take_outbox()
        .into_iter()
        .find(|(provider, _, message)| provider == "acp" && message.get("start").is_some())
        .map(|(_, _, message)| message)
}

fn text<'a>(data: &'a Data, key: &str) -> &'a str {
    data.get(key).and_then(Data::as_str).unwrap_or_default()
}

#[test]
fn build_variants_needs_words_or_a_pick() {
    let (_dir, mut workspace) = fixture();
    let variants = map(&[("send", Data::Bool(true)), ("variants", Data::Bool(true))]);
    workspace.send("feedback", "feedback", variants);
    assert!(started(&mut workspace).is_none());
}

#[test]
fn build_variants_of_a_pick_asks_for_variants_with_the_pick() {
    let (_dir, mut workspace) = fixture();
    pick(&mut workspace, "text.status-text");
    workspace.take_outbox();
    let variants = map(&[("send", Data::Bool(true)), ("variants", Data::Bool(true))]);
    workspace.send("feedback", "feedback", variants);
    let start = started(&mut workspace).expect("an agent run");
    assert_eq!(text(&start, "start"), "Build variants of text.status-text");
    assert!(text(&start, "instructions").contains("moonframe variants"));
    assert!(text(&start, "instructions").contains("variants show DIR"));
    let context = start.get("context").expect("a context");
    assert_eq!(
        text(context, "inspect_element_selection"),
        "picked text.status-text"
    );
}

#[test]
fn send_still_asks_for_a_change() {
    let (_dir, mut workspace) = fixture();
    workspace.send(
        "feedback",
        "feedback",
        map(&[
            ("send", Data::Bool(true)),
            ("value", "Make it taller".into()),
        ]),
    );
    let start = started(&mut workspace).expect("an agent run");
    assert_eq!(text(&start, "start"), "Make it taller");
    assert!(!text(&start, "instructions").contains("moonframe variants"));
}
