//! Reproducible synthetic SQLite WAL concurrency benchmark for
//! `moonframe-notes`.
//!
//! Builds a synthetic multi-thousand-note vault (default 3,000 notes with
//! frontmatter, aliases, tags, wikilinks, tasks, and prose) and measures:
//!
//! 1. Cold vault scan (3,000 notes) + concurrent interactive `watch` views,
//!    FTS5 `search` queries, and editor `save`s.
//! 2. Incremental background reindex (500 modified notes via vault rescan) +
//!    concurrent interactive `watch` views, FTS5 `search` queries, and editor
//!    `save`s.
//! 3. External file-watcher burst (200 modified notes) + concurrent
//!    interactive `watch` views, FTS5 `search` queries, and editor `save`s.
//! 4. Interactive `create` writes during a 500-note background reindex.
//! 5. Rapid-typing search storm (41 keystrokes spaced 2ms apart) measuring
//!    provider `receive` latency, time-to-latest-answer, and coalescing.
//! 6. Direct `Vault::scan` / `Vault::refresh` throughput and WAL metrics.
//!
//! Run in release mode:
//! `cargo run --release -p moonframe-notes --features provider --example wal_concurrency`

use {
    moonframe_notes::{Vault, native},
    moonframe_providers::{Event, Handle, Native, from_json, to_json},
    serde_json::{Value, json},
    std::{
        collections::HashMap,
        env, fs,
        path::{Path, PathBuf},
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicU64, Ordering},
            mpsc,
        },
        thread,
        time::{Duration, Instant},
    },
};

type BenchResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WORDS: &[&str] = &[
    "memory",
    "review",
    "spacing",
    "retrieval",
    "practice",
    "attention",
    "habit",
    "reading",
    "writing",
    "graph",
    "link",
    "note",
    "idea",
    "question",
    "curve",
    "learning",
    "focus",
    "sleep",
    "context",
    "theory",
    "synthesis",
    "architecture",
    "checkpoint",
    "index",
];

fn synthetic_note(i: usize, total: usize, revision: usize) -> String {
    let mut text = String::with_capacity(2048);
    if i.is_multiple_of(5) {
        text.push_str(&format!(
            "---\naliases: [N{i}, Ref{i}]\ntags: [{}, {}]\ntype: concept\n---\n",
            WORDS[i % WORDS.len()],
            WORDS[(i + 3) % WORDS.len()]
        ));
    }
    text.push_str(&format!("# Note {i}\n\n"));
    for p in 0..6 {
        if p == 2 {
            text.push_str(&format!("## Section {p} of Note {i}\n\n"));
        }
        for w in 0..40 {
            text.push_str(WORDS[(i * 31 + p * 7 + w * 13 + revision) % WORDS.len()]);
            text.push(' ');
        }
        text.push_str(&format!(
            "token_{} [[Note {}]] #{}\n\n",
            (i + revision) % 250,
            (i * 17 + p * 101) % total,
            WORDS[(i + p) % WORDS.len()]
        ));
    }
    text.push_str(&format!("- [ ] task {i} rev {revision}\n- an idea ^b{i}\n"));
    text
}

fn note_path(i: usize) -> String {
    let folder = ["notes", "wiki", "journal", "raw"][i % 4];
    format!("{folder}/Note {i}.md")
}

fn seed_vault(root: &Path, notes: usize) -> BenchResult {
    for folder in ["notes", "wiki", "journal", "raw"] {
        fs::create_dir_all(root.join(folder))?;
    }
    for i in 0..notes {
        let path = root.join(note_path(i));
        fs::write(path, synthetic_note(i, notes, 0))?;
    }
    Ok(())
}

fn modify_notes(root: &Path, total: usize, count: usize, revision: usize) -> BenchResult {
    for i in 0..count.min(total) {
        let path = root.join(note_path(i));
        fs::write(path, synthetic_note(i, total, revision))?;
    }
    Ok(())
}

