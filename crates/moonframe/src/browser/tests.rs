use {
    super::{BACKLOG, Browser, Browsers, Control, Data, Event, folder, shows},
    gpui_kit::{Bounds, point, px, size},
    moonframe_core::Look,
    std::{collections::BTreeMap, path::PathBuf, rc::Rc, sync::Arc},
};

fn element(id: &str, url: Option<&str>) -> Browser {
    Browser {
        look: Look::default(),
        id: id.to_owned(),
        url: url.map(str::to_owned),
        zoom: 1.0,
        navigate: Some(Data::Map(BTreeMap::from([(
            "go".to_owned(),
            Data::Bool(true),
        )]))),
        loading: Some(Data::String("loading".to_owned())),
        folder: None,
        storage: None,
    }
}

fn browsers() -> Browsers {
    Browsers::new(Arc::new(|| {}))
}

#[test]
fn pages_are_kept_by_mod_and_id_and_bounded() {
    let mut browsers = browsers();
    let first = browsers.open("docs", &element("a", None)).unwrap();
    let again = browsers.open("docs", &element("a", None)).unwrap();
    assert!(Rc::ptr_eq(&first, &again));
    assert!(!Rc::ptr_eq(
        &first,
        &browsers.open("other", &element("a", None)).unwrap()
    ));
    for id in ["b", "c", "d"] {
        browsers.open("docs", &element(id, None)).unwrap();
    }
    let refused = browsers.open("docs", &element("e", None));
    assert!(refused.is_err_and(|error| error.contains("already has")));
}

#[test]
fn a_new_url_from_the_mod_navigates_and_the_same_one_does_not() {
    let mut browsers = browsers();
    let page = browsers
        .open("docs", &element("a", Some("https://a.test/")))
        .unwrap();
    // Not built yet: the first address waits for the view.
    assert_eq!(
        page.state.borrow().pending.as_deref(),
        Some("https://a.test/")
    );
    page.state.borrow_mut().pending = None;
    browsers
        .open("docs", &element("a", Some("https://a.test/")))
        .unwrap();
    assert_eq!(page.state.borrow().pending, None);
    browsers
        .open("docs", &element("a", Some("https://b.test/")))
        .unwrap();
    assert_eq!(
        page.state.borrow().pending.as_deref(),
        Some("https://b.test/")
    );
}

#[test]
fn reports_become_the_messages_the_mod_asked_for() {
    let mut browsers = browsers();
    let page = browsers.open("docs", &element("a", None)).unwrap();
    let started = page.report(Event::Started("https://a.test/".to_owned()));
    let field = |msg: &Data, key: &str| match msg {
        Data::Map(map) => map.get(key).cloned(),
        _ => None,
    };
    assert_eq!(started.len(), 2);
    // A string message is wrapped; a table one gets the fields added.
    assert_eq!(
        field(&started[0], "msg"),
        Some(Data::String("loading".to_owned()))
    );
    assert_eq!(field(&started[0], "loading"), Some(Data::Bool(true)));
    assert_eq!(field(&started[1], "go"), Some(Data::Bool(true)));
    assert_eq!(
        field(&started[1], "url"),
        Some(Data::String("https://a.test/".to_owned()))
    );
    assert_eq!(field(&started[1], "loading"), Some(Data::Bool(true)));
    // The load ending is news; the same report again is not.
    let finished = page.report(Event::Finished("https://a.test/".to_owned()));
    assert_eq!(finished.len(), 2);
    assert_eq!(field(&finished[1], "loading"), Some(Data::Bool(false)));
    assert_eq!(
        page.report(Event::Finished("https://a.test/".to_owned()))
            .len(),
        1
    );
    let titled = page.report(Event::Title("A".to_owned()));
    assert_eq!(
        field(&titled[0], "title"),
        Some(Data::String("A".to_owned()))
    );
    // A popup's address opens in the page; anything else is ignored.
    assert!(page.report(Event::Open("vscode://x".to_owned())).is_empty());
    assert_eq!(page.state.borrow().pending, None);
    // Nor a file, which a web page must not reach.
    assert!(
        page.report(Event::Open("file:///etc/passwd".to_owned()))
            .is_empty()
    );
    assert_eq!(page.state.borrow().pending, None);
    page.report(Event::Open("https://c.test/".to_owned()));
    assert_eq!(
        page.state.borrow().pending.as_deref(),
        Some("https://c.test/")
    );
}

#[test]
fn typed_addresses_load_even_the_one_shown() {
    let mut browsers = browsers();
    let page = browsers
        .open("docs", &element("a", Some("https://a.test/")))
        .unwrap();
    page.state.borrow_mut().pending = None;
    assert!(browsers.visit("docs", "a", "a.test/"));
    assert_eq!(
        page.state.borrow().pending.as_deref(),
        Some("https://a.test/")
    );
    assert!(browsers.visit("docs", "a", "two words"));
    assert_eq!(
        page.state.borrow().pending.as_deref(),
        Some("https://duckduckgo.com/?q=two+words")
    );
    assert!(!browsers.visit("docs", "a", "  "));
    assert!(!browsers.visit("docs", "b", "a.test"));
    // The mod's address still stands: a new render does not undo it.
    assert_eq!(page.address().as_deref(), Some("https://a.test/"));
}

