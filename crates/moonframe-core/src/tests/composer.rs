use super::*;

const COMPONENT: &str = include_str!("../../../../app/components/composer.luau");

/// The input row of `composer` built with `props`: attach, field, actions, trailing.
fn composer_line(props: &str) -> Vec<Node> {
    let source = format!(
        "local composer = use \"composer\"\nreturn mod {{ view = function()\n  return composer {{ \
         {props} }}\nend }}\n"
    );
    let dir = app(&[("comp", &source)]);
    write(dir.path(), "components/composer.luau", COMPONENT);
    let workspace = Workspace::open(dir.path(), false);
    let slot = workspace.slot("comp").unwrap();
    assert_eq!(slot.error().map(ToString::to_string), None);
    let Some(Node::Stack(root)) = slot.view() else {
        panic!("expected composer column");
    };
    let Some(Node::Stack(line)) = root.children.last() else {
        panic!("expected composer input row");
    };
    line.children.clone()
}

#[test]
fn composer_draws_send_button_by_default() {
    let line = composer_line(r#"change = "draft", submit = "send", send = "send""#);
    let Some(Node::Stack(button)) = line.last() else {
        panic!("expected trailing send row");
    };
    assert!(button.look.class.iter().any(|c| c == "composer-send"));
    assert!(!button.look.class.iter().any(|c| c == "composer-stop"));
    assert_eq!(button.extras.tooltip.as_deref(), Some("Send (Enter)"));
    assert_eq!(
        button.action,
        Some(Action::Send {
            msg: Data::String("send".into()),
            to: None,
        })
    );
    assert!(matches!(
        button.children.first(),
        Some(Node::Icon(icon)) if icon.name.name() == "arrow-up"
    ));
}

#[test]
fn composer_turns_send_into_stop_when_stop_is_set() {
    let line =
        composer_line(r#"change = "draft", submit = "send", send = "send", stop = "cancel""#);
    let Some(Node::Stack(button)) = line.last() else {
        panic!("expected trailing stop row");
    };
    assert!(button.look.class.iter().any(|c| c == "composer-send"));
    assert!(button.look.class.iter().any(|c| c == "composer-stop"));
    assert_eq!(button.extras.tooltip.as_deref(), Some("Stop"));
    assert_eq!(
        button.action,
        Some(Action::Send {
            msg: Data::String("cancel".into()),
            to: None,
        })
    );
    assert!(matches!(
        button.children.first(),
        Some(Node::Icon(icon)) if icon.name.name() == "square"
    ));
}

#[test]
fn composer_replaces_send_button_with_trailing_element() {
    let line = composer_line(
        r#"change = "draft", send = "send", stop = "cancel", trailing = ui.button { "Queue", msg = "queue" }"#,
    );
    let Some(Node::Button(button)) = line.last() else {
        panic!("expected custom trailing button, got {:?}", line.last());
    };
    assert_eq!(button.label, "Queue");
    assert_eq!(
        button.action,
        Some(Action::Send {
            msg: Data::String("queue".into()),
            to: None,
        })
    );
}