fn percentile(sorted: &[Duration], pct: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let idx = ((sorted.len() as f64) * pct).ceil() as usize;
    sorted[idx.saturating_sub(1).min(sorted.len() - 1)]
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn print_stats(label: &str, samples: &mut [Duration]) {
    samples.sort_unstable();
    let p50 = ms(percentile(samples, 0.50));
    let p95 = ms(percentile(samples, 0.95));
    let p99 = ms(percentile(samples, 0.99));
    let max = ms(samples.last().copied().unwrap_or_default());
    println!(
        "  {label:<34} n={:<3}  p50={p50:7.2}ms  p95={p95:7.2}ms  p99={p99:7.2}ms  max={max:7.2}ms",
        samples.len()
    );
}

struct EventHub {
    waiters: Mutex<HashMap<String, Vec<mpsc::SyncSender<(Instant, Value)>>>>,
    view_counts: Mutex<HashMap<String, u64>>,
    summary: Mutex<Value>,
}

impl EventHub {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            waiters: Mutex::new(HashMap::new()),
            view_counts: Mutex::new(HashMap::new()),
            summary: Mutex::new(Value::Null),
        })
    }

    fn on_event(&self, event: Event) {
        let now = Instant::now();
        match event {
            Event::Published { data, .. } => {
                if let Ok(mut summary) = self.summary.lock() {
                    *summary = to_json(&data);
                }
            },
            Event::Sent { msg, .. } => {
                let value = to_json(&msg);
                let key = if let Some(view) = value.get("view").and_then(Value::as_str) {
                    if let Ok(mut counts) = self.view_counts.lock() {
                        *counts.entry(view.to_string()).or_insert(0) += 1;
                    }
                    Some(format!("view:{view}"))
                } else {
                    value
                        .get("reply")
                        .and_then(Value::as_str)
                        .map(|reply| format!("reply:{reply}"))
                };
                if let Some(key) = key
                    && let Ok(mut waiters) = self.waiters.lock()
                    && let Some(list) = waiters.get_mut(&key)
                {
                    list.retain(|tx| tx.try_send((now, value.clone())).is_ok());
                }
            },
            _ => {},
        }
    }

    fn subscribe(&self, key: String) -> mpsc::Receiver<(Instant, Value)> {
        let (tx, rx) = mpsc::sync_channel(64);
        if let Ok(mut waiters) = self.waiters.lock() {
            waiters.entry(key).or_default().push(tx);
        }
        rx
    }

    fn view_count(&self, view: &str) -> u64 {
        self.view_counts
            .lock()
            .ok()
            .and_then(|counts| counts.get(view).copied())
            .unwrap_or(0)
    }

    fn summary(&self) -> Value {
        self.summary
            .lock()
            .ok()
            .map(|value| value.clone())
            .unwrap_or(Value::Null)
    }
}

enum DriverCmd {
    Receive {
        from: String,
        msg: Value,
        sent_at: Instant,
        acked: mpsc::SyncSender<Duration>,
    },
    TickNow,
    PauseTicks(bool),
    Stop,
}

struct ProviderHarness {
    tx: mpsc::Sender<DriverCmd>,
    hub: Arc<EventHub>,
    handle: Option<thread::JoinHandle<()>>,
}

