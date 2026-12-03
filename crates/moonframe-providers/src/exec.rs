//! The `exec` capability: running allowlisted external programs (one-shot or
//! long-lived interactive stdio daemons) for wasm providers, through
//! `host_call("exec", method, args)`.
//!
//! - `run { command, args?, stdin? | stdin_base64?, env?, timeout?, text? }`
//!   runs an allowlisted command directly (never through a shell) and returns
//!   `{ status, stdout | stdout_base64, stderr | stderr_base64, timed_out?, truncated? }`.
//! - `spawn { command, args?, env?, tag?, lines? }` starts a long-lived child
//!   and answers `{ id }` at once. Output arrives at `receive` as
//!   `{ exec = { id, tag?, ... } }`:
//!   - `{ event = "stdout" | "stderr", line }` (when `lines = true`, default)
//!     or `{ event = "stdout" | "stderr", base64 }` (when `lines = false`);
//!   - `{ event = "exit", status }` once it exits, or `{ error }`.
//! - `write { id, text? | base64?, eof? }` writes to a spawned child's stdin
//!   (and optionally closes it).
//! - `kill { id }` terminates a spawned child and its process group.
//!
//! Every spawned child (and its process group on Unix) is killed and reaped
//! when the provider stops or reloads.

mod io;
#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests;

use {
    crate::{Data, ExecAccess, Message, exec_access::valid_env_name},
    base64::Engine as _,
    io::{
        filtered_search_path, forbidden_env, kill_process_group, pump_output, put_output,
        read_capped, reap_bounded, recv_bounded, resolve_program, supervise,
    },
    serde::Deserialize,
    serde_json::{Value, json},
    std::{
        collections::BTreeMap,
        env,
        io::Write,
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        sync::{
            Arc, Condvar, Mutex, PoisonError,
            atomic::{AtomicBool, AtomicUsize, Ordering},
            mpsc,
        },
        time::{Duration, Instant},
    },
};

/// Concurrent processes (`run` + `spawn`) one provider may have at once.
pub(crate) const MAX_PROCS: usize = 8;
/// Bytes of incoming child output queued for `receive`.
pub(crate) const MAX_QUEUED: usize = 16 * 1024 * 1024;
/// Largest stdout or stderr buffer captured by `run`.
const MAX_OUTPUT: usize = 4 * 1024 * 1024;
/// Largest single `stdin` or `write` payload.
const MAX_WRITE: usize = 1024 * 1024;
/// Most outgoing stdin bytes waiting on one spawned child.
const MAX_OUTGOING: usize = 4 * 1024 * 1024;
/// Most queued outgoing stdin messages waiting on one spawned child.
const MAX_OUTGOING_MESSAGES: usize = 1024;
/// Largest raw chunk delivered in binary `spawn` mode.
const MAX_CHUNK: usize = 64 * 1024;
/// Largest single line delivered in line `spawn` mode.
const MAX_LINE: usize = 1024 * 1024;
/// Longest JSON arguments accepted.
const MAX_ARGS_BYTES: usize = MAX_WRITE / 3 * 4 + 64 * 1024;
/// Most argv arguments passed to one invocation.
const MAX_ARGV: usize = 256;
/// Most per-call env entries passed to one invocation.
const MAX_CALL_ENV: usize = 64;
/// Default and maximum timeout for `run`.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_TIMEOUT: Duration = Duration::from_secs(60);
/// Poll interval for process exit, timeout, and backpressure waits.
const POLL: Duration = Duration::from_millis(50);
/// Grace window for draining pipes after a child exits cleanly.
const EXIT_DRAIN: Duration = Duration::from_millis(500);
/// Short grace window for draining pipes or reaping after SIGKILL.
const KILL_GRACE: Duration = Duration::from_millis(150);
/// Maximum length of a caller-supplied `tag`.
const TAG_MOST: usize = 256;

/// Environment variables forwarded from the host.
const BASE_ENV: &[&str] = &[
    "HOME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "LOGNAME",
    "TERM",
    "TMPDIR",
    "USER",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    #[cfg(windows)]
    "APPDATA",
    #[cfg(windows)]
    "COMSPEC",
    #[cfg(windows)]
    "LOCALAPPDATA",
    #[cfg(windows)]
    "SYSTEMROOT",
    #[cfg(windows)]
    "TEMP",
    #[cfg(windows)]
    "TMP",
    #[cfg(windows)]
    "USERPROFILE",
];

