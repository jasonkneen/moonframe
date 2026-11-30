//! Dedicated read-only search worker with latest-query-wins cancellation and
//! coalescing.
//!
//! Rapid typing into a live `search` view overwrites any queued search for that
//! `(owner, view_id)` and bumps its per-view [`AtomicU64`] generation. If the
//! worker is currently executing an older query for the same view, SQLite is
//! interrupted via [`rusqlite::InterruptHandle`] while holding the queue lock
//! so stale FTS5 scans abort immediately without interrupting another view's
//! query.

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
        time::{Duration, Instant},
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
    sent: HashMap<ViewKey, String>,
    in_flight: Option<ViewKey>,
    stopped: bool,
    finished: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    done: Condvar,
    interrupt: rusqlite::InterruptHandle,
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
            done: Condvar::new(),
            interrupt,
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

        {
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
            if force_send {
                queue.sent.remove(&key);
            }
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
            // Check `in_flight` and interrupt together under the queue lock so
            // we never interrupt a different view's query that starts after
            // releasing the lock.
            if queue.in_flight.as_ref() == Some(&key) {
                self.shared.interrupt.interrupt();
            }
        }
        self.shared.wake.notify_one();
    }

    /// Cancels any queued or in-flight search for `(owner, view_id)`.
    pub(super) fn cancel(&self, key: &ViewKey) {
        let mut queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(latest_gen) = queue.generations.remove(key) {
            latest_gen.fetch_add(1, Ordering::AcqRel);
        }
        queue.pending.remove(key);
        queue.sent.remove(key);
        if queue.in_flight.as_ref() == Some(key) {
            self.shared.interrupt.interrupt();
        }
    }

    /// Stops the search worker, waiting up to `timeout` before detaching so
    /// closing a vault session is always bounded.
    pub(super) fn stop_fast(&mut self, timeout: Duration) {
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
        self.shared.interrupt.interrupt();
        self.shared.wake.notify_all();
        let deadline = Instant::now() + timeout;
        while !queue.finished {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (guard, wait) = self
                .shared
                .done
                .wait_timeout(queue, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            queue = guard;
            if wait.timed_out() {
                break;
            }
        }
        let finished = queue.finished;
        drop(queue);
        if let Some(worker) = self.worker.take()
            && finished
        {
            let _ = worker.join();
        }
    }
}

impl Drop for SearchWorker {
    fn drop(&mut self) {
        self.stop_fast(Duration::from_millis(250));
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
                        if job.generation != job.latest_gen.load(Ordering::Acquire) {
                            continue;
                        }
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

        let started = Instant::now();
        let result = index.search(&job.query, job.offset, job.limit);

        let answer = match result {
            Ok(rows) => json!({ "rows": rows, "offset": job.offset }),
            Err(error) if is_interrupted(&error) => {
                // If this query is still current, retry it rather than dropping
                // it on a teardown race from an earlier interrupted query.
                let mut queue = shared.queue.lock().unwrap_or_else(PoisonError::into_inner);
                queue.in_flight = None;
                if !queue.stopped
                    && job.generation == job.latest_gen.load(Ordering::Acquire)
                    && !queue.pending.contains_key(&key)
                {
                    queue.pending.insert(key.clone(), job);
                    queue.order.push_front(key);
                }
                continue;
            },
            Err(problem) => json!({ "error": problem.to_string() }),
        };

        slow(
            "view",
            &format!("{}/{} search", job.owner, job.view_id),
            started,
        );

        let print = views::fingerprint(&answer);
        // Clear `in_flight`, verify the result is still current, and record the
        // sent fingerprint atomically under `queue` so an unsent stale result
        // is never cached in `sent`.
        let should_send = {
            let mut queue = shared.queue.lock().unwrap_or_else(PoisonError::into_inner);
            queue.in_flight = None;
            let stale = queue.stopped || job.generation != job.latest_gen.load(Ordering::Acquire);
            let unchanged = !job.force_send && queue.sent.get(&key) == Some(&print);
            if stale || unchanged {
                false
            } else {
                queue.sent.insert(key, print);
                true
            }
        };
        if !should_send {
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

    drop(index);
    {
        let mut queue = shared.queue.lock().unwrap_or_else(PoisonError::into_inner);
        queue.in_flight = None;
        queue.finished = true;
    }
    shared.done.notify_all();
}
