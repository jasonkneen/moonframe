//! `ui.browser { folder, storage }`: a folder app, which shows a folder in
//! place of an address.

use super::*;

fn view(element: &str) -> Result<Node, String> {
    let source = format!("return mod {{ view = function() return {element} end }}");
    let dir = app(&[("web", &source)]);
    let workspace = Workspace::open(dir.path(), false);
    let slot = workspace.slot("web").unwrap();
    match slot.error() {
        Some(error) => Err(error.to_string()),
        None => Ok(slot.view().cloned().unwrap()),
    }
}

#[test]
fn a_browser_shows_a_folder_app_with_its_storage_kept_by_key() {
    let Ok(Node::Browser(browser)) =
        view(r#"ui.browser { id = "board", folder = "/tmp/acme/board", storage = "board.v2" }"#)
    else {
        panic!("expected a browser");
    };
    assert_eq!(browser.folder, Some(PathBuf::from("/tmp/acme/board")));
    assert_eq!(browser.storage.as_deref(), Some("board.v2"));
    assert_eq!(browser.url, None);
}

#[test]
fn a_folder_is_absolute_alone_and_storage_goes_with_it() {
    for (element, said) in [
        (r#"ui.browser { folder = "acme/board" }"#, "absolute path"),
        (
            r#"ui.browser { folder = "/tmp/acme", url = "https://example.com" }"#,
            "a `url` or a `folder`, not both",
        ),
        (
            r#"ui.browser { url = "https://example.com", storage = "x" }"#,
            "goes with `folder`",
        ),
        (
            r#"ui.browser { folder = "/tmp/acme", storage = "../x" }"#,
            "a storage key",
        ),
        (
            r#"ui.browser { folder = "/tmp/acme", storage = ".hidden" }"#,
            "a storage key",
        ),
    ] {
        let error = view(element).unwrap_err();
        assert!(error.contains(said), "{element}: {error}");
    }
}