impl ProviderHarness {
    fn start(vault_root: &Path, index_path: &Path) -> BenchResult<Self> {
        let hub = EventHub::new();
        let sink = Arc::clone(&hub);
        let events: moonframe_providers::Events = Arc::new(move |event| sink.on_event(event));
        let settings = from_json(&json!({
            "vault": vault_root.display().to_string(),
            "index": index_path.display().to_string(),
            "writers": ["library", "workspace"],
        }))?;
        let provider_dir = vault_root.with_extension("provider");
        fs::create_dir_all(&provider_dir)?;
        let host = Handle::new("notes", &provider_dir, settings, events);

        let mut provider: Box<dyn Native> = native();
        provider.start(&host).map_err(std::io::Error::other)?;

        let (tx, rx) = mpsc::channel::<DriverCmd>();
        let handle = thread::Builder::new()
            .name("bench-provider".into())
            .spawn(move || {
                let mut paused = false;
                let interval = Duration::from_millis(25);
                loop {
                    let msg = if paused {
                        rx.recv().ok()
                    } else {
                        match rx.recv_timeout(interval) {
                            Ok(cmd) => Some(cmd),
                            Err(mpsc::RecvTimeoutError::Timeout) => Some(DriverCmd::TickNow),
                            Err(mpsc::RecvTimeoutError::Disconnected) => None,
                        }
                    };
                    match msg {
                        Some(DriverCmd::Receive {
                            from,
                            msg,
                            sent_at,
                            acked,
                        }) => {
                            if let Ok(data) = from_json(&msg) {
                                provider.receive(&host, &from, data);
                            }
                            let _ = acked.send(sent_at.elapsed());
                        },
                        Some(DriverCmd::TickNow) => {
                            provider.tick(&host);
                        },
                        Some(DriverCmd::PauseTicks(flag)) => {
                            paused = flag;
                        },
                        Some(DriverCmd::Stop) | None => break,
                    }
                }
                drop(provider);
            })?;

        Ok(Self {
            tx,
            hub,
            handle: Some(handle),
        })
    }

    fn send_msg(&self, from: &str, msg: Value) -> BenchResult<(Instant, mpsc::Receiver<Duration>)> {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        let sent_at = Instant::now();
        self.tx.send(DriverCmd::Receive {
            from: from.to_string(),
            msg,
            sent_at,
            acked: ack_tx,
        })?;
        Ok((sent_at, ack_rx))
    }

    fn tick_now(&self) -> BenchResult {
        self.tx.send(DriverCmd::TickNow)?;
        Ok(())
    }

    fn pause_ticks(&self, paused: bool) -> BenchResult {
        self.tx.send(DriverCmd::PauseTicks(paused))?;
        Ok(())
    }

    fn wait_ready(&self, min_version: u64, timeout: Duration) -> BenchResult<Duration> {
        let start = Instant::now();
        while start.elapsed() < timeout {
            let summary = self.hub.summary();
            let status = summary.get("status").and_then(Value::as_str).unwrap_or("");
            let version = summary.get("version").and_then(Value::as_u64).unwrap_or(0);
            if status == "ready" && version >= min_version {
                return Ok(start.elapsed());
            }
            thread::sleep(Duration::from_millis(5));
        }
        Err(format!(
            "timed out waiting for provider ready (summary={})",
            self.hub.summary()
        )
        .into())
    }

    fn trigger_rescan(&self, vault_root: &Path, reply_id: &str) -> BenchResult<u64> {
        let version_before = self
            .hub
            .summary()
            .get("version")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let open_rx = self.hub.subscribe(format!("reply:{reply_id}"));
        let (_, open_ack) = self.send_msg(
            "library",
            json!({ "open_vault": vault_root.display().to_string(), "id": reply_id }),
        )?;
        let _ = open_ack.recv_timeout(Duration::from_secs(30))?;
        let _ = open_rx.recv_timeout(Duration::from_secs(30))?;
        Ok(version_before)
    }

    fn shutdown(mut self) -> Duration {
        let start = Instant::now();
        let _ = self.tx.send(DriverCmd::Stop);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        start.elapsed()
    }
}

struct InteractiveReadStats {
    view_receive: Vec<Duration>,
    view_e2e: Vec<Duration>,
    search_receive: Vec<Duration>,
    search_e2e: Vec<Duration>,
    save_receive: Vec<Duration>,
}

