use {
    crate::{
        MIGRATIONS, Store,
        writer::{IDLE_CHECKPOINT_DELAY, WAL_CHECKPOINT_BYTES},
    },
    moonframe_core::Data,
    rusqlite::{Connection, OpenFlags},
    std::{
        path::Path,
        sync::{Arc, Barrier},
        thread,
        time::{Duration, Instant},
    },
};

/// Returns the live on-disk file length, avoiding Windows NTFS cached directory
/// metadata lag when another handle holds the SQLite file open.
fn file_len(path: &Path) -> u64 {
    std::fs::File::open(path)
        .and_then(|file| file.metadata())
        .map_or(0, |meta| meta.len())
}

fn sample() -> Data {
    Data::Map(
        [
            ("count".to_owned(), Data::Integer(3)),
            ("ratio".to_owned(), Data::Number(0.5)),
            (
                "open".to_owned(),
                Data::List(vec![Data::from("app"), Data::from("crates")]),
            ),
            ("on".to_owned(), Data::Bool(true)),
        ]
        .into(),
    )
}

#[test]
fn state_saves_and_reads_back() {
    let store = Store::in_memory().unwrap();
    assert_eq!(store.state("mod:explorer"), None);
    store.save_state("mod:explorer", &Data::from("old"));
    store.save_state("mod:explorer", &sample());
    store.flush();
    assert_eq!(store.state("mod:explorer"), Some(sample()));
    store.forget_state("mod:explorer");
    store.flush();
    assert_eq!(store.state("mod:explorer"), None);
}

#[test]
fn topics_save_and_list() {
    let store = Store::in_memory().unwrap();
    store.save_topic("tabs/main", &sample());
    store.save_topic("theme", &Data::from("dark"));
    store.flush();
    let topics = store.topics();
    assert_eq!(topics.len(), 2);
    assert_eq!(topics["tabs/main"], sample());
}

#[test]
fn a_file_is_migrated_once_and_kept_across_opens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/state.sqlite");
    {
        let store = Store::open(&path).unwrap();
        assert!(store.writable());
        store.save_state("mod:shell", &sample());
        store.flush();
    }
    let version: i64 = Connection::open(&path)
        .unwrap()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(usize::try_from(version).unwrap(), MIGRATIONS.len());
    // Opening again runs nothing and finds what was saved.
    let store = Store::open(&path).unwrap();
    assert_eq!(store.state("mod:shell"), Some(sample()));
}

#[test]
fn an_older_file_gets_the_steps_it_lacks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.sqlite");
    // As the first release left it: only the first step.
    {
        let connection = Connection::open(&path).unwrap();
        connection.execute_batch(MIGRATIONS[0]).unwrap();
        connection.pragma_update(None, "user_version", 1).unwrap();
        connection
            .execute(
                "INSERT INTO state (key, value, updated_at) VALUES ('mod:a', '\"kept\"', 0)",
                [],
            )
            .unwrap();
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(store.state("mod:a"), Some(Data::from("kept")));
    store.save_topic("t", &Data::Bool(true));
    store.flush();
    assert_eq!(store.topics()["t"], Data::Bool(true));
}

#[test]
fn a_file_from_a_newer_app_is_read_but_never_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.sqlite");
    {
        let store = Store::open(&path).unwrap();
        store.save_state("mod:a", &Data::from("theirs"));
        store.flush();
    }
    Connection::open(&path)
        .unwrap()
        .pragma_update(
            None,
            "user_version",
            i64::try_from(MIGRATIONS.len() + 1).unwrap(),
        )
        .unwrap();
    let store = Store::open(&path).unwrap();
    assert!(!store.writable());
    assert_eq!(store.state("mod:a"), Some(Data::from("theirs")));
    store.save_state("mod:a", &Data::from("ours"));
    store.flush();
    assert_eq!(store.state("mod:a"), Some(Data::from("theirs")));
}

#[test]
fn a_damaged_value_reads_as_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.sqlite");
    drop(Store::open(&path).unwrap());
    Connection::open(&path)
        .unwrap()
        .execute(
            "INSERT INTO state (key, value, updated_at) VALUES ('mod:a', '{not json', 0)",
            [],
        )
        .unwrap();
    let store = Store::open(&path).unwrap();
    assert_eq!(store.state("mod:a"), None);
}

