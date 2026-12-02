//! Concurrency and SQLite WAL safety tests for `moonframe-notes`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use {
    moonframe_notes::{Index, IndexWriter, Order, Vault},
    std::{
        fs,
        sync::{
            Arc, Barrier, Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        thread,
        time::{Duration, Instant},
    },
};

fn write_synthetic_notes(root: &std::path::Path, count: usize) {
    for folder in ["notes", "wiki"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    for i in 0..count {
        let folder = if i % 2 == 0 {
            "notes"
        } else {
            "wiki"
        };
        let body = format!(
            "---\ntags: [topic{}]\naliases: [Alias{i}]\n---\n# Note {i}\n\n\
             Spaced repetition and retrieval practice for item {i}. \
             Links to [[Note {}]] and #learning.\n- [ ] review {i}\n",
            i % 10,
            (i + 1) % count
        );
        fs::write(root.join(folder).join(format!("Note {i}.md")), body).unwrap();
    }
}

#[test]
fn read_only_index_checks_schema_and_rejects_writes() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("index.sqlite");
    let _rw = Index::open(&db_path).unwrap();

    let ro = Index::open_read_only(&db_path).unwrap();
    assert_eq!(ro.count("").unwrap(), 0);
    assert!(ro.search("anything", 0, 10).unwrap().is_empty());

    // Opening a wrong-schema database read-only fails without modifying it.
    let bad_path = dir.path().join("bad.sqlite");
    {
        let conn = rusqlite::Connection::open(&bad_path).unwrap();
        conn.pragma_update(None, "user_version", 999i64).unwrap();
    }
    let err = Index::open_read_only(&bad_path);
    assert!(
        err.is_err(),
        "wrong schema version must fail open_read_only"
    );
    let conn = rusqlite::Connection::open(&bad_path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 999, "open_read_only must never mutate schema");
}

#[test]
fn cold_open_wal_safety_under_simultaneous_openers() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("cold.sqlite");
    let threads = 8usize;
    let barrier = Arc::new(Barrier::new(threads));

    let mut handles = Vec::with_capacity(threads);
    for _ in 0..threads {
        let path = db_path.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            barrier.wait();
            let index = Index::open(&path)?;
            index.count("")
        }));
    }

    for handle in handles {
        let count = handle.join().unwrap().expect("cold open must succeed");
        assert_eq!(count, 0);
    }

    // Read-only open immediately succeeds against the initialized WAL DB.
    let ro = Index::open_read_only(&db_path).unwrap();
    assert_eq!(ro.count("").unwrap(), 0);
}