/// Runs concurrent live `watch` views, FTS5 `search` queries, and debounced
/// editor `save`s while background scanning/refreshing is active.
fn run_interactive_reads_and_saves(
    harness: &ProviderHarness,
    prefix: &str,
    views_count: usize,
    searches_count: usize,
    saves_count: usize,
) -> BenchResult<InteractiveReadStats> {
    let mut pending_views = Vec::with_capacity(views_count);
    let mut pending_searches = Vec::with_capacity(searches_count);
    let mut pending_saves = Vec::with_capacity(saves_count);

    let search_queries = [
        "memory",
        "spacing retrieval",
        "tag:learning curve",
        "path:wiki architecture",
        "token_42",
        "synthesis checkpoint",
        "\"memory review\"",
        "focus sleep",
    ];

    let total_steps = views_count.max(searches_count).max(saves_count);
    for i in 0..total_steps {
        if i < views_count {
            let id = format!("{prefix}-view-{i}");
            let rx = harness.hub.subscribe(format!("view:{id}"));
            let watch = match i % 5 {
                0 => json!({ "id": id, "kind": "list", "folder": "notes", "limit": 50 }),
                1 => json!({ "id": id, "kind": "note", "path": note_path(i * 7 % 500) }),
                2 => json!({ "id": id, "kind": "tags", "limit": 40 }),
                3 => json!({ "id": id, "kind": "tasks", "limit": 50 }),
                _ => json!({ "id": id, "kind": "context", "path": note_path(i * 11 % 500) }),
            };
            let (sent_at, ack) = harness.send_msg("library", json!({ "watch": watch }))?;
            pending_views.push((sent_at, ack, rx));
        }

        if i < searches_count {
            let id = format!("{prefix}-search-{i}");
            let rx = harness.hub.subscribe(format!("view:{id}"));
            let q = search_queries[i % search_queries.len()];
            let (sent_at, ack) = harness.send_msg(
                "library",
                json!({ "watch": { "id": id, "kind": "search", "q": q, "limit": 30 } }),
            )?;
            pending_searches.push((sent_at, ack, rx));
        }

        if i < saves_count {
            let path = note_path(1000 + i);
            let (_, ack) = harness.send_msg(
                "workspace",
                json!({
                    "save": { "path": path, "text": format!("# Note {}\n\nEdited during {prefix} step {i}.\n", 1000 + i) },
                    "id": format!("{prefix}-save-{i}")
                }),
            )?;
            pending_saves.push(ack);
        }

        thread::sleep(Duration::from_millis(4));
    }

    let timeout = Duration::from_secs(60);
    let mut view_receive = Vec::with_capacity(views_count);
    let mut view_e2e = Vec::with_capacity(views_count);
    for (sent_at, ack, rx) in pending_views {
        view_receive.push(ack.recv_timeout(timeout)?);
        let (done_at, _) = rx.recv_timeout(timeout)?;
        view_e2e.push(done_at.saturating_duration_since(sent_at));
    }

    let mut search_receive = Vec::with_capacity(searches_count);
    let mut search_e2e = Vec::with_capacity(searches_count);
    for (sent_at, ack, rx) in pending_searches {
        search_receive.push(ack.recv_timeout(timeout)?);
        let (done_at, _) = rx.recv_timeout(timeout)?;
        search_e2e.push(done_at.saturating_duration_since(sent_at));
    }

    let mut save_receive = Vec::with_capacity(saves_count);
    for ack in pending_saves {
        save_receive.push(ack.recv_timeout(timeout)?);
    }

    for i in 0..views_count {
        let _ = harness.send_msg(
            "library",
            json!({ "unwatch": format!("{prefix}-view-{i}") }),
        );
    }
    for i in 0..searches_count {
        let _ = harness.send_msg(
            "library",
            json!({ "unwatch": format!("{prefix}-search-{i}") }),
        );
    }

    Ok(InteractiveReadStats {
        view_receive,
        view_e2e,
        search_receive,
        search_e2e,
        save_receive,
    })
}