#[test]
fn a_saved_value_past_what_a_state_holds_reads_as_nothing() {
    let deep = format!("{}1{}", "[".repeat(40), "]".repeat(40));
    assert_eq!(crate::json::from_text(&deep), None);
    let wide = format!("[{}]", vec!["1"; 50_000].join(","));
    assert_eq!(crate::json::from_text(&wide), None);
    assert!(crate::json::from_text("[[1, 2], {\"a\": true}]").is_some());
}

#[test]
fn disk_readers_are_strictly_read_only_and_query_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("readonly.sqlite");
    let store = Store::open(&path).unwrap();
    store.save_state("mod:a", &Data::from("ok"));
    store.flush();

    let (query_only, write_attempt) = store
        .readers
        .with_connection(|conn| {
            let query_only: i64 = conn
                .pragma_query_value(None, "query_only", |row| row.get(0))
                .unwrap();
            let write_attempt = conn.execute(
                "INSERT INTO state (key, value, updated_at) VALUES ('mod:bad', '\"x\"', 0)",
                [],
            );
            (query_only, write_attempt)
        })
        .unwrap();
    assert_eq!(
        query_only, 1,
        "reader connection must enforce query_only=ON"
    );
    assert!(
        write_attempt.is_err(),
        "read-only connection must reject writes"
    );
    assert_eq!(store.state("mod:bad"), None);
    assert_eq!(store.state("mod:a"), Some(Data::from("ok")));
}

#[test]
fn newer_schema_store_uses_read_only_readers_and_leaves_journal_mode_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("newer.sqlite");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.execute_batch(MIGRATIONS[1]).unwrap();
        conn.pragma_update(
            None,
            "user_version",
            i64::try_from(MIGRATIONS.len() + 1).unwrap(),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO state (key, value, updated_at) VALUES ('mod:k', '\"v\"', 0)",
            [],
        )
        .unwrap();
    }

    let store = Store::open(&path).unwrap();
    assert!(!store.writable());
    assert_eq!(store.state("mod:k"), Some(Data::from("v")));
    let (query_only, journal_mode, write_err) = store
        .readers
        .with_connection(|conn| {
            let query_only: i64 = conn
                .pragma_query_value(None, "query_only", |row| row.get(0))
                .unwrap();
            let journal_mode: String = conn
                .pragma_query_value(None, "journal_mode", |row| row.get(0))
                .unwrap();
            let write_err = conn.execute(
                "INSERT INTO state (key, value, updated_at) VALUES ('mod:x', '1', 0)",
                [],
            );
            (query_only, journal_mode, write_err)
        })
        .unwrap();
    assert_eq!(query_only, 1);
    assert_ne!(
        journal_mode.to_ascii_lowercase(),
        "wal",
        "opening a newer-schema file must not mutate its journal_mode"
    );
    assert!(write_err.is_err());
}

#[test]
fn in_memory_reader_is_read_only_and_sees_writer_commits() {
    let store = Store::in_memory().unwrap();
    store.save_state("mod:mem", &sample());
    store.flush();
    assert_eq!(store.state("mod:mem"), Some(sample()));

    let (query_only, write_attempt) = store
        .readers
        .with_connection(|conn| {
            let query_only: i64 = conn
                .pragma_query_value(None, "query_only", |row| row.get(0))
                .unwrap();
            let write_attempt = conn.execute(
                "INSERT INTO state (key, value, updated_at) VALUES ('mod:bad', '1', 0)",
                [],
            );
            (query_only, write_attempt)
        })
        .unwrap();
    assert_eq!(query_only, 1);
    assert!(write_attempt.is_err());
}

#[test]
fn writer_sets_synchronous_normal_and_disables_wal_autocheckpoint() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pragmas.sqlite");
    let store = Store::open(&path).unwrap();
    let (synchronous, autocheckpoint) = store.writer_pragmas().unwrap();
    assert_eq!(
        synchronous, 1,
        "writer must set PRAGMA synchronous = NORMAL"
    );
    assert_eq!(
        autocheckpoint, 0,
        "writer must disable PRAGMA wal_autocheckpoint"
    );
}