#[test]
fn concurrent_read_only_queries_during_active_indexing() {
    let dir = tempfile::tempdir().unwrap();
    let vault_root = dir.path().join("vault");
    let index_path = dir.path().join("index.sqlite");
    write_synthetic_notes(&vault_root, 200);

    // Populate the initial 200 notes so read-only queries exercise populated tables.
    {
        let mut vault = Vault::open_with_index(&vault_root, &index_path).unwrap();
        vault.scan().unwrap();
    }

    let writer = IndexWriter::start(&index_path).unwrap();
    let handle = writer.handle();
    let stop = Arc::new(AtomicBool::new(false));
    let read_ok = Arc::new(AtomicUsize::new(0));
    let read_err = Arc::new(AtomicUsize::new(0));

    // Spawn 4 concurrent read-only reader threads running search, list, tags,
    // backlinks, and resolve_path while IndexWriter commits real FTS5 and
    // note/link mutations on both write_low and write_high lanes.
    let mut readers = Vec::new();
    for tid in 0..4usize {
        let path = index_path.clone();
        let stop = Arc::clone(&stop);
        let ok = Arc::clone(&read_ok);
        let err = Arc::clone(&read_err);
        readers.push(thread::spawn(move || {
            let ro = Index::open_read_only(&path).unwrap();
            let mut step = tid;
            while !stop.load(Ordering::Relaxed) {
                let res: Result<(), moonframe_notes::Error> = match step % 5 {
                    0 => ro.search("spaced retrieval", 0, 20).map(|_| ()),
                    1 => ro.list("notes", Order::Modified, 0, 50).map(|_| ()),
                    2 => ro.tags().map(|_| ()),
                    3 => ro.backlinks("notes/Note 0.md", 0, 20).map(|_| ()),
                    _ => ro.resolve_path("Note 10", "notes/Note 0.md").map(|_| ()),
                };
                if res.is_ok() {
                    ok.fetch_add(1, Ordering::Relaxed);
                } else {
                    err.fetch_add(1, Ordering::Relaxed);
                }
                step += 1;
            }
        }));
    }

    // Drive real low-priority background reindexes + high-priority interactive
    // note creates/updates concurrently with the 4 read-only query threads.
    let commit_gen_before = writer.generation();
    for i in 0..60usize {
        let low_rel = format!("notes/Note {}.md", (i * 2) % 200);
        fs::write(
            vault_root.join(&low_rel),
            format!(
                "# Note {}\n\nUpdated background indexing revision {i} linking [[Note 1]] #learning.\n- [ ] task {i}\n",
                (i * 2) % 200
            ),
        )
        .unwrap();
        let root_for_low = vault_root.clone();
        let res = handle.write_low(move |index| index.refresh_file(&root_for_low, &low_rel));
        assert!(res.is_ok(), "write_low refresh failed: {res:?}");

        if i % 3 == 0 {
            let high_rel = format!("notes/Interactive-{i}.md");
            fs::write(
                vault_root.join(&high_rel),
                format!(
                    "# Interactive {i}\n\nHigh-priority concurrent write token_hi_{i} linking [[Note 0]] #interactive.\n"
                ),
            )
            .unwrap();
            let root_for_high = vault_root.clone();
            let hi = handle.write_high(move |index| index.refresh_file(&root_for_high, &high_rel));
            assert!(hi.is_ok(), "write_high refresh failed: {hi:?}");
        }
    }

    stop.store(true, Ordering::Relaxed);
    for reader in readers {
        reader.join().unwrap();
    }

    // Verify the concurrent writes actually committed and are visible to read-only readers.
    let verify_ro = Index::open_read_only(&index_path).unwrap();
    assert_eq!(verify_ro.count("").unwrap(), 220);
    assert!(
        !verify_ro.search("token_hi_0", 0, 5).unwrap().is_empty(),
        "interactive write_high note must be searchable via read-only index"
    );
    drop(verify_ro);

    assert!(writer.generation() >= commit_gen_before + 80);
    assert!(
        read_ok.load(Ordering::Relaxed) > 0,
        "readers must have completed queries"
    );
    assert_eq!(
        read_err.load(Ordering::Relaxed),
        0,
        "read-only WAL readers must never fail with SQLITE_BUSY during writes"
    );

    writer.shutdown();
    let wal_len = fs::metadata(format!("{}-wal", index_path.display()))
        .map(|meta| meta.len())
        .unwrap_or(0);
    assert_eq!(
        wal_len, 0,
        "clean shutdown must truncate WAL when no readers remain"
    );
}

