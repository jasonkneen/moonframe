use super::*;

#[test]
fn each_mod_keeps_its_own_storage_file_however_its_name_is_written() {
    let folder = Path::new("/kept");
    let file = |owner| storage_file(folder, owner, "board");
    assert_eq!(file("notes"), folder.join("notes").join("board.json"));
    // Names that would read alike, written apart.
    let names = [
        "acme:notes",
        "acme_notes",
        "acme-notes",
        "tally#b",
        "tally_b",
        "tally/tabs#main",
    ];
    let files: std::collections::BTreeSet<_> = names.iter().map(|name| file(name)).collect();
    assert_eq!(files.len(), names.len(), "{files:?}");
    assert_eq!(
        file("acme:notes"),
        folder.join("acme%3Anotes").join("board.json")
    );
}

#[test]
fn storage_is_saved_whole_and_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let file = storage_file(dir.path(), "notes", "board");
    assert!(load(&file).is_empty());
    let stored = Stored::from([("theme".to_owned(), "dark".to_owned())]);
    save(&file, &stored).unwrap();
    assert_eq!(load(&file), stored);
    assert_eq!(
        reported(r#"{"storage":{"theme":"light"}}"#),
        Some(Stored::from([("theme".to_owned(), "light".to_owned())]))
    );
    assert_eq!(reported(r#"{"other":1}"#), None);
    let big = format!(r#"{{"storage":{{"a":"{}"}}}}"#, "x".repeat(MAX_STORAGE + 1));
    assert_eq!(reported(&big), None);
}

#[test]
fn the_keeper_holds_the_latest_report_and_saves_it_as_the_page_goes() {
    let dir = tempfile::tempdir().unwrap();
    let file = storage_file(dir.path(), "notes", "board");
    save(
        &file,
        &Stored::from([("seed".to_owned(), "kept".to_owned())]),
    )
    .unwrap();
    let keeper = Keeper::new(Some(file.clone()));
    assert_eq!(
        keeper.current().get("seed").map(String::as_str),
        Some("kept")
    );
    for n in 0..100 {
        keeper.report(format!(r#"{{"storage":{{"n":"{n}"}}}}"#));
    }
    // Only the latest counts, read when asked for.
    assert_eq!(
        keeper.current(),
        Stored::from([("n".to_owned(), "99".to_owned())])
    );
    keeper.report(r#"{"storage":{"n":"last"}}"#.to_owned());
    drop(keeper);
    // The page gone, its last report reaches the file.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while load(&file).get("n").map(String::as_str) != Some("last") {
        assert!(std::time::Instant::now() < deadline, "{:?}", load(&file));
        std::thread::sleep(Duration::from_millis(10));
    }
    // Without a file, it is kept for the page alone.
    let passing = Keeper::new(None);
    passing.report(r#"{"storage":{"a":"1"}}"#.to_owned());
    assert_eq!(passing.current().len(), 1);
}

#[test]
fn a_page_begins_with_its_storage_after_its_doctype() {
    let stored = Stored::from([("<k>".to_owned(), "\"v\" & 'w'".to_owned())]);
    let page = seeded(b"\xEF\xBB\xBF <!DOCTYPE html><p>acme</p>", &stored);
    let page = String::from_utf8(page).unwrap();
    assert!(
        page.starts_with("\u{feff} <!DOCTYPE html><meta name=\"moonframe-storage\" content=\""),
        "{page}"
    );
    // The JSON is escaped as attribute text, never markup.
    assert!(
        page.contains("{&quot;&lt;k&gt;&quot;:&quot;\\&quot;v\\&quot; &amp; &#39;w&#39;&quot;}"),
        "{page}"
    );
    assert!(page.ends_with("\"><p>acme</p>"));
    let bare = String::from_utf8(seeded(b"<p>acme</p>", &Stored::new())).unwrap();
    assert_eq!(
        bare,
        "<meta name=\"moonframe-storage\" content=\"{}\"><p>acme</p>"
    );
}

#[test]
fn the_script_stands_a_storage_in_with_keys_as_properties() {
    let script = script();
    assert!(script.contains("new Proxy("));
    assert!(script.contains("meta[name=\"moonframe-storage\"]"));
    assert!(script.contains("window.ipc.postMessage"));
}
