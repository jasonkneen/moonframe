//! `app.appearance.system_dark`: what the system is, whatever the window is.

use super::*;

#[test]
fn a_view_reads_whether_the_system_is_dark_whatever_the_window_is() {
    let source = r#"return mod { view = function(_, app)
  return ui.text(`{app.appearance.dark} {app.appearance.system_dark}`)
end }"#;
    let dir = app(&[("looks", source)]);
    let mut workspace = Workspace::open(dir.path(), false);
    let shown = |workspace: &Workspace| match workspace.slot("looks").unwrap().view() {
        Some(Node::Text(text)) => text.text.clone(),
        other => panic!("{other:?}"),
    };
    // Until the app says, as in checks: nothing to read.
    workspace.set_dark(false);
    assert_eq!(shown(&workspace), "false nil");
    // A light window over a dark system, then the system turning light.
    workspace.set_system_dark(true);
    assert_eq!(shown(&workspace), "false true");
    workspace.set_system_dark(false);
    assert_eq!(shown(&workspace), "false false");
}