#[test]
fn write_high_preempts_write_low_backlog() {
    let dir = tempfile::tempdir().unwrap();
    let index_path = dir.path().join("preempt.sqlite");
    let writer = IndexWriter::start(&index_path).unwrap();
    let handle = writer.handle();

    let order = Arc::new(Mutex::new(Vec::<String>::new()));
    let gate_entered = Arc::new(Barrier::new(2));
    let gate_release = Arc::new(Barrier::new(2));

    // Occupy the writer thread with one in-flight low task so we can deterministically
    // queue a backlog of low tasks followed by a high task.
    let blocker = {
        let h = handle.clone();
        let entered = Arc::clone(&gate_entered);
        let release = Arc::clone(&gate_release);
        let order = Arc::clone(&order);
        thread::spawn(move || {
            h.write_low(move |_index| {
                entered.wait();
                release.wait();
                order.lock().unwrap().push("low-0".to_string());
                Ok(())
            })
            .unwrap();
        })
    };

    gate_entered.wait();

    // Queue 20 low-priority tasks behind the blocker.
    let mut low_threads = Vec::new();
    for i in 1..=20usize {
        let h = handle.clone();
        let order = Arc::clone(&order);
        low_threads.push(thread::spawn(move || {
            h.write_low(move |_index| {
                order.lock().unwrap().push(format!("low-{i}"));
                Ok(())
            })
            .unwrap();
        }));
    }
    // Wait until all 20 low tasks are actually queued behind the blocker.
    let deadline = Instant::now() + Duration::from_secs(5);
    while writer.pending().1 < 20 {
        if Instant::now() >= deadline {
            gate_release.wait();
            panic!(
                "timed out waiting for low tasks to queue: {:?}",
                writer.pending()
            );
        }
        thread::sleep(Duration::from_millis(1));
    }

    // Submit a high-priority task while all 20 low tasks are queued.
    let high_thread = {
        let h = handle.clone();
        let order = Arc::clone(&order);
        thread::spawn(move || {
            h.write_high(move |_index| {
                order.lock().unwrap().push("HIGH".to_string());
                Ok(())
            })
            .unwrap();
        })
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while writer.pending().0 < 1 {
        if Instant::now() >= deadline {
            gate_release.wait();
            panic!(
                "timed out waiting for high task to queue: {:?}",
                writer.pending()
            );
        }
        thread::sleep(Duration::from_millis(1));
    }

    // Release the blocker and wait for everything to drain.
    gate_release.wait();
    blocker.join().unwrap();
    high_thread.join().unwrap();
    for t in low_threads {
        t.join().unwrap();
    }

    let executed = order.lock().unwrap().clone();
    assert_eq!(executed.first().map(String::as_str), Some("low-0"));
    assert_eq!(
        executed.get(1).map(String::as_str),
        Some("HIGH"),
        "write_high must preempt queued write_low backlog: {executed:?}"
    );
    assert_eq!(executed.len(), 22);
    writer.shutdown();
}

#[test]
fn idle_checkpoint_and_nowait_shutdown_do_not_stall() {
    let dir = tempfile::tempdir().unwrap();
    let index_path = dir.path().join("shutdown.sqlite");
    let mut writer = IndexWriter::start(&index_path).unwrap();
    let handle = writer.handle();

    let notified = Arc::new(AtomicUsize::new(0));
    let notified_cb = Arc::clone(&notified);
    let sub = handle.subscribe(move |_| {
        notified_cb.fetch_add(1, Ordering::Relaxed);
    });

    handle.write_high(|index| index.count("")).unwrap();
    assert_eq!(notified.load(Ordering::Relaxed), 1);
    handle.unsubscribe(sub);

    // Hold an open read-only connection and verify bounded shutdown_fast does
    // not stall on busy_timeout even when a reader exists.
    let _ro = Index::open_read_only(&index_path).unwrap();
    let start = Instant::now();
    writer.shutdown_fast(Duration::from_millis(250));
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "shutdown_fast must never stall for busy_timeout"
    );
}

#[cfg(feature = "provider")]
#[test]
fn provider_latest_query_wins_search_coalescing_and_unwatch() {
    use {
        moonframe_notes::native,
        moonframe_providers::{Event, Handle, from_json, to_json},
        serde_json::{Value, json},
    };

    let dir = tempfile::tempdir().unwrap();
    let vault_root = dir.path().join("vault");
    let index_path = dir.path().join("index.sqlite");
    write_synthetic_notes(&vault_root, 120);

    let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let events: moonframe_providers::Events = Arc::new(move |event| match event {
        Event::Sent { msg, .. } => sink.lock().unwrap().push(to_json(&msg)),
        Event::Published { data, .. } => sink.lock().unwrap().push(to_json(&data)),
        _ => {},
    });
    let settings = from_json(&json!({
        "vault": vault_root.display().to_string(),
        "index": index_path.display().to_string(),
        "writers": ["library"],
    }))
    .unwrap();
    let provider_dir = dir.path().join("provider");
    fs::create_dir_all(&provider_dir).unwrap();
    let host = Handle::new("notes", &provider_dir, settings, events);

    let mut provider = native();
    provider.start(&host).unwrap();
    // Wait for background initial scan to finish.
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        provider.tick(&host);
        if seen
            .lock()
            .unwrap()
            .iter()
            .rev()
            .any(|msg| msg.get("status").and_then(Value::as_str) == Some("ready"))
        {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }

    // Fire 30 rapid search queries on the same view id without waiting.
    let before_sent = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|msg| msg.get("view").and_then(Value::as_str) == Some("search-box"))
        .count();
    for i in 0..29usize {
        let q = format!("Note {i}");
        provider.receive(
            &host,
            "library",
            from_json(
                &json!({ "watch": { "id": "search-box", "kind": "search", "q": q, "limit": 5 } }),
            )
            .unwrap(),
        );
    }
    provider.receive(
        &host,
        "library",
        from_json(&json!({ "watch": { "id": "search-box", "kind": "search", "q": "\"Note 119\"", "limit": 5 } }))
            .unwrap(),
    );

    // Wait for the final query ("Note 119") to arrive.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut got_final = false;
    while Instant::now() < deadline {
        let msgs = seen.lock().unwrap();
        if let Some(last_search) = msgs
            .iter()
            .rev()
            .find(|msg| msg.get("view").and_then(Value::as_str) == Some("search-box"))
            && last_search["data"]["rows"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|r| r["title"] == "Note 119"))
        {
            got_final = true;
            break;
        }
        drop(msgs);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(got_final, "final search query result must arrive");

    let delivered = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|msg| msg.get("view").and_then(Value::as_str) == Some("search-box"))
        .count()
        - before_sent;
    assert!(
        delivered < 30,
        "rapid search updates must coalesce (delivered={delivered} of 30)"
    );

    // Unwatching cancels further search replies cleanly.
    provider.receive(
        &host,
        "library",
        from_json(&json!({ "unwatch": "search-box" })).unwrap(),
    );

    // Replacing a search watch with another view kind under the same ID cancels
    // the search so stale search replies never overwrite the new view.
    provider.receive(
        &host,
        "library",
        from_json(
            &json!({ "watch": { "id": "shared-view", "kind": "search", "q": "spaced", "limit": 50 } }),
        )
        .unwrap(),
    );
    provider.receive(
        &host,
        "library",
        from_json(&json!({ "watch": { "id": "shared-view", "kind": "tags", "limit": 10 } }))
            .unwrap(),
    );
    thread::sleep(Duration::from_millis(50));
    let last_shared = seen
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|msg| msg.get("view").and_then(Value::as_str) == Some("shared-view"))
        .cloned()
        .unwrap();
    assert!(
        last_shared["data"]["rows"]
            .as_array()
            .is_some_and(|rows| rows.first().is_some_and(|r| r.get("tag").is_some())),
        "non-search view must not be overwritten by cancelled search: {last_shared}"
    );
}