/// One provider's command runner.
pub(crate) struct Runner {
    provider: String,
    folder: PathBuf,
    access: ExecAccess,
    write_roots: crate::file_access::WriteRoots,
    inbox: mpsc::Sender<Message>,
    in_flight: Arc<AtomicUsize>,
    next: u64,
    stop: Arc<AtomicBool>,
    jobs: Jobs,
    queued: Arc<Queued>,
}

struct Queued {
    bytes: Mutex<usize>,
    room: Condvar,
    most: usize,
}

impl Queued {
    fn new(most: usize) -> Self {
        Self {
            bytes: Mutex::new(0),
            room: Condvar::new(),
            most,
        }
    }
}

type Jobs = Arc<Mutex<BTreeMap<u64, Job>>>;

struct StdinMsg {
    data: Vec<u8>,
    eof: bool,
}

struct StdinOut {
    sender: mpsc::SyncSender<StdinMsg>,
    waiting: Arc<AtomicUsize>,
}

struct Job {
    cancelled: Arc<AtomicBool>,
    stdin: StdinOut,
}

#[derive(Clone)]
struct Reply {
    id: u64,
    tag: Option<String>,
    inbox: mpsc::Sender<Message>,
    stop: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    jobs: Jobs,
    queued: Arc<Queued>,
}

impl Reply {
    fn over(&self) -> bool {
        self.stop.load(Ordering::SeqCst) || self.cancelled.load(Ordering::SeqCst)
    }

