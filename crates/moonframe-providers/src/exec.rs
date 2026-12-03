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
//! - `kill { id }` terminates a spawned child.
//!
//! Every spawned child is killed and reaped when the provider stops or reloads.

use {
    crate::{Data, ExecAccess, Message, exec_access::valid_env_name},
    base64::Engine as _,
    serde::Deserialize,
    serde_json::{Value, json},
    std::{
        collections::BTreeMap,
        env,
        io::{Read, Write},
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
/// Maximum length of a caller-supplied `tag`.
const TAG_MOST: usize = 256;

/// Safe baseline host environment variables forwarded to child processes.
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

/// Environment variable names (uppercase) that a wasm provider may never set
/// via per-call `env` (loader injection, path hijacking, interpreter startup).
const FORBIDDEN_ENV: &[&str] = &[
    "BASH_ENV",
    "CDPATH",
    "CLASSPATH",
    "ENV",
    "GCONV_PATH",
    "HOSTALIASES",
    "IFS",
    "JAVA_TOOL_OPTIONS",
    "LOCPATH",
    "NODE_OPTIONS",
    "PATH",
    "PERL5LIB",
    "PERL5OPT",
    "PS4",
    "PYTHONHOME",
    "PYTHONPATH",
    "PYTHONSTARTUP",
    "RUBYOPT",
    "SHELLOPTS",
    "SSLKEYLOGFILE",
    "_JAVA_OPTIONS",
];

/// One provider's command runner.
pub(crate) struct Runner {
    provider: String,
    folder: PathBuf,
    access: ExecAccess,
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

enum StdinMsg {
    Data(Vec<u8>),
    Eof,
}

struct StdinOut {
    sender: mpsc::Sender<StdinMsg>,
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
        self.stop.load(Ordering::Relaxed) || self.cancelled.load(Ordering::Relaxed)
    }

    fn send(&self, mut answer: Value) -> bool {
        if self.over() {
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
            if self.over() {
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

    fn end(&self, answer: Value) -> bool {
        self.jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
        self.send(answer)
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        for (_, job) in
            std::mem::take(&mut *self.jobs.lock().unwrap_or_else(PoisonError::into_inner))
        {
            job.cancelled.store(true, Ordering::Relaxed);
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
        inbox: mpsc::Sender<Message>,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            provider: provider.to_owned(),
            folder: folder.to_owned(),
            access,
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
        let program = resolve_program(command)?;
        let mut built = Command::new(&program);
        built.env_clear();
        let search_path = crate::program::default_search_path();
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
        let stdin_thread = child_stdin.map(|mut pipe| {
            std::thread::spawn(move || {
                if let Some(bytes) = input {
                    let _ = pipe.write_all(&bytes);
                }
            })
        });
        let stdout_thread = child_stdout.map(|pipe| std::thread::spawn(move || read_capped(pipe)));
        let stderr_thread = child_stderr.map(|pipe| std::thread::spawn(move || read_capped(pipe)));

        let deadline = Instant::now() + timeout;
        let mut timed_out = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status.code()),
                Ok(None) if self.stop.load(Ordering::Relaxed) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("provider is stopping".to_owned());
                },
                Ok(None) if Instant::now() >= deadline => {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                },
                Ok(None) => std::thread::sleep(POLL),
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("waiting for `{command}`: {error}"));
                },
            }
        };
        if let Some(handle) = stdin_thread {
            let _ = handle.join();
        }
        let (stdout, out_trunc) = stdout_thread
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        let (stderr, err_trunc) = stderr_thread
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();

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

        let (sender, incoming_stdin) = mpsc::channel();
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
            cancelled,
            jobs: self.jobs.clone(),
            queued: self.queued.clone(),
        };

        if let Some(mut pipe) = child_stdin {
            let waiting = waiting.clone();
            let _ = std::thread::Builder::new()
                .name("provider-exec-in".to_owned())
                .spawn(move || {
                    while let Ok(msg) = incoming_stdin.recv() {
                        match msg {
                            StdinMsg::Data(bytes) => {
                                waiting.fetch_sub(bytes.len(), Ordering::AcqRel);
                                if pipe.write_all(&bytes).is_err() || pipe.flush().is_err() {
                                    break;
                                }
                            },
                            StdinMsg::Eof => break,
                        }
                    }
                });
        }

        let stdout_handle = child_stdout.map(|pipe| {
            let reply = reply.clone();
            std::thread::Builder::new()
                .name("provider-exec-out".to_owned())
                .spawn(move || pump_output(pipe, "stdout", lines, &reply))
        });
        let stderr_handle = child_stderr.map(|pipe| {
            let reply = reply.clone();
            std::thread::Builder::new()
                .name("provider-exec-err".to_owned())
                .spawn(move || pump_output(pipe, "stderr", lines, &reply))
        });

        let _ = std::thread::Builder::new()
            .name("provider-exec-wait".to_owned())
            .spawn(move || {
                supervise(child, stdout_handle, stderr_handle, &reply);
                drop(place);
            });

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
        let size = bytes.as_ref().map_or(0, Vec::len);
        if size > MAX_WRITE {
            return Err(format!("a write is at most {MAX_WRITE} bytes"));
        }
        let jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        let stdin = jobs
            .get(&id)
            .map(|job| &job.stdin)
            .ok_or_else(|| format!("no process {id} is running"))?;
        if let Some(bytes) = bytes {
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
            if stdin.sender.send(StdinMsg::Data(bytes)).is_err() {
                stdin.waiting.fetch_sub(size, Ordering::AcqRel);
                return Err(format!("process {id} has closed stdin"));
            }
        }
        if eof {
            let _ = stdin.sender.send(StdinMsg::Eof);
        }
        Ok(json!({}).to_string())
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
            job.cancelled.store(true, Ordering::Relaxed);
        }
        Ok(json!({ "killed": job.is_some() }).to_string())
    }
}

