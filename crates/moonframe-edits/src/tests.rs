use {super::Edits, crate::blank, serde_json::json};

fn fresh() -> Edits {
    let mut edits = Edits::default();
    edits.editor.replace(blank("Test", 25.0, 1920, 1080));
    edits
}

#[test]
fn applies_luau_shaped_operations_and_undoes_them() {
    let mut edits = fresh();
    edits.handle(
        &json!({ "apply": [
            { "op": "insert", "track": "T1", "clip": { "id": "", "start": 1, "duration": 2, "text": "Hook" } },
            { "op": "set", "clip": "c1", "props": [] }
        ], "label": "Add a title" }),
        "app",
    );
    let out = edits.published();
    assert_eq!(out["error"], serde_json::Value::Null, "{out}");
    assert_eq!(out["undo_label"], "Add a title");
    assert_eq!(out["document"]["tracks"][1]["clips"][0]["text"], "Hook");
    edits.handle(&json!({ "undo": true }), "app");
    assert!(
        edits.published()["document"]["tracks"][1]["clips"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    edits.handle(&json!({ "redo": true }), "app");
    assert_eq!(edits.published()["history"][0]["by"], "you");
}

#[test]
fn a_refused_operation_says_why_once() {
    let mut edits = fresh();
    edits.handle(
        &json!({ "apply": { "op": "remove", "clip": "nope" } }),
        "app",
    );
    let out = edits.published();
    assert_eq!(out["error"], "no clip `nope`");
    assert_eq!(out["error_seq"], 1);
    assert_eq!(out["revision"], 1);
}

#[test]
fn saves_only_json_and_keeps_saving_once_it_has_a_path() {
    let dir = tempfile::tempdir().unwrap();
    let mut edits = fresh();
    // A full path on every system, Windows too, that isn't .json.
    let hosts = dir.path().join("hosts");
    edits.handle(&json!({ "save": hosts.to_str().unwrap() }), "app");
    assert!(
        edits.published()["error"]
            .as_str()
            .unwrap()
            .contains("not a .json")
    );
    let path = dir.path().join("cut.json");
    edits.handle(&json!({ "save": path.to_str().unwrap() }), "app");
    assert_eq!(edits.published()["dirty"], false);
    edits.handle(
        &json!({ "apply": { "op": "mark", "marker": { "id": "k1", "at": 2, "label": "hook" } } }),
        "app",
    );
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains("\"hook\""), "{saved}");
    let mut other = Edits::default();
    other.handle(&json!({ "open": path.to_str().unwrap() }), "app");
    assert_eq!(other.published()["document"]["markers"][0]["label"], "hook");
}

#[test]
fn new_starts_blank_with_the_usual_tracks() {
    let mut edits = fresh();
    edits.handle(
        &json!({ "new": { "name": "Short", "fps": 30, "width": 1080, "height": 1920 } }),
        "app",
    );
    let doc = &edits.published()["document"];
    assert_eq!(doc["fps"], 30.0);
    assert_eq!(doc["height"], 1920);
    assert_eq!(doc["tracks"].as_array().unwrap().len(), 6);
}

#[test]
fn an_agent_edits_through_the_mailbox_with_what_a_click_may() {
    let dir = tempfile::tempdir().unwrap();
    let mut edits = fresh();
    edits.mailbox = dir.path().to_path_buf();
    let server = crate::mcp::Server::new(dir.path(), Some("claude".into()));
    let inbox = crate::mailbox::inbox(dir.path());
    crate::mailbox::write(&inbox.join("1-a.json"), &json!({ "apply": { "op": "mark", "marker": { "id": "k", "at": 1, "label": "beat" } }, "label": "Mark", "by": "claude" })).unwrap();
    crate::mailbox::write(&inbox.join("2-b.json"), &json!({ "save": "/tmp/x.json" })).unwrap();
    for (name, request) in crate::mailbox::waiting(dir.path()) {
        let map = request.unwrap();
        let allowed = map
            .as_object()
            .unwrap()
            .keys()
            .all(|k| crate::mailbox::ALLOWED.contains(&k.as_str()));
        if allowed {
            edits.handle(&map, "agent");
        }
        crate::mailbox::answer(dir.path(), &name, &json!({ "allowed": allowed }));
    }
    assert_eq!(edits.published()["history"][0]["by"], "claude");
    assert!(!std::path::Path::new("/tmp/x.json").exists() || edits.path.is_none());
    assert_eq!(
        crate::mailbox::read(&inbox.join("2-b.reply.json")).unwrap()["allowed"],
        false
    );
    // The server reads what the provider shared.
    crate::mailbox::write(&dir.path().join("current.json"), &edits.published()).unwrap();
    let mut server = server;
    let answer = server
        .answer(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"edit_get","arguments":{"summary":true}}}"#)
        .unwrap();
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("V1 (video, Camera)"), "{text}");
}

#[test]
fn never_overwrites_a_json_that_is_no_edit_or_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("settings.json");
    std::fs::write(&settings, r#"{ "theme": "dark" }"#).unwrap();
    let mut edits = fresh();
    edits.handle(&json!({ "save": settings.to_str().unwrap() }), "app");
    assert!(
        edits.published()["error"]
            .as_str()
            .unwrap()
            .contains("not an edit")
    );
    assert_eq!(
        std::fs::read_to_string(&settings).unwrap(),
        r#"{ "theme": "dark" }"#
    );
    #[cfg(unix)]
    {
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&settings, &link).unwrap();
        edits.handle(&json!({ "save": link.to_str().unwrap() }), "app");
        assert!(
            edits.published()["error"]
                .as_str()
                .unwrap()
                .contains("not a plain file")
        );
    }
    // An edit already there is saved over.
    let cut = dir.path().join("cut.json");
    edits.handle(&json!({ "save": cut.to_str().unwrap() }), "app");
    edits.handle(&json!({ "save": true }), "app");
    assert_eq!(edits.published()["dirty"], false);
}