#[cfg(feature = "provider")]
#[test]
fn provider_refuses_rename_before_initial_scan_finishes() {
    use {
        moonframe_notes::native,
        moonframe_providers::{Event, Handle, from_json, to_json},
        serde_json::{Value, json},
    };

    let dir = tempfile::tempdir().unwrap();
    let vault_root = dir.path().join("vault");
    let index_path = dir.path().join("index.sqlite");
    write_synthetic_notes(&vault_root, 10);

    let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let events: moonframe_providers::Events = Arc::new(move |event| match event {
        Event::Sent { msg, .. } => sink.lock().unwrap().push(to_json(&msg)),
        Event::Published { data, .. } => sink.lock().unwrap().push(to_json(&data)),
        _ => {},
    });
    let settings = from_json(&json!({
        "vault": vault_root.display().to_string(),
        "index": index_path.display().to_string(),
        "writers": ["library"],
    }))
    .unwrap();
    let provider_dir = dir.path().join("provider");
    fs::create_dir_all(&provider_dir).unwrap();
    let host = Handle::new("notes", &provider_dir, settings, events);

    let mut provider = native();
    provider.start(&host).unwrap();
    // Before initial scan finishes, rename must be refused rather than running
    // against an incomplete link graph.
    provider.receive(
        &host,
        "library",
        from_json(&json!({
            "rename": { "from": "notes/Note 0.md", "to": "notes/Moved.md" },
            "id": "r1"
        }))
        .unwrap(),
    );
    let reply = seen
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|msg| msg.get("reply").and_then(Value::as_str) == Some("r1"))
        .cloned()
        .unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["error"]
            .as_str()
            .is_some_and(|err| err.contains("still indexing")),
        "{reply}"
    );

    // Once initial scan completes, rename succeeds and rewrites incoming links.
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        provider.tick(&host);
        if seen
            .lock()
            .unwrap()
            .iter()
            .rev()
            .any(|msg| msg.get("status").and_then(Value::as_str) == Some("ready"))
        {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    provider.receive(
        &host,
        "library",
        from_json(&json!({
            "rename": { "from": "notes/Note 0.md", "to": "notes/Moved.md" },
            "id": "r2"
        }))
        .unwrap(),
    );
    let reply = seen
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|msg| msg.get("reply").and_then(Value::as_str) == Some("r2"))
        .cloned()
        .unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(vault_root.join("notes/Moved.md").is_file());
    assert!(
        fs::read_to_string(vault_root.join("wiki/Note 9.md"))
            .unwrap()
            .contains("[[Moved]]")
    );
}