#[test]
fn concurrent_cold_open_enables_wal_and_migrates_without_busy_errors() {
    for round in 0..8 {
        let dir = tempfile::tempdir().unwrap();
        let path = Arc::new(dir.path().join(format!("cold-{round}.sqlite")));
        let threads = 8usize;
        let barrier = Arc::new(Barrier::new(threads));
        let mut handles = Vec::with_capacity(threads);

        for i in 0..threads {
            let path = Arc::clone(&path);
            let barrier = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                barrier.wait();
                let store = Store::open(&path).unwrap();
                assert!(store.writable());
                store.save_state(
                    &format!("mod:t{i}"),
                    &Data::Integer(i64::try_from(i).unwrap()),
                );
                store.flush();
                assert_eq!(
                    store.state(&format!("mod:t{i}")),
                    Some(Data::Integer(i64::try_from(i).unwrap()))
                );
            }));
        }

        for handle in handles {
            handle.join().unwrap();
        }

        let conn = Connection::open(path.as_ref()).unwrap();
        let mode: String = conn
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(usize::try_from(version).unwrap(), MIGRATIONS.len());
    }
}

#[test]
fn cold_open_retries_wal_switch_while_external_connection_holds_exclusive_lock() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("locked_cold.sqlite");
    let holder = Connection::open(&path).unwrap();
    holder.execute_batch("BEGIN EXCLUSIVE;").unwrap();

    let releaser = thread::spawn(move || {
        thread::sleep(Duration::from_millis(40));
        holder.execute_batch("COMMIT;").unwrap();
    });

    let store = Store::open(&path).unwrap();
    releaser.join().unwrap();
    assert!(store.writable());
    store.save_state("mod:after-lock", &Data::Bool(true));
    store.flush();
    assert_eq!(store.state("mod:after-lock"), Some(Data::Bool(true)));
}

#[test]
fn idle_passive_checkpoint_flushes_wal_into_main_db_after_delay() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("idle_cp.sqlite");
    let store = Store::open(&path).unwrap();
    let initial_db_len = file_len(&path);
    let before_cp = store.passive_checkpoint_count();

    // Write ~200 KiB of state (below 3 MiB threshold) in one burst and flush.
    let chunk = Data::String("x".repeat(8 * 1024));
    for i in 0..25 {
        store.save_state(&format!("mod:blob-{i}"), &chunk);
    }
    store.flush();
    assert_eq!(
        store.passive_checkpoint_count(),
        before_cp,
        "with wal_autocheckpoint=0, a small flush must not trigger an immediate checkpoint"
    );
    let after_flush_db_len = file_len(&path);
    assert!(
        after_flush_db_len <= initial_db_len + 16 * 1024,
        "with wal_autocheckpoint=0, main db should not grow before idle checkpoint (initial={initial_db_len}, after_flush={after_flush_db_len})"
    );

    // Wait past IDLE_CHECKPOINT_DELAY until the idle passive checkpoint completes.
    let deadline = Instant::now() + IDLE_CHECKPOINT_DELAY + Duration::from_secs(5);
    while store.passive_checkpoint_count() == before_cp && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        store.passive_checkpoint_count() > before_cp,
        "idle passive checkpoint did not run within deadline"
    );
    let after_idle_db_len = file_len(&path);
    assert!(
        after_idle_db_len > after_flush_db_len + 100 * 1024,
        "idle passive checkpoint must copy WAL frames into main db (before={after_flush_db_len}, after={after_idle_db_len})"
    );
}

#[test]
fn sustained_writes_bound_wal_size_without_idle_gaps() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bounded_wal.sqlite");
    let wal_path = dir.path().join("bounded_wal.sqlite-wal");
    let store = Store::open(&path).unwrap();

    // Write ~10 MiB total across 160 commits with no idle pauses.
    // Uncheckpointed WAL would exceed 10 MiB; passive threshold checkpointing
    // at 3 MiB keeps the WAL wrapped and bounded well below 8 MiB.
    let payload = Data::String("a".repeat(64 * 1024));
    let mut max_wal_bytes = 0u64;
    for i in 0..160 {
        store.save_state(&format!("mod:big-{}", i % 16), &payload);
        store.flush();
        max_wal_bytes = max_wal_bytes.max(file_len(&wal_path));
    }

    assert!(
        max_wal_bytes > 0,
        "disk store should write through a WAL file"
    );
    assert!(
        max_wal_bytes < WAL_CHECKPOINT_BYTES * 2 + 1024 * 1024,
        "sustained writes must keep WAL size bounded (peak={max_wal_bytes} bytes)"
    );
    assert_eq!(store.state("mod:big-0"), Some(payload));
}

