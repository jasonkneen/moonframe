use {super::*, std::path::PathBuf};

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
    {
        std::os::unix::fs::symlink(dir.path().join("secret.txt"), root.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(dir.path(), root.join("dirlink")).unwrap();
    }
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
        "/dirlink/secret.txt",
        "/missing.html",
        "/pages%00.html",
        "/%zz",
    ] {
        assert_eq!(get(outside).status, 404, "{outside}");
    }
    let head = respond(&root, "HEAD", "/");
    assert_eq!(
        (head.status, head.mime, head.body.as_slice()),
        (200, "text/html; charset=utf-8", b"".as_slice())
    );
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
fn the_gate_refuses_folder_files_until_the_probe_proves_an_opaque_origin() {
    let (_dir, root) = app();
    let keeper = storage::Keeper::new(None);
    let gate = Gate::new();
    // Before the probe runs, folder files are refused and verify() is rejected.
    assert!(!gate.verified());
    assert_eq!(gate.serve(&root, &keeper, "GET", "/index.html").status, 403);
    assert!(!gate.verify());
    assert!(!gate.verified());

    // Serving the probe page transitions to PROBE_SERVED, still refusing folder files.
    let probe = gate.serve(&root, &keeper, "GET", PROBE_PATH);
    assert_eq!(probe.status, 200);
    assert_eq!(probe.mime, "text/html; charset=utf-8");
    assert_eq!(gate.serve(&root, &keeper, "GET", "/index.html").status, 403);
    assert!(is_probe(&probe_url()));
    assert!(!is_probe(&start()));

    // Confirming opaque origin transitions once into VERIFIED and opens folder serving.
    assert!(gate.verify());
    assert!(gate.verified());
    assert!(!gate.verify());
    let index = gate.serve(&root, &keeper, "GET", "/index.html");
    assert_eq!(index.status, 200);
    assert!(
        String::from_utf8(index.body)
            .unwrap()
            .contains("<p>acme</p>")
    );

    // Refusing permanently locks out every request and records the reason once.
    assert!(gate.refuse("origin was not opaque"));
    assert!(!gate.refuse("second refusal"));
    assert!(!gate.verified());
    assert_eq!(gate.failure().as_deref(), Some("origin was not opaque"));
    assert_eq!(gate.serve(&root, &keeper, "GET", "/index.html").status, 403);
    assert_eq!(gate.serve(&root, &keeper, "GET", PROBE_PATH).status, 403);
    assert!(!gate.verify());
}
