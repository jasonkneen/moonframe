use super::*;

#[test]
fn each_mod_keeps_its_own_storage_file_however_its_name_is_written() {
    let folder = Path::new("/kept");
    let file = |owner, key| storage_file(folder, owner, key);
    assert_eq!(
        file("notes", "board"),
        folder.join("notes").join("board.json")
    );
    // Names that would read alike or collide on case-insensitive filesystems
    // (APFS, NTFS) are written apart even after ASCII case folding.
    let names = [
        "acme:notes",
        "acme_notes",
        "acme-notes",
        "Acme:Notes",
        "board",
        "Board",
        "BOARD",
        "tally#b",
        "tally_b",
        "tally/tabs#main",
    ];
    let folded_owners: std::collections::BTreeSet<_> = names
        .iter()
        .map(|name| file(name, "board").to_string_lossy().to_ascii_lowercase())
        .collect();
    assert_eq!(folded_owners.len(), names.len(), "{folded_owners:?}");
    assert_eq!(
        file("acme:notes", "board"),
        folder.join("acme%3Anotes").join("board.json")
    );
    assert_eq!(
        file("Board", "board"),
        folder.join("%42oard").join("board.json")
    );
    // Distinct storage keys differing only by case stay apart too.
    let keys = ["board", "Board", "BOARD", "board.v2", "board_v2"];
    let folded_keys: std::collections::BTreeSet<_> = keys
        .iter()
        .map(|key| file("notes", key).to_string_lossy().to_ascii_lowercase())
        .collect();
    assert_eq!(folded_keys.len(), keys.len(), "{folded_keys:?}");
    // Long uppercase instance names hash to a bounded component and still save.
    let long_a = format!(
        "{}:{}/{}#{}",
        "A".repeat(48),
        "B".repeat(48),
        "C".repeat(24),
        "D".repeat(64)
    );
    let long_b = format!(
        "{}:{}/{}#{}",
        "A".repeat(48),
        "B".repeat(48),
        "C".repeat(24),
        "E".repeat(64)
    );
    let dir = tempfile::tempdir().unwrap();
    let path_a = storage_file(dir.path(), &long_a, "board");
    let path_b = storage_file(dir.path(), &long_b, "board");
    assert_ne!(path_a, path_b);
    let component = path_a
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap();
    assert!(component.starts_with('_'));
    assert!(component.len() <= MAX_COMPONENT, "{component}");
    let stored = Stored::from([("kept".to_owned(), "yes".to_owned())]);
    save(&path_a, &stored).unwrap();
    assert_eq!(load(&path_a), stored);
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
    let deadline = Instant::now() + Duration::from_secs(5);
    while load(&file).get("n").map(String::as_str) != Some("last") {
        assert!(Instant::now() < deadline, "{:?}", load(&file));
        std::thread::sleep(Duration::from_millis(10));
    }
    // Without a file, it is kept for the page alone.
    let passing = Keeper::new(None);
    passing.report(r#"{"storage":{"a":"1"}}"#.to_owned());
    assert_eq!(passing.current().len(), 1);
    passing.flush();
}

#[test]
fn reloading_right_after_a_write_still_saves_the_change() {
    let dir = tempfile::tempdir().unwrap();
    let file = storage_file(dir.path(), "notes", "reload");
    let keeper = Keeper::new(Some(file.clone()));
    keeper.report(r#"{"storage":{"count":"1"}}"#.to_owned());
    // Consume `pending` immediately as a reload does before the worker runs.
    assert_eq!(keeper.current().get("count").map(String::as_str), Some("1"));
    // Even without another report or drop, the worker must still persist it.
    let deadline = Instant::now() + Duration::from_secs(5);
    while load(&file).get("count").map(String::as_str) != Some("1") {
        assert!(Instant::now() < deadline, "{:?}", load(&file));
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn flush_saves_recent_changes_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let file = storage_file(dir.path(), "notes", "quit");
    let keeper = Keeper::new(Some(file.clone()));
    keeper.report(r#"{"storage":{"theme":"dark"}}"#.to_owned());
    // Consuming pending first must not make flush skip saving.
    assert_eq!(
        keeper.current().get("theme").map(String::as_str),
        Some("dark")
    );
    keeper.flush();
    assert_eq!(load(&file).get("theme").map(String::as_str), Some("dark"));
    // Another write without `current()` also reaches disk on flush.
    keeper.report(r#"{"storage":{"theme":"light"}}"#.to_owned());
    keeper.flush();
    assert_eq!(load(&file).get("theme").map(String::as_str), Some("light"));
}

#[test]
fn concurrent_saves_to_the_same_file_never_clash() {
    let dir = tempfile::tempdir().unwrap();
    let file = storage_file(dir.path(), "notes", "shared");
    std::thread::scope(|scope| {
        for worker in 0..8 {
            let file = file.clone();
            scope.spawn(move || {
                for step in 0..25 {
                    let stored = Stored::from([
                        ("worker".to_owned(), worker.to_string()),
                        ("step".to_owned(), step.to_string()),
                    ]);
                    save(&file, &stored).unwrap();
                    let read = load(&file);
                    assert!(read.contains_key("worker") && read.contains_key("step"));
                }
            });
        }
    });
    let final_state = load(&file);
    assert!(final_state.contains_key("worker") && final_state.contains_key("step"));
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
    // Leading HTML comments before the doctype must not push the doctype after
    // the storage meta (which would trigger quirks mode).
    for prefix in [
        "<!-- MIT License -->\n<!DOCTYPE html>",
        "\u{feff} <!-- a --> \n <!-- b --> <!doctype html>",
        "<!--><!---><!DOCTYPE html>",
    ] {
        let input = format!("{prefix}<p>ok</p>");
        let out = String::from_utf8(seeded(input.as_bytes(), &Stored::new())).unwrap();
        assert_eq!(
            out,
            format!("{prefix}<meta name=\"moonframe-storage\" content=\"{{}}\"><p>ok</p>")
        );
    }
    // An unclosed comment has no doctype and falls back cleanly.
    let unclosed =
        String::from_utf8(seeded(b"<!-- <!DOCTYPE html><p>ok</p>", &Stored::new())).unwrap();
    assert!(unclosed.starts_with("<meta name=\"moonframe-storage\" content=\"{}\"><!-- "));
    let bare = String::from_utf8(seeded(b"<p>acme</p>", &Stored::new())).unwrap();
    assert_eq!(
        bare,
        "<meta name=\"moonframe-storage\" content=\"{}\"><p>acme</p>"
    );
}

#[test]
fn probe_messages_are_recognised_without_parsing_storage_reports() {
    assert_eq!(probe(r#"{"opaque":true}"#), Some(Probe::Opaque));
    assert_eq!(
        probe(r#"{"unboxed":"http://moonframe-app.app"}"#),
        Some(Probe::Unboxed("http://moonframe-app.app".to_owned()))
    );
    assert_eq!(probe(r#"{"storage":{"a":"1"}}"#), None);
    assert_eq!(probe(r#"{"unboxed":"x","extra":1}"#), None);
    let huge = format!(r#"{{"unboxed":"{}"}}"#, "a".repeat(2048));
    assert_eq!(probe(&huge), None);
}

#[test]
fn the_script_stands_a_storage_in_with_keys_as_properties() {
    let script = script();
    assert!(script.contains("window.origin !== 'null'"));
    assert!(script.contains("new Proxy("));
    assert!(script.contains("meta[name=\"moonframe-storage\"]"));
    assert!(script.contains("window.ipc.postMessage"));
}