    fn queued_bytes(&self) -> usize {
        *self
            .queued
            .bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn deliver(&self, mut answer: Value, ignore_cancelled: bool) -> bool {
        let stopped = || {
            self.stop.load(Ordering::SeqCst)
                || (!ignore_cancelled && self.cancelled.load(Ordering::SeqCst))
        };
        if stopped() {
            return false;
        }
        answer["id"] = self.id.into();
        if let Some(tag) = &self.tag {
            answer["tag"] = tag.clone().into();
        }
        let data = crate::from_json(&json!({ "exec": answer })).unwrap_or_else(|error| {
            Data::map([(
                "exec".to_owned(),
                Data::map([
                    ("id".to_owned(), Data::Integer(self.id as i64)),
                    ("error".to_owned(), Data::from(error.to_string())),
                ]),
            )])
        });
        let size = crate::json::json(&data).to_string().len();
        let mut bytes = self
            .queued
            .bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while *bytes > 0 && bytes.saturating_add(size) > self.queued.most {
            if stopped() {
                return false;
            }
            bytes = self
                .queued
                .room
                .wait_timeout(bytes, POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        *bytes += size;
        drop(bytes);
        self.inbox
            .send(Message {
                from: String::new(),
                data,
                origin: None,
            })
            .is_ok()
    }

    fn send(&self, answer: Value) -> bool {
        self.deliver(answer, false)
    }

    fn end(&self, answer: Value) -> bool {
        self.jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
        self.deliver(answer, false)
    }

    /// Used only after `cancelled` has been set to silence stuck reader
    /// threads, so a final `exit` with `truncated = true` still reaches the
    /// provider and no output can arrive after it.
    fn end_after_abandon(&self, answer: Value) -> bool {
        self.jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
        self.deliver(answer, true)
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        for (_, job) in
            std::mem::take(&mut *self.jobs.lock().unwrap_or_else(PoisonError::into_inner))
        {
            job.cancelled.store(true, Ordering::SeqCst);
        }
    }
}

struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunArgs {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    stdin: Option<String>,
    #[serde(default)]
    stdin_base64: Option<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    timeout: Option<f64>,
    #[serde(default = "default_true")]
    text: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpawnArgs {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default = "default_true")]
    lines: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    id: u64,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    base64: Option<String>,
    #[serde(default)]
    eof: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KillArgs {
    id: u64,
}

impl Runner {
    pub(crate) fn new(
        provider: &str,
        folder: &Path,
        access: ExecAccess,
        write_roots: crate::file_access::WriteRoots,
        inbox: mpsc::Sender<Message>,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            provider: provider.to_owned(),
            folder: folder.to_owned(),
            access,
            write_roots,
            inbox,
            in_flight: Arc::default(),
            next: 0,
            stop,
            jobs: Jobs::default(),
            queued: Arc::new(Queued::new(MAX_QUEUED)),
        }
    }

    pub(crate) fn taken(&self, size: usize) {
        let mut bytes = self
            .queued
            .bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *bytes = bytes.saturating_sub(size);
        self.queued.room.notify_all();
    }

    /// `host_call("exec", method, args)`.
    pub(crate) fn call(&mut self, method: &str, args: &str) -> Result<String, String> {
        if args.len() > MAX_ARGS_BYTES {
            return Err(format!("exec's arguments exceed {MAX_ARGS_BYTES} bytes"));
        }
        match method {
            "kill" => self.kill(args),
            "run" => self.run(args),
            "spawn" => self.spawn(args),
            "write" => self.write(args),
            other => Err(format!(
                "`exec` has no method `{other}`; it has `run`, `spawn`, `write` and `kill`"
            )),
        }
    }

    fn place(&self) -> Result<Place, String> {
        self.in_flight
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_PROCS).then_some(n + 1)
            })
            .map_err(|_| format!("{MAX_PROCS} processes are already running"))?;
        Ok(Place(self.in_flight.clone()))
    }

    fn prepare(
        &self,
        command: &str,
        args: &[String],
        extra_env: &BTreeMap<String, String>,
    ) -> Result<Command, String> {
        if !self.access.allows_command(command) {
            return Err(format!(
                "`{command}` is not among the commands this provider may run: list it in `[exec] commands`"
            ));
        }
        if args.len() > MAX_ARGV {
            return Err(format!("`args` has at most {MAX_ARGV} items"));
        }
        if args.iter().any(|arg| arg.contains('\0')) {
            return Err("`args` may not contain NUL bytes".to_owned());
        }
        if extra_env.len() > MAX_CALL_ENV {
            return Err(format!("`env` has at most {MAX_CALL_ENV} entries"));
        }
        for (key, value) in extra_env {
            if !valid_env_name(key) {
                return Err(format!("`env`: `{key}` is not a valid variable name"));
            }
            if forbidden_env(key) {
                return Err(format!("`env`: setting `{key}` is not allowed"));
            }
            if value.contains('\0') {
                return Err(format!("`env`: `{key}` may not contain NUL bytes"));
            }
        }
        let search_path = filtered_search_path(&self.write_roots);
        let program = resolve_program(command, &search_path, &self.write_roots)?;
        let mut built = Command::new(&program);
        built.env_clear();
        if !search_path.is_empty() {
            built.env("PATH", search_path);
        }
        for key in BASE_ENV {
            if let Some(value) = env::var_os(key) {
                built.env(key, value);
            }
        }
        for key in &self.access.env {
            if let Some(value) = env::var_os(key) {
                built.env(key, value);
            }
        }
        for (key, value) in extra_env {
            built.env(key, value);
        }
        if self.folder.is_dir() {
            built.current_dir(&self.folder);
        }
        built.args(args);
        built.stdin(Stdio::piped());
        built.stdout(Stdio::piped());
        built.stderr(Stdio::piped());
        // Put the child in its own process group so timeout/stop kills descendants too.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut built, 0);
        Ok(built)
    }

    fn run(&mut self, args: &str) -> Result<String, String> {
        let RunArgs {
            command,
            args,
            stdin,
            stdin_base64,
            env,
            timeout,
            text,
        } = serde_json::from_str(args).map_err(|error| format!("`run`'s arguments: {error}"))?;
        let input = match (stdin, stdin_base64) {
            (None, None) => None,
            (Some(text), None) => Some(text.into_bytes()),
            (None, Some(encoded)) => Some(
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(|error| format!("`stdin_base64`: {error}"))?,
            ),
            (Some(_), Some(_)) => return Err("give `stdin` or `stdin_base64`, not both".to_owned()),
        };
        if input.as_ref().is_some_and(|bytes| bytes.len() > MAX_WRITE) {
            return Err(format!("`stdin` is at most {MAX_WRITE} bytes"));
        }
        let timeout = match timeout {
            None => DEFAULT_TIMEOUT,
            Some(seconds) if seconds >= 0.1 && seconds <= MAX_TIMEOUT.as_secs_f64() => {
                Duration::from_secs_f64(seconds)
            },
            Some(_) => {
                return Err(format!(
                    "`timeout` is 0.1 to {} seconds",
                    MAX_TIMEOUT.as_secs()
                ));
            },
        };
        let mut built = self.prepare(&command, &args, &env)?;
        let _place = self.place()?;
        tracing::debug!(provider = %self.provider, command, "exec run");
        let mut child = built
            .spawn()
            .map_err(|error| format!("cannot start `{command}`: {error}"))?;
        let child_stdin = child.stdin.take();
        let child_stdout = child.stdout.take();
        let child_stderr = child.stderr.take();

        let (out_tx, out_rx) = mpsc::sync_channel(1);
        let (err_tx, err_rx) = mpsc::sync_channel(1);
        let reader_stop = Arc::new(AtomicBool::new(false));
        let spawn_helpers = (|| -> Result<(), String> {
            if let Some(mut pipe) = child_stdin {
                std::thread::Builder::new()
                    .name("provider-exec-run-in".to_owned())
                    .spawn(move || {
                        if let Some(bytes) = input {
                            let _ = pipe.write_all(&bytes);
                        }
                    })
                    .map_err(|error| format!("cannot start stdin writer: {error}"))?;
            }
            if let Some(pipe) = child_stdout {
                let stop = reader_stop.clone();
                std::thread::Builder::new()
                    .name("provider-exec-run-out".to_owned())
                    .spawn(move || {
                        let _ = out_tx.send(read_capped(pipe, &stop));
                    })
                    .map_err(|error| format!("cannot start stdout reader: {error}"))?;
            } else {
                let _ = out_tx.send((Vec::new(), false));
            }
            if let Some(pipe) = child_stderr {
                let stop = reader_stop.clone();
                std::thread::Builder::new()
                    .name("provider-exec-run-err".to_owned())
                    .spawn(move || {
                        let _ = err_tx.send(read_capped(pipe, &stop));
                    })
                    .map_err(|error| format!("cannot start stderr reader: {error}"))?;
            } else {
                let _ = err_tx.send((Vec::new(), false));
            }
            Ok(())
        })();
        if let Err(error) = spawn_helpers {
            reader_stop.store(true, Ordering::Relaxed);
            kill_process_group(&mut child);
            reap_bounded(child, KILL_GRACE);
            return Err(error);
        }

        let deadline = Instant::now() + timeout;
        let mut timed_out = false;
        let mut child_opt = Some(child);
        let status = loop {
            let Some(running) = child_opt.as_mut() else {
                break None;
            };
            match running.try_wait() {
                Ok(Some(status)) => break Some(status.code()),
                Ok(None) if self.stop.load(Ordering::Relaxed) => {
                    reader_stop.store(true, Ordering::Relaxed);
                    if let Some(mut c) = child_opt.take() {
                        kill_process_group(&mut c);
                        reap_bounded(c, KILL_GRACE);
                    }
                    return Err("provider is stopping".to_owned());
                },
                Ok(None) if Instant::now() >= deadline => {
                    timed_out = true;
                    reader_stop.store(true, Ordering::Relaxed);
                    if let Some(mut c) = child_opt.take() {
                        kill_process_group(&mut c);
                        reap_bounded(c, KILL_GRACE);
                    }
                    break None;
                },
                Ok(None) => std::thread::sleep(POLL),
                Err(error) => {
                    reader_stop.store(true, Ordering::Relaxed);
                    if let Some(mut c) = child_opt.take() {
                        kill_process_group(&mut c);
                        reap_bounded(c, KILL_GRACE);
                    }
                    return Err(format!("waiting for `{command}`: {error}"));
                },
            }
        };

        // Drain stdout/stderr strictly within the remaining timeout budget.
        let mut drain_until = if timed_out {
            Instant::now() + KILL_GRACE
        } else {
            deadline.min(Instant::now() + EXIT_DRAIN)
        };
        let mut out_opt = recv_bounded(&out_rx, drain_until, &self.stop);
        let mut err_opt = recv_bounded(&err_rx, drain_until, &self.stop);
        if (out_opt.is_none() || err_opt.is_none()) && !self.stop.load(Ordering::Relaxed) {
            // A descendant may still hold the pipes open after the child exited:
            // kill the process group and allow a brief final drain.
            reader_stop.store(true, Ordering::Relaxed);
            if let Some(c) = child_opt.as_mut() {
                kill_process_group(c);
            }
            drain_until = Instant::now() + KILL_GRACE;
            if out_opt.is_none() {
                out_opt = recv_bounded(&out_rx, drain_until, &self.stop);
            }
            if err_opt.is_none() {
                err_opt = recv_bounded(&err_rx, drain_until, &self.stop);
            }
        }
        if self.stop.load(Ordering::Relaxed) {
            return Err("provider is stopping".to_owned());
        }
        let (stdout, out_trunc) = out_opt.unwrap_or_default();
        let (stderr, err_trunc) = err_opt.unwrap_or_default();

        let mut answer = json!({ "status": status.flatten() });
        put_output(&mut answer, "stdout", stdout, text);
        put_output(&mut answer, "stderr", stderr, text);
        if timed_out {
            answer["timed_out"] = true.into();
        }
        if out_trunc || err_trunc {
            answer["truncated"] = true.into();
        }
        Ok(answer.to_string())
    }

    fn spawn(&mut self, args: &str) -> Result<String, String> {
        let SpawnArgs {
            command,
            args,
            env,
            tag,
            lines,
        } = serde_json::from_str(args).map_err(|error| format!("`spawn`'s arguments: {error}"))?;
        if tag.as_ref().is_some_and(|tag| tag.len() > TAG_MOST) {
            return Err(format!("`tag` is at most {TAG_MOST} bytes"));
        }
        let mut built = self.prepare(&command, &args, &env)?;
        let place = self.place()?;
        tracing::debug!(provider = %self.provider, command, "exec spawn");
        let mut child = built
            .spawn()
            .map_err(|error| format!("cannot start `{command}`: {error}"))?;
        let child_stdin = child.stdin.take();
        let child_stdout = child.stdout.take();
        let child_stderr = child.stderr.take();

        let (sender, incoming_stdin) = mpsc::sync_channel(MAX_OUTGOING_MESSAGES);
        let waiting = Arc::new(AtomicUsize::new(0));
        self.next += 1;
        let id = self.next;
        let cancelled = Arc::new(AtomicBool::new(false));
        self.jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, Job {
                cancelled: cancelled.clone(),
                stdin: StdinOut {
                    sender,
                    waiting: waiting.clone(),
                },
            });
        let reply = Reply {
            id,
            tag,
            inbox: self.inbox.clone(),
            stop: self.stop.clone(),
            cancelled: cancelled.clone(),
            jobs: self.jobs.clone(),
            queued: self.queued.clone(),
        };

        // Hold `child` in a shared slot until the supervisor thread takes it,
        // so any helper-thread spawn error can still kill and reap the child.
        let child_slot = Arc::new(Mutex::new(Some(child)));
        let cleanup =
            |child_slot: &Arc<Mutex<Option<Child>>>, jobs: &Jobs, cancelled: &Arc<AtomicBool>| {
                cancelled.store(true, Ordering::SeqCst);
                jobs.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
                if let Some(mut child) = child_slot
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take()
                {
                    kill_process_group(&mut child);
                    reap_bounded(child, KILL_GRACE);
                }
            };

        if let Some(mut pipe) = child_stdin {
            let waiting = waiting.clone();
            if let Err(error) = std::thread::Builder::new()
                .name("provider-exec-in".to_owned())
                .spawn(move || {
                    while let Ok(msg) = incoming_stdin.recv() {
                        if !msg.data.is_empty() {
                            waiting.fetch_sub(msg.data.len(), Ordering::AcqRel);
                            if pipe.write_all(&msg.data).is_err() || pipe.flush().is_err() {
                                break;
                            }
                        }
                        if msg.eof {
                            break;
                        }
                    }
                })
            {
                cleanup(&child_slot, &self.jobs, &cancelled);
                return Err(format!("cannot start stdin writer: {error}"));
            }
        }

        let (out_done_tx, out_done_rx) = mpsc::sync_channel(1);
        if let Some(pipe) = child_stdout {
            let reply = reply.clone();
            if let Err(error) = std::thread::Builder::new()
                .name("provider-exec-out".to_owned())
                .spawn(move || {
                    pump_output(pipe, "stdout", lines, &reply);
                    let _ = out_done_tx.send(());
                })
            {
                cleanup(&child_slot, &self.jobs, &cancelled);
                return Err(format!("cannot start stdout reader: {error}"));
            }
        } else {
            let _ = out_done_tx.send(());
        }

        let (err_done_tx, err_done_rx) = mpsc::sync_channel(1);
        if let Some(pipe) = child_stderr {
            let reply = reply.clone();
            if let Err(error) = std::thread::Builder::new()
                .name("provider-exec-err".to_owned())
                .spawn(move || {
                    pump_output(pipe, "stderr", lines, &reply);
                    let _ = err_done_tx.send(());
                })
            {
                cleanup(&child_slot, &self.jobs, &cancelled);
                return Err(format!("cannot start stderr reader: {error}"));
            }
        } else {
            let _ = err_done_tx.send(());
        }

        let supervisor_child = child_slot.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("provider-exec-wait".to_owned())
            .spawn(move || {
                if let Some(child) = supervisor_child
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take()
                {
                    supervise(child, &out_done_rx, &err_done_rx, &reply);
                }
                drop(place);
            })
        {
            cleanup(&child_slot, &self.jobs, &cancelled);
            return Err(format!("cannot start process supervisor: {error}"));
        }

        Ok(json!({ "id": id }).to_string())
    }

    fn write(&mut self, args: &str) -> Result<String, String> {
        let WriteArgs {
            id,
            text,
            base64,
            eof,
        } = serde_json::from_str(args).map_err(|error| format!("`write`'s arguments: {error}"))?;
        let bytes = match (text, base64) {
            (Some(text), None) => Some(text.into_bytes()),
            (None, Some(encoded)) => Some(
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(|error| format!("`base64`: {error}"))?,
            ),
            (None, None) if eof => None,
            _ => return Err("give `text`, `base64`, or `eof = true`".to_owned()),
        };
        if let Some(ref payload) = bytes {
            if payload.is_empty() {
                return Err(
                    "cannot write an empty payload; pass `eof = true` to close stdin".to_owned(),
                );
            }
            if payload.len() > MAX_WRITE {
                return Err(format!("a write is at most {MAX_WRITE} bytes"));
            }
        }
        let jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        let stdin = jobs
            .get(&id)
            .map(|job| &job.stdin)
            .ok_or_else(|| format!("no process {id} is running"))?;
        let data = bytes.unwrap_or_default();
        let size = data.len();
        if size > 0 {
            stdin
                .waiting
                .try_update(Ordering::AcqRel, Ordering::Acquire, |waiting| {
                    (waiting + size <= MAX_OUTGOING).then_some(waiting + size)
                })
                .map_err(|_| {
                    format!(
                        "process {id} already has {MAX_OUTGOING} bytes waiting for stdin; write again once they have been read"
                    )
                })?;
        }
        // Enqueue data and `eof` atomically in one channel slot so a full queue
        // can never accept the payload while rejecting the EOF marker.
        match stdin.sender.try_send(StdinMsg { data, eof }) {
            Ok(()) => Ok(json!({}).to_string()),
            Err(mpsc::TrySendError::Full(_)) => {
                if size > 0 {
                    stdin.waiting.fetch_sub(size, Ordering::AcqRel);
                }
                Err(format!(
                    "process {id} already has {MAX_OUTGOING_MESSAGES} writes waiting for stdin"
                ))
            },
            Err(mpsc::TrySendError::Disconnected(_)) => {
                if size > 0 {
                    stdin.waiting.fetch_sub(size, Ordering::AcqRel);
                }
                Err(format!("process {id} has closed stdin"))
            },
        }
    }

    fn kill(&mut self, args: &str) -> Result<String, String> {
        let KillArgs { id } =
            serde_json::from_str(args).map_err(|error| format!("`kill`'s arguments: {error}"))?;
        let job = self
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
        if let Some(job) = job.as_ref() {
            job.cancelled.store(true, Ordering::SeqCst);
        }
        Ok(json!({ "killed": job.is_some() }).to_string())
    }
}