#[test]
fn small_writes_after_threshold_checkpoint_do_not_recheckpoint_every_batch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reuse_wal.sqlite");
    let wal_path = dir.path().join("reuse_wal.sqlite-wal");
    let store = Store::open(&path).unwrap();

    // Write > 3 MiB in one burst so the physical WAL grows past 3 MiB and the
    // threshold PASSIVE checkpoint runs while leaving the WAL file allocated
    // at >= 3 MiB on disk for reuse.
    let big = Data::String("b".repeat(64 * 1024));
    for i in 0..56 {
        store.save_state(&format!("mod:fill-{i}"), &big);
    }
    store.flush();
    // Second flush acts as a barrier after the post-commit passive checkpoint.
    store.flush();

    let after_first_cp = store.passive_checkpoint_count();
    assert!(
        after_first_cp > 0,
        "expected threshold passive checkpoint once WAL exceeded 3 MiB"
    );
    let retained_wal_len = file_len(&wal_path);
    assert!(
        retained_wal_len >= WAL_CHECKPOINT_BYTES,
        "PASSIVE checkpoint should leave WAL file allocated >= 3 MiB (got {retained_wal_len})"
    );

    // Subsequent small writes must not keep re-triggering checkpoints every
    // four batches just because the retained WAL file stays >= 3 MiB.
    for i in 0..24 {
        store.save_state("mod:tiny", &Data::Integer(i));
        store.flush();
    }
    assert_eq!(
        store.passive_checkpoint_count(),
        after_first_cp,
        "small writes after a PASSIVE checkpoint must not spam extra checkpoints"
    );
}

#[test]
fn blocked_threshold_checkpoint_respects_retry_interval() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("blocked_cp.sqlite");
    let store = Store::open(&path).unwrap();
    store.save_state("mod:seed", &Data::from("v1"));
    store.flush();

    // Pin an older WAL snapshot so PASSIVE checkpoints cannot complete wrapping.
    let pinned = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap();
    pinned
        .execute_batch("BEGIN DEFERRED; SELECT count(*) FROM state;")
        .unwrap();

    // Push past 3 MiB in one burst to enter `pending_wrap = true`.
    let big = Data::String("c".repeat(64 * 1024));
    for i in 0..56 {
        store.save_state(&format!("mod:fill-{i}"), &big);
    }
    store.flush();
    store.flush();
    let baseline_cp = store.passive_checkpoint_count();
    assert!(baseline_cp > 0);

    // 8 small batches while still pinned should retry at most every 4 batches
    // (2 retries), never on every single batch.
    for i in 0..8 {
        store.save_state("mod:small", &Data::Integer(i));
        store.flush();
    }
    store.flush();
    let extra_cps = store.passive_checkpoint_count() - baseline_cp;
    assert!(
        extra_cps <= 2,
        "blocked checkpoint retries must respect the 4-commit interval (got {extra_cps} extra checkpoints for 8 batches)"
    );

    pinned.execute_batch("COMMIT;").unwrap();
}

#[test]
fn clean_shutdown_drains_queued_writes_and_truncates_wal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shutdown_truncate.sqlite");
    let wal_path = dir.path().join("shutdown_truncate.sqlite-wal");

    let mut store = Store::open(&path).unwrap();
    store.save_state("mod:seed", &Data::from("init"));
    store.flush();

    // Hold an idle read-only connection (no open transaction) so SQLite keeps
    // the `-wal` file on disk after `store` closes, letting us assert that the
    // writer's `PRAGMA wal_checkpoint(TRUNCATE)` actually truncated it to 0.
    let observer = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap();

    for i in 0..50 {
        store.save_state(&format!("mod:queued-{i}"), &Data::Integer(i));
    }
    // Under heavy parallel test I/O on Windows NTFS, committing and truncating
    // can exceed Drop's 2 s budget; wait explicitly so we verify truncation
    // rather than racing `DROP_SHUTDOWN_TIMEOUT`.
    assert!(
        store.shutdown_with_timeout(Duration::from_secs(15)),
        "clean shutdown must finish within timeout"
    );
    drop(store);

    let wal_len = file_len(&wal_path);
    assert_eq!(wal_len, 0, "clean shutdown must truncate WAL to 0 bytes");

    drop(observer);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.state("mod:queued-49"), Some(Data::Integer(49)));
}

