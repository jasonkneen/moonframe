//! `ui.browser { folder, storage }`: a folder app, which shows a folder in
//! place of an address.

use super::*;

/// An absolute folder on any platform: Windows wants a drive.
const ROOT: &str = if cfg!(windows) {
    "C:/tmp/acme"
} else {
    "/tmp/acme"
};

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
    let Ok(Node::Browser(browser)) = view(&format!(
        r#"ui.browser {{ id = "board", folder = "{ROOT}/board", storage = "board.v2" }}"#
    )) else {
        panic!("expected a browser");
    };
    assert_eq!(browser.folder, Some(PathBuf::from(format!("{ROOT}/board"))));
    assert_eq!(browser.storage.as_deref(), Some("board.v2"));
    assert_eq!(browser.url, None);
}

#[test]
fn a_folder_is_absolute_alone_and_storage_goes_with_it() {
    let folder = |rest: &str| format!(r#"ui.browser {{ folder = "{ROOT}"{rest} }}"#);
    for (element, said) in [
        (
            r#"ui.browser { folder = "acme/board" }"#.to_owned(),
            "absolute path",
        ),
        (
            folder(r#", url = "https://example.com""#),
            "a `url` or a `folder`, not both",
        ),
        (
            r#"ui.browser { url = "https://example.com", storage = "x" }"#.to_owned(),
            "goes with `folder`",
        ),
        (folder(r#", storage = "../x""#), "a storage key"),
        (folder(r#", storage = ".hidden""#), "a storage key"),
    ] {
        let error = view(&element).unwrap_err();
        assert!(error.contains(said), "{element}: {error}");
    }
}