fn run_interactive_writes(
    harness: &ProviderHarness,
    prefix: &str,
    writes_count: usize,
) -> BenchResult<(Vec<Duration>, Vec<Duration>)> {
    let mut receive_latencies = Vec::with_capacity(writes_count);
    let mut e2e_latencies = Vec::with_capacity(writes_count);
    let timeout = Duration::from_secs(60);

    for i in 0..writes_count {
        let reply_id = format!("{prefix}-write-{i}");
        let rx = harness.hub.subscribe(format!("reply:{reply_id}"));
        let path = format!("notes/Bench-{prefix}-{i}.md");
        let (sent_at, ack) = harness.send_msg(
            "library",
            json!({
                "create": { "path": path, "text": format!("# Bench {prefix} {i}\n\nInteractive write during reindex [[Note 1]] #bench.\n") },
                "id": reply_id
            }),
        )?;
        receive_latencies.push(ack.recv_timeout(timeout)?);
        let (done_at, _) = rx.recv_timeout(timeout)?;
        e2e_latencies.push(done_at.saturating_duration_since(sent_at));
        thread::sleep(Duration::from_millis(10));
    }

    Ok((receive_latencies, e2e_latencies))
}

fn run_rapid_search_storm(harness: &ProviderHarness, notes: usize) -> BenchResult {
    let view_id = "rapid-search";
    let rx = harness.hub.subscribe(format!("view:{view_id}"));
    let prefixes = [
        "m",
        "me",
        "mem",
        "memo",
        "memor",
        "memory",
        "memory ",
        "memory s",
        "memory sp",
        "memory spa",
        "memory spac",
        "memory spaci",
        "memory spacin",
        "memory spacing",
        "r",
        "re",
        "ret",
        "retr",
        "retri",
        "retrie",
        "retriev",
        "retrieva",
        "retrieval",
        "a",
        "ar",
        "arc",
        "arch",
        "archi",
        "archit",
        "archite",
        "architec",
        "architect",
        "architectu",
        "architectur",
        "architecture",
        "t",
        "to",
        "tok",
        "toke",
        "token_42",
    ];
    let final_marker = format!("Note {}", notes.saturating_sub(1));
    let before_count = harness.hub.view_count(view_id);
    let mut receive_latencies = Vec::with_capacity(prefixes.len() + 1);
    let mut acks = Vec::with_capacity(prefixes.len() + 1);
    for q in prefixes {
        let (_, ack) = harness.send_msg(
            "library",
            json!({ "watch": { "id": view_id, "kind": "search", "q": q, "limit": 20 } }),
        )?;
        acks.push(ack);
        thread::sleep(Duration::from_millis(2));
    }
    let final_sent = Instant::now();
    let (_, final_ack) = harness.send_msg(
        "library",
        json!({ "watch": { "id": view_id, "kind": "search", "q": format!("\"{final_marker}\""), "limit": 5 } }),
    )?;
    acks.push(final_ack);

    let timeout = Duration::from_secs(30);
    for ack in acks {
        receive_latencies.push(ack.recv_timeout(timeout)?);
    }

    let mut final_latency = None;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        if let Ok((at, msg)) = rx.recv_timeout(rem) {
            let hits_final = msg
                .get("data")
                .and_then(|d| d.get("rows"))
                .and_then(Value::as_array)
                .is_some_and(|rows| {
                    rows.iter().any(|row| {
                        row.get("title")
                            .and_then(Value::as_str)
                            .is_some_and(|title| title == final_marker)
                    })
                });
            if hits_final {
                final_latency = Some(at.saturating_duration_since(final_sent));
                break;
            }
        }
    }
    let final_latency =
        final_latency.ok_or("timed out waiting for final rapid search query answer")?;
    let delivered = harness.hub.view_count(view_id).saturating_sub(before_count);
    let _ = harness.send_msg("library", json!({ "unwatch": view_id }));

    print_stats("rapid search receive", &mut receive_latencies);
    println!(
        "  {:<34} {:.2}ms  (queries_sent={}, responses_delivered={})",
        "time from last keystroke to answer",
        ms(final_latency),
        prefixes.len() + 1,
        delivered
    );
    Ok(())
}

