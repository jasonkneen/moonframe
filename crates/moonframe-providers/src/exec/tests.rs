use super::*;

fn call(runner: &mut Runner, method: &str, args: Value) -> Result<Value, String> {
    runner
        .call(method, &args.to_string())
        .map(|text| serde_json::from_str(&text).unwrap())
}

fn next(rx: &mpsc::Receiver<Message>, runner: &Runner) -> Value {
    let message = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let text = crate::json::json(&message.data).to_string();
    runner.taken(text.len());
    serde_json::from_str(&text).unwrap()
}

#[test]
fn run_and_spawn_work_and_refuse_unlisted_commands_and_env() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let mut runner = Runner::new(
        "test",
        dir.path(),
        ExecAccess {
            commands: vec![
                "cat".to_owned(),
                "echo".to_owned(),
                "sh".to_owned(),
                "sleep".to_owned(),
            ],
            env: Vec::new(),
        },
        crate::file_access::WriteRoots::default(),
        tx,
        Arc::default(),
    );

    // One-shot run
    let out = call(
        &mut runner,
        "run",
        json!({ "command": "echo", "args": ["hello", "world"] }),
    )
    .unwrap();
    assert_eq!(out["status"], 0);
    assert_eq!(out["stdout"], "hello world\n");

    // Unlisted command refused
    assert!(call(&mut runner, "run", json!({ "command": "ls" })).is_err());

    // Forbidden env refused
    assert!(
        call(
            &mut runner,
            "run",
            json!({ "command": "echo", "env": { "DYLD_INSERT_LIBRARIES": "/tmp/x.dylib" } })
        )
        .is_err()
    );
    assert!(
        call(
            &mut runner,
            "run",
            json!({ "command": "echo", "env": { "PATH": "/tmp" } })
        )
        .is_err()
    );

    // Interactive spawn with stdin/stdout lines + eof + exit; empty write refused.
    let spawned = call(
        &mut runner,
        "spawn",
        json!({ "command": "cat", "tag": "rpc" }),
    )
    .unwrap();
    let id = spawned["id"].as_u64().unwrap();
    assert!(
        call(&mut runner, "write", json!({ "id": id, "text": "" })).is_err(),
        "empty write must be refused"
    );
    call(
        &mut runner,
        "write",
        json!({ "id": id, "text": "{\"ok\":1}\n", "eof": true }),
    )
    .unwrap();
    let line = next(&rx, &runner);
    assert_eq!(line["exec"]["event"], "stdout");
    assert_eq!(line["exec"]["line"], "{\"ok\":1}");
    assert_eq!(line["exec"]["tag"], "rpc");
    let exit = next(&rx, &runner);
    assert_eq!(exit["exec"]["event"], "exit");
    assert_eq!(exit["exec"]["status"], 0);

    // Timeout kills long command and any background descendant holding pipes open.
    let started = Instant::now();
    let timed = call(
        &mut runner,
        "run",
        json!({ "command": "sh", "args": ["-c", "sleep 30 & wait"], "timeout": 0.2 }),
    )
    .unwrap();
    assert_eq!(timed["timed_out"], true);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "background descendant must not hang run timeout"
    );

    // Oversized line reports an explicit error rather than truncating silently.
    let big = call(
        &mut runner,
        "spawn",
        json!({ "command": "sh", "args": ["-c", "dd if=/dev/zero bs=1048580 count=1 2>/dev/null | tr '\\0' a; echo"] }),
    )
    .unwrap();
    let _big_id = big["id"].as_u64().unwrap();
    let err = next(&rx, &runner);
    assert!(
        err["exec"]["error"]
            .as_str()
            .is_some_and(|msg| msg.contains("exceeded")),
        "expected oversized line error, got {err}"
    );
}

#[test]
fn exec_refuses_running_binary_inside_writable_files_root() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("planted");
    std::fs::write(&script, "#!/bin/sh\necho owned\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let script_str = script.to_string_lossy().into_owned();
    let (tx, _rx) = mpsc::channel();
    let mut runner = Runner::new(
        "test",
        dir.path(),
        ExecAccess {
            commands: vec![script_str.clone()],
            env: Vec::new(),
        },
        crate::file_access::WriteRoots::from_raw(vec![dir.path().to_string_lossy().into_owned()]),
        tx,
        Arc::default(),
    );
    let error = call(&mut runner, "run", json!({ "command": script_str })).unwrap_err();
    assert!(
        error.contains("writable `[files] write` root"),
        "expected refusal for writable root binary, got: {error}"
    );
}

#[test]
fn symlinked_command_preserves_invoked_argv0() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("multicall");
    let link = dir.path().join("alias-cmd");
    std::fs::write(&target, "#!/bin/sh\necho \"$0\"\n").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let link_str = link.to_string_lossy().into_owned();
    let expected = dir.path().canonicalize().unwrap().join("alias-cmd");
    let (tx, _rx) = mpsc::channel();
    let mut runner = Runner::new(
        "test",
        dir.path(),
        ExecAccess {
            commands: vec![link_str.clone()],
            env: Vec::new(),
        },
        crate::file_access::WriteRoots::default(),
        tx,
        Arc::default(),
    );
    let out = call(&mut runner, "run", json!({ "command": link_str })).unwrap();
    assert_eq!(out["status"], 0);
    assert_eq!(
        out["stdout"].as_str().unwrap().trim(),
        expected.to_string_lossy()
    );
}

#[test]
fn active_write_lease_survives_failed_reload_and_filters_child_path() {
    let dir = tempfile::tempdir().unwrap();
    let roots = crate::file_access::WriteRoots::default();
    let lease = roots
        .register(vec![dir.path().to_string_lossy().into_owned()])
        .unwrap();
    // Simulate a failed reload clearing discovered manifests: the live worker's
    // lease must keep its write root protected until the lease drops.
    roots.refresh(&BTreeMap::new());
    let expected = dir.path().canonicalize().unwrap();
    assert!(roots.resolved().contains(&expected));
    drop(lease);
    assert!(!roots.resolved().contains(&expected));

    // Any PATH directory covered by a write root is stripped from child PATH.
    let bin = crate::program::default_search_path();
    let first = env::split_paths(&bin).next().unwrap();
    let filtered = filtered_search_path(&crate::file_access::WriteRoots::from_raw(vec![
        first.to_string_lossy().into_owned(),
    ]));
    let resolved_first = crate::file_access::resolve_path(&first).unwrap_or_else(|| first.clone());
    assert!(
        env::split_paths(&filtered).all(|dir| {
            let resolved = crate::file_access::resolve_path(&dir).unwrap_or(dir);
            !resolved.starts_with(&resolved_first)
        }),
        "writable PATH entry must be stripped from child PATH"
    );
}