#[test]
fn a_folder_app_starts_on_its_index_and_another_storage_is_another_page() {
    let dir = tempfile::tempdir().unwrap();
    let mut browsers = browsers().keeping_storage(Some(dir.path().to_path_buf()));
    let app = |id: &str, storage: Option<&str>| Browser {
        folder: Some(PathBuf::from("/tmp/acme")),
        storage: storage.map(str::to_owned),
        ..element(id, None)
    };
    let page = browsers
        .open("notes", &app("board", Some("board")))
        .unwrap();
    assert_eq!(
        page.state.borrow().pending.as_deref(),
        Some(folder::start().as_str())
    );
    let same = browsers
        .open("notes", &app("board", Some("board")))
        .unwrap();
    assert!(Rc::ptr_eq(&page, &same));
    // Two browser IDs with the same owner and storage key share one keeper.
    let twin = browsers
        .open("notes", &app("board-2", Some("board")))
        .unwrap();
    assert!(!Rc::ptr_eq(&page, &twin));
    assert!(Arc::ptr_eq(
        &page.folder.as_ref().unwrap().keeper,
        &twin.folder.as_ref().unwrap().keeper
    ));
    page.folder
        .as_ref()
        .unwrap()
        .keeper
        .report(r#"{"storage":{"shared":"yes"}}"#.to_owned());
    assert_eq!(
        twin.folder
            .as_ref()
            .unwrap()
            .keeper
            .current()
            .get("shared")
            .map(String::as_str),
        Some("yes")
    );
    // Replacing a folder page and flushing saves all pending storage to disk.
    let other = browsers.open("notes", &app("board", None)).unwrap();
    assert!(!Rc::ptr_eq(&page, &other));
    browsers.flush();
    let file = folder::storage::storage_file(dir.path(), "notes", "board");
    assert_eq!(
        folder::storage::load(&file)
            .get("shared")
            .map(String::as_str),
        Some("yes")
    );
    // A runtime sandbox failure marks the page failed and clears its view.
    assert!(other.control(Control::Failed("origin was not opaque".to_owned())));
    assert_eq!(other.failed().as_deref(), Some("origin was not opaque"));
    let web = browsers
        .open("notes", &element("board", Some("https://a.test/")))
        .unwrap();
    assert!(web.folder.is_none());
    // A folder app's address is the host's own, never the system's.
    assert_eq!(other.command(moonframe_core::BrowserCommand::Open), None);
}

#[test]
fn control_events_survive_report_backlog_and_ignore_replaced_views() {
    let mut browsers = browsers();
    let noisy = browsers.open("docs", &element("noisy", None)).unwrap();
    let app = |storage: Option<&str>| Browser {
        folder: Some(PathBuf::from("/tmp/acme")),
        storage: storage.map(str::to_owned),
        ..element("board", None)
    };
    let old = browsers.open("notes", &app(Some("a"))).unwrap();
    let old_outbox = old.outbox.clone();
    // Flood the report queue well past BACKLOG, then queue a control event.
    for n in 0..(BACKLOG + 64) {
        noisy.outbox.report(Event::Title(format!("title-{n}")));
    }
    old_outbox.control(Control::Failed("old view failed".to_owned()));
    // Replace the page before take() drains the old view's queued events.
    let replacement = browsers.open("notes", &app(Some("b"))).unwrap();
    assert!(!Rc::ptr_eq(&old, &replacement));
    old_outbox.report(Event::Title("stale title".to_owned()));
    old_outbox.control(Control::Verified);
    // Queue a control event for the replacement page past the noisy burst too.
    let (_, failed) = browsers.take();
    assert!(!failed);
    assert_eq!(replacement.failed(), None);
    assert_eq!(replacement.state.borrow().title, "");

    // Now verify the replacement page's own control event survives a burst.
    for n in 0..(BACKLOG + 64) {
        noisy.outbox.report(Event::Title(format!("burst-{n}")));
    }
    replacement
        .outbox
        .control(Control::Failed("sandbox failed".to_owned()));
    let (_, failed) = browsers.take();
    assert!(failed);
    assert_eq!(replacement.failed().as_deref(), Some("sandbox failed"));
}

#[test]
fn covered_or_clipped_pages_hide() {
    let at = |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    let page = at(0., 0., 100., 100.);
    assert!(shows(page, &[]));
    assert!(shows(page, &[at(100., 0., 20., 20.)]));
    assert!(!shows(page, &[at(90., 90., 20., 20.)]));
    assert!(!shows(at(0., 0., 0., 100.), &[]));
}
