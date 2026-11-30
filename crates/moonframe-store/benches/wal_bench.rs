use {
    moonframe_core::Data,
    moonframe_store::Store,
    rusqlite::{Connection, OpenFlags},
    std::{
        collections::BTreeMap,
        sync::{
            Arc, Barrier,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        thread,
        time::{Duration, Instant},
    },
};

type BenchResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn sample_payload(index: usize) -> Data {
    let mut map = BTreeMap::new();
    map.insert(
        "id".to_owned(),
        Data::Integer(i64::try_from(index).unwrap_or(0)),
    );
    map.insert("active".to_owned(), Data::Bool(index.is_multiple_of(2)));
    map.insert(
        "ratio".to_owned(),
        Data::Number(0.25 + (index % 10) as f64 * 0.1),
    );
    map.insert(
        "label".to_owned(),
        Data::String(format!("workspace-module-state-{index:04}")),
    );
    map.insert(
        "items".to_owned(),
        Data::List(vec![
            Data::String("explorer".to_owned()),
            Data::String("terminal".to_owned()),
            Data::String("notes".to_owned()),
            Data::Integer(i64::try_from(index % 100).unwrap_or(0)),
        ]),
    );
    Data::Map(map)
}

struct Stats {
    p50: Duration,
    p95: Duration,
    p99: Duration,
    max: Duration,
}

fn summarize(samples: &mut [Duration]) -> Stats {
    if samples.is_empty() {
        return Stats {
            p50: Duration::ZERO,
            p95: Duration::ZERO,
            p99: Duration::ZERO,
            max: Duration::ZERO,
        };
    }
    samples.sort_unstable();
    let at = |pct: f64| {
        let len = samples.len();
        let idx = (((len as f64) * pct).ceil() as usize).saturating_sub(1);
        samples[idx.min(len - 1)]
    };
    Stats {
        p50: at(0.50),
        p95: at(0.95),
        p99: at(0.99),
        max: samples[samples.len() - 1],
    }
}

fn fmt_dur(d: Duration) -> String {
    let micros = d.as_secs_f64() * 1_000_000.0;
    if micros >= 1_000.0 {
        format!("{:.2} ms", micros / 1_000.0)
    } else {
        format!("{micros:.1} us")
    }
}

fn bench_single_key_writes() -> BenchResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("single.sqlite");
    let store = Store::open(&path)?;

    // Warmup
    for i in 0..10 {
        store.save_state("mod:warmup", &sample_payload(i));
        store.flush();
    }

    let iterations = 1_500usize;
    let mut latencies = Vec::with_capacity(iterations);
    let total_start = Instant::now();
    for i in 0..iterations {
        let payload = sample_payload(i);
        let key = format!("mod:key-{}", i % 32);
        let start = Instant::now();
        store.save_state(&key, &payload);
        store.flush();
        latencies.push(start.elapsed());
    }
    let total = total_start.elapsed();
    let stats = summarize(&mut latencies);
    let throughput = (iterations as f64) / total.as_secs_f64();

    println!(
        "[1] single-key save_state+flush (n={iterations}): p50={}  p95={}  p99={}  max={}  throughput={throughput:.1} commits/s",
        fmt_dur(stats.p50),
        fmt_dur(stats.p95),
        fmt_dur(stats.p99),
        fmt_dur(stats.max),
    );
    Ok(())
}

fn bench_burst_writes() -> BenchResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("burst.sqlite");
    let store = Store::open(&path)?;

    let bursts = 200usize;
    let keys_per_burst = 50usize;
    let payloads: Vec<Data> = (0..keys_per_burst).map(sample_payload).collect();
    let mut latencies = Vec::with_capacity(bursts);

    let total_start = Instant::now();
    for b in 0..bursts {
        let start = Instant::now();
        for (k, payload) in payloads.iter().enumerate() {
            let key = format!("mod:burst-{}-{k}", b % 4);
            store.save_state(&key, payload);
        }
        store.flush();
        latencies.push(start.elapsed());
    }
    let total = total_start.elapsed();
    let stats = summarize(&mut latencies);
    let bursts_per_sec = (bursts as f64) / total.as_secs_f64();
    let keys_per_sec = ((bursts * keys_per_burst) as f64) / total.as_secs_f64();

    println!(
        "[2] burst save_state+flush ({bursts}x{keys_per_burst} keys): p50={}  p95={}  p99={}  max={}  throughput={bursts_per_sec:.1} bursts/s ({keys_per_sec:.0} keys/s)",
        fmt_dur(stats.p50),
        fmt_dur(stats.p95),
        fmt_dur(stats.p99),
        fmt_dur(stats.max),
    );
    Ok(())
}