fn run_direct_throughput(notes: usize) -> BenchResult {
    let dir = tempfile::tempdir()?;
    let vault_root = dir.path().join("vault");
    let index_path = dir.path().join("index.sqlite");
    seed_vault(&vault_root, notes)?;

    let mut vault = Vault::open_with_index(&vault_root, &index_path)?;
    let t0 = Instant::now();
    let cold_report = vault.scan()?;
    let cold_dur = t0.elapsed();

    let t1 = Instant::now();
    let _warm_report = vault.scan()?;
    let warm_dur = t1.elapsed();

    fs::write(
        vault_root.join("notes/Note 0.md"),
        synthetic_note(0, notes, 99),
    )?;
    let t2 = Instant::now();
    vault.refresh("notes/Note 0.md")?;
    let refresh_dur = t2.elapsed();

    println!("\n[6] Direct Vault scan / refresh throughput ({notes} notes):");
    println!(
        "  cold scan:     {:7.2}ms  ({:.0} notes/sec, parsed={})",
        ms(cold_dur),
        notes as f64 / cold_dur.as_secs_f64(),
        cold_report.parsed
    );
    println!("  warm rescan:   {:7.2}ms", ms(warm_dur));
    println!("  1-file refresh:{:7.2}ms", ms(refresh_dur));
    Ok(())
}

