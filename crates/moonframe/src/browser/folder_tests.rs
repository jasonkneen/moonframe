use super::*;

/// A folder app with a page, a script, a nested page, and a secret beside
/// the folder that a link inside leads to.
fn app() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("acme");
    fs::create_dir_all(root.join("pages")).unwrap();
    fs::write(root.join("index.html"), "<p>acme</p>").unwrap();
    fs::write(root.join("app.js"), "1").unwrap();
    fs::write(root.join("pages/index.html"), "<p>nested</p>").unwrap();
    fs::write(root.join("pages/a b.html"), "<p>spaced</p>").unwrap();
    fs::write(dir.path().join("secret.txt"), "secret").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.path().join("secret.txt"), root.join("link.txt")).unwrap();
    (dir, root)
}

#[test]
fn the_folder_answers_its_own_files_and_nothing_else() {
    let (_dir, root) = app();
    let get = |path: &str| respond(&root, "GET", path);
    let page = get("/");
    assert_eq!(
        (page.status, page.mime, page.body.as_slice()),
        (200, "text/html; charset=utf-8", b"<p>acme</p>".as_slice())
    );
    assert_eq!(get("/app.js").mime, "text/javascript; charset=utf-8");
    assert_eq!(get("/pages/").body, b"<p>nested</p>");
    assert_eq!(get("/pages/a%20b.html").body, b"<p>spaced</p>");
    for outside in [
        "/../secret.txt",
        "/pages/../../secret.txt",
        "/%2e%2e/secret.txt",
        "/..%2fsecret.txt",
        "/link.txt",
        "/missing.html",
        "/pages%00.html",
        "/%zz",
    ] {
        assert_eq!(get(outside).status, 404, "{outside}");
    }
    assert_eq!(respond(&root, "POST", "/").status, 405);
}

#[test]
fn every_answer_runs_sandboxed_with_no_network() {
    let policy = policy();
    assert!(policy.starts_with("sandbox allow-scripts allow-modals allow-downloads;"));
    assert!(!policy.contains("allow-same-origin"));
    for directive in [
        "connect-src 'none'",
        "form-action 'none'",
        "font-src 'none'",
        "default-src 'none'",
        &format!("script-src {ORIGIN};"),
        &format!("style-src {ORIGIN} 'unsafe-inline'"),
    ] {
        assert!(policy.contains(directive), "{directive} in {policy}");
    }
    assert!(
        headers()
            .iter()
            .any(|(name, value)| *name == "Content-Security-Policy" && *value == policy)
    );
}

#[test]
fn a_folder_app_navigates_within_its_folder_only() {
    assert!(navigable(&start()));
    assert!(navigable(&format!("{ORIGIN}/pages/#top")));
    assert!(navigable("blob:moonframe-app://app/1234"));
    for elsewhere in [
        "https://example.com/",
        "file:///etc/passwd",
        &format!("{ORIGIN}.evil.test/"),
        "mailto:a@example.com",
    ] {
        assert!(!navigable(elsewhere), "{elsewhere}");
    }
}

#[test]
fn storage_is_kept_per_mod_and_key_and_read_back_whole() {
    let dir = tempfile::tempdir().unwrap();
    let file = storage_file(dir.path(), "acme:notes", "board");
    assert_eq!(file, dir.path().join("acme_notes").join("board.json"));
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
fn the_storage_script_holds_what_was_kept_as_data() {
    let stored = Stored::from([("</script>".to_owned(), "\"); alert(1); (\"".to_owned())]);
    let script = storage_script(&stored, true);
    // The stored text is JSON, data in the script, never code.
    assert!(script.contains(r#"{"</script>":"\"); alert(1); (\""}"#));
    assert!(script.contains(", true);"));
    assert!(storage_script(&Stored::new(), false).contains(", false);"));
}