fn bench_concurrent_reads_under_write_load() -> BenchResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("concurrent.sqlite");
    let store = Arc::new(Store::open(&path)?);

    // Seed initial keys and topics.
    for i in 0..100 {
        store.save_state(&format!("mod:s-{i}"), &sample_payload(i));
    }
    for i in 0..40 {
        store.save_topic(&format!("topic/t-{i}"), &sample_payload(i));
    }
    store.flush();

    let writer_threads = 4usize;
    let reader_threads = 8usize;
    let state_reads_per_thread = 500usize;
    let topic_reads_per_thread = 150usize;

    let stop = Arc::new(AtomicBool::new(false));
    let write_commits = Arc::new(AtomicU64::new(0));
    let start_barrier = Arc::new(Barrier::new(writer_threads + reader_threads));

    let mut writers = Vec::with_capacity(writer_threads);
    for tid in 0..writer_threads {
        let store = Arc::clone(&store);
        let stop = Arc::clone(&stop);
        let write_commits = Arc::clone(&write_commits);
        let barrier = Arc::clone(&start_barrier);
        writers.push(thread::spawn(move || {
            let payloads: Vec<Data> = (0..16).map(|i| sample_payload(tid * 100 + i)).collect();
            barrier.wait();
            let mut seq = 0usize;
            while !stop.load(Ordering::Relaxed) {
                let idx = seq % payloads.len();
                store.save_state(&format!("mod:s-{}", (tid * 17 + seq) % 100), &payloads[idx]);
                if seq.is_multiple_of(4) {
                    store.save_topic(&format!("topic/t-{}", (tid * 7 + seq) % 40), &payloads[idx]);
                }
                if seq.is_multiple_of(8) {
                    store.flush();
                    write_commits.fetch_add(1, Ordering::Relaxed);
                }
                seq += 1;
            }
        }));
    }

    let read_wall_start = Instant::now();
    let mut readers = Vec::with_capacity(reader_threads);
    for tid in 0..reader_threads {
        let store = Arc::clone(&store);
        let barrier = Arc::clone(&start_barrier);
        readers.push(thread::spawn(move || {
            let mut state_latencies = Vec::with_capacity(state_reads_per_thread);
            let mut topic_latencies = Vec::with_capacity(topic_reads_per_thread);
            barrier.wait();
            let state_steps = state_reads_per_thread;
            let topic_every = (state_steps / topic_reads_per_thread).max(1);
            let mut topic_done = 0usize;
            for i in 0..state_steps {
                let key = format!("mod:s-{}", (tid * 23 + i) % 100);
                let t0 = Instant::now();
                let val = store.state(&key);
                state_latencies.push(t0.elapsed());
                std::hint::black_box(val);

                if i % topic_every == 0 && topic_done < topic_reads_per_thread {
                    let t1 = Instant::now();
                    let topics = store.topics();
                    topic_latencies.push(t1.elapsed());
                    std::hint::black_box(topics);
                    topic_done += 1;
                }
            }
            while topic_done < topic_reads_per_thread {
                let t1 = Instant::now();
                let topics = store.topics();
                topic_latencies.push(t1.elapsed());
                std::hint::black_box(topics);
                topic_done += 1;
            }
            (state_latencies, topic_latencies)
        }));
    }

    let mut all_state = Vec::with_capacity(reader_threads * state_reads_per_thread);
    let mut all_topics = Vec::with_capacity(reader_threads * topic_reads_per_thread);
    for reader in readers {
        let (s, t) = reader.join().map_err(|_| "reader thread panicked")?;
        all_state.extend(s);
        all_topics.extend(t);
    }
    let read_wall = read_wall_start.elapsed();
    stop.store(true, Ordering::Release);
    for writer in writers {
        writer.join().map_err(|_| "writer thread panicked")?;
    }

    let state_stats = summarize(&mut all_state);
    let topic_stats = summarize(&mut all_topics);
    let total_reads = (all_state.len() + all_topics.len()) as f64;
    let reads_per_sec = total_reads / read_wall.as_secs_f64();
    let commits = write_commits.load(Ordering::Relaxed);

    println!(
        "[3a] concurrent state() under {writer_threads}W/{reader_threads}R (n={}): p50={}  p95={}  p99={}  max={}",
        all_state.len(),
        fmt_dur(state_stats.p50),
        fmt_dur(state_stats.p95),
        fmt_dur(state_stats.p99),
        fmt_dur(state_stats.max),
    );
    println!(
        "[3b] concurrent topics() under {writer_threads}W/{reader_threads}R (n={}): p50={}  p95={}  p99={}  max={}  combined={reads_per_sec:.0} reads/s  writer_flushes={commits}",
        all_topics.len(),
        fmt_dur(topic_stats.p50),
        fmt_dur(topic_stats.p95),
        fmt_dur(topic_stats.p99),
        fmt_dur(topic_stats.max),
    );
    Ok(())
}