fn forbidden_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.starts_with("LD_")
        || upper.starts_with("DYLD_")
        || upper.starts_with("BASH_FUNC_")
        || FORBIDDEN_ENV.contains(&upper.as_str())
}

fn resolve_program(command: &str) -> Result<PathBuf, String> {
    let path = Path::new(command);
    if path.is_absolute() {
        return path
            .is_file()
            .then(|| path.to_owned())
            .ok_or_else(|| format!("`{command}` does not exist"));
    }
    crate::program::find(command, &crate::program::default_search_path())
        .ok_or_else(|| format!("cannot find `{command}` on PATH"))
}

fn read_capped<R: Read>(mut reader: R) -> (Vec<u8>, bool) {
    let mut output = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut truncated = false;
    while let Ok(read) = reader.read(&mut chunk) {
        if read == 0 {
            break;
        }
        let room = MAX_OUTPUT.saturating_sub(output.len());
        let take = read.min(room);
        output.extend_from_slice(&chunk[..take]);
        if take < read {
            truncated = true;
        }
    }
    (output, truncated)
}

fn put_output(answer: &mut Value, field: &str, bytes: Vec<u8>, text: bool) {
    match (text, String::from_utf8(bytes)) {
        (true, Ok(string)) => answer[field] = string.into(),
        (_, Ok(string)) => {
            answer[format!("{field}_base64")] = base64::engine::general_purpose::STANDARD
                .encode(string)
                .into();
        },
        (_, Err(err)) => {
            answer[format!("{field}_base64")] = base64::engine::general_purpose::STANDARD
                .encode(err.into_bytes())
                .into();
        },
    }
}

fn pump_output<R: Read>(mut reader: R, stream: &str, lines: bool, reply: &Reply) {
    let mut buffer = vec![0u8; MAX_CHUNK];
    let mut line_buf: Vec<u8> = Vec::new();
    loop {
        if reply.over() {
            return;
        }
        match reader.read(&mut buffer) {
            Ok(0) => {
                if lines && !line_buf.is_empty() {
                    if line_buf.ends_with(b"\r") {
                        line_buf.pop();
                    }
                    let line = String::from_utf8_lossy(&line_buf).into_owned();
                    reply.send(json!({ "event": stream, "line": line }));
                }
                return;
            },
            Ok(read) if lines => {
                for &byte in &buffer[..read] {
                    if byte == b'\n' {
                        if line_buf.ends_with(b"\r") {
                            line_buf.pop();
                        }
                        let line = String::from_utf8_lossy(&line_buf).into_owned();
                        line_buf.clear();
                        if !reply.send(json!({ "event": stream, "line": line })) {
                            return;
                        }
                    } else if line_buf.len() < MAX_LINE {
                        line_buf.push(byte);
                    }
                }
            },
            Ok(read) => {
                let encoded = base64::engine::general_purpose::STANDARD.encode(&buffer[..read]);
                if !reply.send(json!({ "event": stream, "base64": encoded })) {
                    return;
                }
            },
            Err(_) => return,
        }
    }
}

fn supervise(
    mut child: Child,
    stdout: Option<std::io::Result<std::thread::JoinHandle<()>>>,
    stderr: Option<std::io::Result<std::thread::JoinHandle<()>>>,
    reply: &Reply,
) {
    let status = loop {
        if reply.over() {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status.code()),
            Ok(None) => std::thread::sleep(POLL),
            Err(error) => break Err(error.to_string()),
        }
    };
    // Join readers so stdout/stderr events reach `receive` before `exit`.
    if let Some(Ok(handle)) = stdout {
        let _ = handle.join();
    }
    if let Some(Ok(handle)) = stderr {
        let _ = handle.join();
    }
    match status {
        Ok(code) => {
            reply.end(json!({ "event": "exit", "status": code }));
        },
        Err(error) => {
            reply.end(json!({ "error": error }));
        },
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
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

    #[cfg(unix)]
    #[test]
    fn run_and_spawn_work_and_refuse_unlisted_commands_and_env() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let mut runner = Runner::new(
            "test",
            dir.path(),
            ExecAccess {
                commands: vec!["cat".to_owned(), "echo".to_owned(), "sleep".to_owned()],
                env: Vec::new(),
            },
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
        assert!(call(&mut runner, "run", json!({ "command": "sh" })).is_err());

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

        // Interactive spawn with stdin/stdout lines + eof + exit
        let spawned = call(
            &mut runner,
            "spawn",
            json!({ "command": "cat", "tag": "rpc" }),
        )
        .unwrap();
        let id = spawned["id"].as_u64().unwrap();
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

        // Timeout kills long command
        let timed = call(
            &mut runner,
            "run",
            json!({ "command": "sleep", "args": ["10"], "timeout": 0.2 }),
        )
        .unwrap();
        assert_eq!(timed["timed_out"], true);
    }
}
