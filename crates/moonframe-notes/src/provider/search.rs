//! Dedicated read-only search worker with latest-query-wins cancellation and
//! coalescing.
//!
//! Rapid typing into a live `search` view overwrites any queued search for that
//! `(owner, view_id)` and bumps its per-view [`AtomicU64`] generation. If the
//! worker is currently executing an older query for the same view, SQLite is
//! interrupted via [`rusqlite::InterruptHandle`] so stale FTS5 scans abort
//! immediately and never delay the newest keystroke.

use {
    super::{send_to_origin, slow, views},
    crate::{Error, Index},
    moonframe_providers::{Handle, Origin},
    serde_json::{Value, json},
    std::{
        collections::{HashMap, VecDeque},
        path::Path,
        sync::{
            Arc, Condvar, Mutex, PoisonError,
            atomic::{AtomicU64, Ordering},
        },
        thread::{self, JoinHandle},
        time::Instant,
    },
};

pub(super) type ViewKey = (String, String);

struct SearchJob {
    owner: String,
    view_id: String,
    query: String,
    offset: usize,
    limit: usize,
    generation: u64,
    latest_gen: Arc<AtomicU64>,
    host: Handle,
    origin: Origin,
    force_send: bool,
}

#[derive(Default)]
struct Queue {
    order: VecDeque<ViewKey>,
    pending: HashMap<ViewKey, SearchJob>,
    generations: HashMap<ViewKey, Arc<AtomicU64>>,
    in_flight: Option<ViewKey>,
    stopped: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    interrupt: rusqlite::InterruptHandle,
    sent: Mutex<HashMap<ViewKey, String>>,
}

pub(super) struct SearchWorker {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl SearchWorker {
    pub(super) fn start(index_path: &Path) -> Result<Self, Error> {
        let index = Index::open_read_only(index_path)?;
        let interrupt = index.interrupt_handle();
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            wake: Condvar::new(),
            interrupt,
            sent: Mutex::new(HashMap::new()),
        });
        let worker_shared = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("moonframe-notes-search".into())
            .spawn(move || run_search(index, &worker_shared))?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }

    /// Submits (or coalesces) a live `search` view query. Any older queued or
    /// in-flight search for the same `(owner, view_id)` is superseded via its
    /// `AtomicU64` generation.
    pub(super) fn submit(
        &self,
        owner: String,
        view_id: String,
        query: &Value,
        host: Handle,
        origin: Origin,
        force_send: bool,
    ) {
        let key = (owner.clone(), view_id.clone());
        let q = query
            .get("q")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let offset = query
            .get("offset")
            .and_then(Value::as_u64)
            .map_or(0, |value| value as usize);
        let limit = query
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(50, |value| value as usize)
            .clamp(1, 500);

        let should_interrupt = {
            let mut queue = self
                .shared
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if queue.stopped {
                return;
            }
            let latest_gen = Arc::clone(
                queue
                    .generations
                    .entry(key.clone())
                    .or_insert_with(|| Arc::new(AtomicU64::new(0))),
            );
            let generation = latest_gen.fetch_add(1, Ordering::AcqRel) + 1;
            let already_queued = queue.pending.contains_key(&key);
            queue.pending.insert(key.clone(), SearchJob {
                owner,
                view_id,
                query: q,
                offset,
                limit,
                generation,
                latest_gen,
                host,
                origin,
                force_send,
            });
            if !already_queued {
                queue.order.push_back(key.clone());
            }
            queue.in_flight.as_ref() == Some(&key)
        };
        if force_send {
            let mut sent = self
                .shared
                .sent
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            sent.remove(&key);
        }
        if should_interrupt {
            self.shared.interrupt.interrupt();
        }
        self.shared.wake.notify_one();
    }

    /// Cancels any queued or in-flight search for `(owner, view_id)`.
    pub(super) fn cancel(&self, key: &ViewKey) {
        let should_interrupt = {
            let mut queue = self
                .shared
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(latest_gen) = queue.generations.remove(key) {
                latest_gen.fetch_add(1, Ordering::AcqRel);
            }
            queue.pending.remove(key);
            queue.in_flight.as_ref() == Some(key)
        };
        {
            let mut sent = self
                .shared
                .sent
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            sent.remove(key);
        }
        if should_interrupt {
            self.shared.interrupt.interrupt();
        }
    }

    pub(super) fn stop(&mut self) {
        {
            let mut queue = self
                .shared
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            queue.stopped = true;
            for latest_gen in queue.generations.values() {
                latest_gen.fetch_add(1, Ordering::AcqRel);
            }
            queue.pending.clear();
            queue.order.clear();
        }
        self.shared.interrupt.interrupt();
        self.shared.wake.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for SearchWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

fn is_interrupted(error: &Error) -> bool {
    matches!(
        error,
        Error::Index(err)
            if err.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted)
    )
}

fn run_search(index: Index, shared: &Shared) {
    loop {
        let next = {
            let mut queue = shared.queue.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if queue.stopped {
                    break None;
                }
                if let Some(key) = queue.order.pop_front() {
                    if let Some(job) = queue.pending.remove(&key) {
                        queue.in_flight = Some(key.clone());
                        break Some((key, job));
                    }
                    continue;
                }
                queue = shared
                    .wake
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };

        let Some((key, job)) = next else {
            break;
        };

        if job.generation != job.latest_gen.load(Ordering::Acquire) {
            clear_in_flight(shared);
            continue;
        }

        let started = Instant::now();
        let result = index.search(&job.query, job.offset, job.limit);
        clear_in_flight(shared);

        if job.generation != job.latest_gen.load(Ordering::Acquire) {
            continue;
        }

        let answer = match result {
            Ok(rows) => json!({ "rows": rows, "offset": job.offset }),
            Err(error) if is_interrupted(&error) => continue,
            Err(problem) => json!({ "error": problem.to_string() }),
        };

        slow(
            "view",
            &format!("{}/{} search", job.owner, job.view_id),
            started,
        );

        let print = views::fingerprint(&answer);
        let should_send = {
            let mut sent = shared.sent.lock().unwrap_or_else(PoisonError::into_inner);
            if !job.force_send && sent.get(&key) == Some(&print) {
                false
            } else {
                sent.insert(key, print);
                true
            }
        };
        if !should_send {
            continue;
        }
        // Final staleness check right before sending to the mod.
        if job.generation != job.latest_gen.load(Ordering::Acquire) {
            continue;
        }
        let message = json!({ "view": job.view_id, "data": answer });
        tracing::debug!(
            target: "commonplace",
            view = %job.view_id,
            owner = %job.owner,
            bytes = message.to_string().len(),
            "sent"
        );
        send_to_origin(&job.host, job.origin, &job.owner, message);
    }
}

fn clear_in_flight(shared: &Shared) {
    let mut queue = shared.queue.lock().unwrap_or_else(PoisonError::into_inner);
    queue.in_flight = None;
}