fn bench_concurrent_cold_open() -> BenchResult {
    let rounds = 25usize;
    let threads_per_round = 8usize;
    let total_attempts = rounds * threads_per_round;
    let mut succeeded = 0usize;
    let mut clean_rounds = 0usize;
    let mut latencies = Vec::with_capacity(total_attempts);
    let mut sample_error: Option<String> = None;

    for _ in 0..rounds {
        let dir = tempfile::tempdir()?;
        let path = Arc::new(dir.path().join("cold.sqlite"));
        let barrier = Arc::new(Barrier::new(threads_per_round));
        let mut handles = Vec::with_capacity(threads_per_round);

        for i in 0..threads_per_round {
            let path = Arc::clone(&path);
            let barrier = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                barrier.wait();
                let start = Instant::now();
                let res = Store::open(&path).inspect(|store| {
                    let _ = store.state(&format!("mod:probe-{i}"));
                });
                let elapsed = start.elapsed();
                (res.map(|_| ()), elapsed)
            }));
        }

        let mut round_ok = true;
        for handle in handles {
            let (res, elapsed) = handle.join().map_err(|_| "cold-open thread panicked")?;
            match res {
                Ok(()) => {
                    succeeded += 1;
                    latencies.push(elapsed);
                },
                Err(err) => {
                    round_ok = false;
                    if sample_error.is_none() {
                        sample_error = Some(err.to_string());
                    }
                },
            }
        }
        if round_ok {
            clean_rounds += 1;
        }
    }

    let stats = summarize(&mut latencies);
    let pct = (succeeded as f64 / total_attempts as f64) * 100.0;
    println!(
        "[4] cold concurrent open ({rounds} rounds x {threads_per_round} threads): ok={succeeded}/{total_attempts} ({pct:.1}%)  clean_rounds={clean_rounds}/{rounds}  p50={}  p95={}  p99={}  max={}",
        fmt_dur(stats.p50),
        fmt_dur(stats.p95),
        fmt_dur(stats.p99),
        fmt_dur(stats.max),
    );
    if let Some(err) = sample_error {
        println!("    sample open error: {err}");
    }
    Ok(())
}

fn bench_shutdown_drop() -> BenchResult {
    // 5a: Drop with 200 queued writes, no external reader.
    let rounds = 20usize;
    let queued = 200usize;
    let payloads: Vec<Data> = (0..queued).map(sample_payload).collect();
    let mut drop_latencies = Vec::with_capacity(rounds);

    for _ in 0..rounds {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("drop.sqlite");
        let store = Store::open(&path)?;
        store.save_state("mod:seed", &payloads[0]);
        store.flush();

        for (i, payload) in payloads.iter().enumerate() {
            store.save_state(&format!("mod:q-{}", i % 50), payload);
        }
        let start = Instant::now();
        drop(store);
        drop_latencies.push(start.elapsed());
    }
    let stats = summarize(&mut drop_latencies);
    println!(
        "[5a] Drop with {queued} queued writes (n={rounds}): p50={}  p95={}  p99={}  max={}",
        fmt_dur(stats.p50),
        fmt_dur(stats.p95),
        fmt_dur(stats.p99),
        fmt_dur(stats.max),
    );

    // 5b: Drop with queued writes while an external reader pins a WAL snapshot.
    let busy_rounds = 5usize;
    let mut busy_drop_latencies = Vec::with_capacity(busy_rounds);
    for _ in 0..busy_rounds {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("drop_busy.sqlite");
        let store = Store::open(&path)?;
        store.save_state("mod:seed", &payloads[0]);
        store.flush();

        let ext = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        ext.execute_batch("BEGIN DEFERRED; SELECT count(*) FROM state;")?;

        for (i, payload) in payloads.iter().take(50).enumerate() {
            store.save_state(&format!("mod:busy-{}", i % 20), payload);
        }
        let start = Instant::now();
        drop(store);
        busy_drop_latencies.push(start.elapsed());

        let _ = ext.execute_batch("COMMIT;");
    }
    let busy_stats = summarize(&mut busy_drop_latencies);
    println!(
        "[5b] Drop with 50 queued writes + pinned external reader (n={busy_rounds}): p50={}  p95={}  p99={}  max={}",
        fmt_dur(busy_stats.p50),
        fmt_dur(busy_stats.p95),
        fmt_dur(busy_stats.p99),
        fmt_dur(busy_stats.max),
    );
    Ok(())
}

fn main() -> BenchResult {
    println!("=== moonframe-store WAL concurrency benchmark ===");
    bench_single_key_writes()?;
    bench_burst_writes()?;
    bench_concurrent_reads_under_write_load()?;
    bench_concurrent_cold_open()?;
    bench_shutdown_drop()?;
    Ok(())
}