#[test]
fn shutdown_with_pinned_external_reader_falls_back_without_stalling() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pinned_reader.sqlite");
    let store = Store::open(&path).unwrap();
    store.save_state("mod:seed", &Data::from("v1"));
    store.flush();

    // Pin an older WAL snapshot on an external read-only connection so
    // `wal_checkpoint(TRUNCATE)` cannot immediately truncate the WAL.
    let pinned = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap();
    pinned
        .execute_batch("BEGIN DEFERRED; SELECT count(*) FROM state;")
        .unwrap();

    for i in 0..25 {
        store.save_state(&format!("mod:pending-{i}"), &Data::Integer(i));
    }

    let start = Instant::now();
    drop(store);
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(1500),
        "Drop took {elapsed:?}; zero-wait truncate fallback must not stall on busy_timeout"
    );

    pinned.execute_batch("COMMIT;").unwrap();
    drop(pinned);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.state("mod:pending-24"), Some(Data::Integer(24)));
}

#[test]
fn bounded_shutdown_detaches_when_writer_exceeds_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bounded_shutdown.sqlite");
    let mut store = Store::open(&path).unwrap();
    store.save_state("mod:seed", &Data::from("v1"));
    store.flush();

    // Block writer commits briefly with an external EXCLUSIVE transaction.
    let blocker = Connection::open(&path).unwrap();
    blocker.execute_batch("BEGIN EXCLUSIVE;").unwrap();

    store.save_state("mod:blocked", &Data::from("v2"));
    let start = Instant::now();
    let completed = store.shutdown_with_timeout(Duration::from_millis(60));
    let elapsed = start.elapsed();

    assert!(
        !completed,
        "shutdown should report timeout when writer is blocked past deadline"
    );
    assert!(
        elapsed < Duration::from_millis(1000),
        "bounded shutdown took {elapsed:?}; must return promptly after timeout"
    );

    // Release the lock and let the detached writer finish cleanly before tempdir drops.
    blocker.execute_batch("COMMIT;").unwrap();
    drop(blocker);
    thread::sleep(Duration::from_millis(50));
}

#[test]
fn concurrent_readers_and_writers_see_consistent_values() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rw_concurrent.sqlite");
    let store = Arc::new(Store::open(&path).unwrap());

    for i in 0..20 {
        store.save_state(&format!("mod:k-{i}"), &Data::Integer(0));
        store.save_topic(&format!("t/{i}"), &Data::Integer(0));
    }
    store.flush();

    let barrier = Arc::new(Barrier::new(8));
    let mut handles = Vec::new();

    for tid in 0..4usize {
        let store = Arc::clone(&store);
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            barrier.wait();
            for step in 1..=40i64 {
                let key = format!("mod:k-{}", (tid * 5) + (usize::try_from(step).unwrap() % 5));
                store.save_state(&key, &Data::Integer(step));
                if step % 5 == 0 {
                    store.save_topic(&format!("t/{}", tid * 5), &Data::Integer(step));
                    store.flush();
                }
            }
        }));
    }

    for tid in 0..4usize {
        let store = Arc::clone(&store);
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            barrier.wait();
            for step in 0..100usize {
                let key = format!("mod:k-{}", (tid + step) % 20);
                assert!(matches!(store.state(&key), Some(Data::Integer(_))));
                if step % 10 == 0 {
                    let topics = store.topics();
                    assert_eq!(topics.len(), 20);
                }
            }
        }));
    }

    for handle in handles {
        handle.join().unwrap();
    }
    store.flush();
    for tid in 0..4usize {
        assert_eq!(store.topics()[&format!("t/{}", tid * 5)], Data::Integer(40));
    }
}