fn main() -> BenchResult {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut notes: usize = 3_000;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--notes" && i + 1 < args.len() {
            notes = args[i + 1].parse()?;
            i += 2;
        } else {
            i += 1;
        }
    }

    let dir = tempfile::tempdir()?;
    let vault_root = dir.path().join("vault");
    let index_path = dir.path().join("index.sqlite");
    let seed_start = Instant::now();
    seed_vault(&vault_root, notes)?;
    println!(
        "=== moonframe-notes SQLite WAL concurrency benchmark ({notes} synthetic notes, seeded in {:.2}s) ===",
        seed_start.elapsed().as_secs_f64()
    );

    let wal_path = PathBuf::from(format!("{}-wal", index_path.display()));
    let stop_wal = Arc::new(AtomicBool::new(false));
    let peak_wal = Arc::new(AtomicU64::new(0));
    let wal_monitor = {
        let wal_path = wal_path.clone();
        let stop_wal = Arc::clone(&stop_wal);
        let peak_wal = Arc::clone(&peak_wal);
        thread::spawn(move || {
            while !stop_wal.load(Ordering::Relaxed) {
                if let Ok(meta) = fs::metadata(&wal_path) {
                    peak_wal.fetch_max(meta.len(), Ordering::Relaxed);
                }
                thread::sleep(Duration::from_millis(5));
            }
        })
    };

    // --- Scenario 1: Cold startup scan + live watch views, search, and saves ---
    let harness = ProviderHarness::start(&vault_root, &index_path)?;
    let cold_start = Instant::now();
    harness.tick_now()?;
    thread::sleep(Duration::from_millis(10));
    let mut s1 = run_interactive_reads_and_saves(&harness, "cold", 30, 20, 20)?;
    let _ = harness.wait_ready(1, Duration::from_secs(60))?;
    let cold_total = cold_start.elapsed();
    println!(
        "\n[1] Cold startup scan ({notes} notes) + concurrent watch/search/saves (total ready={:.2}ms, {:.0} notes/s):",
        ms(cold_total),
        notes as f64 / cold_total.as_secs_f64()
    );
    print_stats("watch views (receive)", &mut s1.view_receive);
    print_stats("watch views (e2e answer)", &mut s1.view_e2e);
    print_stats("search views (receive)", &mut s1.search_receive);
    print_stats("search views (e2e answer)", &mut s1.search_e2e);
    print_stats("editor saves (receive)", &mut s1.save_receive);

    // --- Scenario 2: Incremental reindex (500 modified notes) + watch/search/saves ---
    let reindex_count = 500.min(notes);
    harness.pause_ticks(true)?;
    modify_notes(&vault_root, notes, reindex_count, 1)?;
    let v_before = harness.trigger_rescan(&vault_root, "reopen-s2")?;
    let s2_start = Instant::now();
    harness.pause_ticks(false)?;
    harness.tick_now()?;
    thread::sleep(Duration::from_millis(10));
    let mut s2 = run_interactive_reads_and_saves(&harness, "rescan", 30, 20, 20)?;
    let _ = harness.wait_ready(v_before + 1, Duration::from_secs(60))?;
    let s2_total = s2_start.elapsed();
    println!(
        "\n[2] Incremental reindex ({reindex_count} modified notes) + concurrent watch/search/saves (total ready={:.2}ms):",
        ms(s2_total)
    );
    print_stats("watch views (receive)", &mut s2.view_receive);
    print_stats("watch views (e2e answer)", &mut s2.view_e2e);
    print_stats("search views (receive)", &mut s2.search_receive);
    print_stats("search views (e2e answer)", &mut s2.search_e2e);
    print_stats("editor saves (receive)", &mut s2.save_receive);

    // --- Scenario 3: File-watcher burst (200 modified notes) + watch/search/saves ---
    let burst_count = 200.min(notes);
    harness.pause_ticks(true)?;
    modify_notes(&vault_root, notes, burst_count, 2)?;
    thread::sleep(Duration::from_millis(350));
    let s3_start = Instant::now();
    harness.pause_ticks(false)?;
    harness.tick_now()?;
    thread::sleep(Duration::from_millis(5));
    let mut s3 = run_interactive_reads_and_saves(&harness, "watchburst", 30, 20, 20)?;
    let s3_total = s3_start.elapsed();
    println!(
        "\n[3] File-watcher burst ({burst_count} modified notes) + concurrent watch/search/saves (window={:.2}ms):",
        ms(s3_total)
    );
    print_stats("watch views (receive)", &mut s3.view_receive);
    print_stats("watch views (e2e answer)", &mut s3.view_e2e);
    print_stats("search views (receive)", &mut s3.search_receive);
    print_stats("search views (e2e answer)", &mut s3.search_e2e);
    print_stats("editor saves (receive)", &mut s3.save_receive);

    // --- Scenario 4: Interactive writes (`write_high`) during 500-note reindex ---
    harness.pause_ticks(true)?;
    modify_notes(&vault_root, notes, reindex_count, 3)?;
    let v_before = harness.trigger_rescan(&vault_root, "reopen-s4")?;
    let s4_start = Instant::now();
    harness.pause_ticks(false)?;
    harness.tick_now()?;
    thread::sleep(Duration::from_millis(10));
    let (mut w_recv, mut w_e2e) = run_interactive_writes(&harness, "writes", 10)?;
    let _ = harness.wait_ready(v_before + 1, Duration::from_secs(60))?;
    let s4_total = s4_start.elapsed();
    println!(
        "\n[4] Interactive writes (10 creates) during {reindex_count}-note background reindex (total ready={:.2}ms):",
        ms(s4_total)
    );
    print_stats("interactive writes (receive)", &mut w_recv);
    print_stats("interactive writes (e2e reply)", &mut w_e2e);

    // --- Scenario 5: Rapid-typing search storm during 300-note reindex ---
    harness.pause_ticks(true)?;
    modify_notes(&vault_root, notes, 300.min(notes), 4)?;
    let _ = harness.trigger_rescan(&vault_root, "reopen-s5")?;
    harness.pause_ticks(false)?;
    harness.tick_now()?;
    thread::sleep(Duration::from_millis(10));
    println!("\n[5] Rapid-typing search storm (41 keystrokes, 2ms apart) during 300-note reindex:");
    run_rapid_search_storm(&harness, notes)?;

    let shutdown_dur = harness.shutdown();
    stop_wal.store(true, Ordering::Relaxed);
    let _ = wal_monitor.join();
    let final_wal = fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
    println!(
        "\n[WAL & Shutdown] shutdown={:.2}ms  peak_wal={:.2} MiB  post_shutdown_wal={final_wal} bytes",
        ms(shutdown_dur),
        peak_wal.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0),
    );

    run_direct_throughput(notes)?;
    Ok(())
}
