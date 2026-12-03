//! Process-group cleanup, bounded reaping with background zombie collection,
//! bounded pipe reading, line pumping, and child supervision for `exec`.

use {
    super::{EXIT_DRAIN, KILL_GRACE, MAX_CHUNK, MAX_LINE, MAX_OUTPUT, POLL, Reply},
    crate::file_access::WriteRoots,
    base64::Engine as _,
    serde_json::{Value, json},
    std::{
        env,
        ffi::OsString,
        io::Read,
        path::{Path, PathBuf},
        process::Child,
        sync::{
            OnceLock,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::{Duration, Instant},
    },
};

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

/// Polling interval for the shared background zombie reaper.
const REAPER_POLL: Duration = Duration::from_millis(100);

pub(super) fn kill_process_group(child: &mut Child) {
    crate::process::kill_group(child);
}

/// Shared lazy background reaper that finishes waiting on slow-to-exit killed
/// children so callers stay bounded without ever leaving zombies behind.
fn background_reaper() -> &'static mpsc::Sender<Child> {
    static REAPER: OnceLock<mpsc::Sender<Child>> = OnceLock::new();
    REAPER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Child>();
        let _ = std::thread::Builder::new()
            .name("provider-exec-reaper".to_owned())
            .spawn(move || {
                let mut pending: Vec<Child> = Vec::new();
                loop {
                    if pending.is_empty() {
                        match rx.recv() {
                            Ok(child) => pending.push(child),
                            Err(_) => return,
                        }
                    } else {
                        match rx.recv_timeout(REAPER_POLL) {
                            Ok(child) => pending.push(child),
                            Err(mpsc::RecvTimeoutError::Timeout) => {},
                            Err(mpsc::RecvTimeoutError::Disconnected) => {},
                        }
                    }
                    while let Ok(child) = rx.try_recv() {
                        pending.push(child);
                    }
                    pending.retain_mut(|child| matches!(child.try_wait(), Ok(None)));
                }
            });
        tx
    })
}

/// Waits up to `max_wait` for `child` to exit; if it is still alive at the
/// deadline, hands it off to the background reaper so no zombie is left.
pub(super) fn reap_bounded(mut child: Child, max_wait: Duration) {
    let deadline = Instant::now() + max_wait;
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) if Instant::now() >= deadline => {
                let _ = background_reaper().send(child);
                return;
            },
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

pub(super) fn recv_bounded<T>(
    rx: &mpsc::Receiver<T>,
    deadline: Instant,
    stop: &AtomicBool,
) -> Option<T> {
    loop {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return rx.try_recv().ok();
        };
        match rx.recv_timeout(remaining.min(POLL)) {
            Ok(value) => return Some(value),
            Err(mpsc::RecvTimeoutError::Timeout) => {},
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

pub(super) fn forbidden_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.starts_with("LD_")
        || upper.starts_with("DYLD_")
        || upper.starts_with("BASH_FUNC_")
        || FORBIDDEN_ENV.contains(&upper.as_str())
}

/// Returns `default_search_path()` with any directory covered by a provider's
/// `[files] write` root removed, so neither direct command lookup nor child
/// processes spawning subcommands via `PATH` can execute a planted binary.
pub(super) fn filtered_search_path(write_roots: &WriteRoots) -> OsString {
    let raw = crate::program::default_search_path();
    let roots = write_roots.resolved();
    if roots.is_empty() {
        return raw;
    }
    let kept: Vec<PathBuf> = env::split_paths(&raw)
        .filter(|dir| {
            let resolved = crate::file_access::resolve_path(dir).unwrap_or_else(|| dir.clone());
            !roots.iter().any(|root| resolved.starts_with(root))
        })
        .collect();
    env::join_paths(kept).unwrap_or_default()
}

/// Resolves an allowlisted command to an absolute path (preserving any final
/// symlink so multicall binaries like `cargo` -> `rustup` keep their invoked
/// `argv[0]`), and refuses any binary whose link or canonical target lies
/// inside any installed or active provider's `[files] write` root.
pub(super) fn resolve_program(
    command: &str,
    search_path: &std::ffi::OsStr,
    write_roots: &WriteRoots,
) -> Result<PathBuf, String> {
    let path = Path::new(command);
    let resolved = if path.is_absolute() {
        path.is_file()
            .then(|| path.to_owned())
            .ok_or_else(|| format!("`{command}` does not exist"))?
    } else {
        crate::program::find(command, search_path)
            .ok_or_else(|| format!("cannot find `{command}` on PATH"))?
    };
    let file_name = resolved
        .file_name()
        .ok_or_else(|| format!("`{command}` has no file name"))?;
    let parent = match resolved.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    // Canonicalize the parent directory so relative PATH entries never shift
    // when `prepare` sets `current_dir`, without following the final symlink.
    let invoked = parent
        .canonicalize()
        .map_err(|error| format!("cannot resolve `{command}`: {error}"))?
        .join(file_name);
    let real = invoked
        .canonicalize()
        .map_err(|error| format!("cannot resolve `{command}`: {error}"))?;
    let roots = write_roots.resolved();
    if roots
        .iter()
        .any(|root| invoked.starts_with(root) || real.starts_with(root))
    {
        return Err(format!(
            "refused to run `{command}`: its resolved path is inside a writable `[files] write` root"
        ));
    }
    Ok(invoked)
}

pub(super) fn read_capped<R: Read>(mut reader: R, stop: &AtomicBool) -> (Vec<u8>, bool) {
    let mut output = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut truncated = false;
    while !stop.load(Ordering::Relaxed) {
        let Ok(read) = reader.read(&mut chunk) else {
            break;
        };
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

pub(super) fn put_output(answer: &mut Value, field: &str, bytes: Vec<u8>, text: bool) {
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

pub(super) fn pump_output<R: Read>(mut reader: R, stream: &str, lines: bool, reply: &Reply) {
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
                    } else {
                        if line_buf.len() >= MAX_LINE {
                            reply.end(json!({
                                "error": format!("{stream} line exceeded {MAX_LINE} bytes")
                            }));
                            reply.cancelled.store(true, Ordering::SeqCst);
                            return;
                        }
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

/// Waits for a reader thread to finish draining. While the shared output queue
/// still holds unread bytes (`queued_bytes > 0`), backpressure is active rather
/// than a leaked pipe, so the idle timeout only runs once the queue is empty.
fn wait_reader(done: &mpsc::Receiver<()>, idle_limit: Duration, reply: &Reply) -> bool {
    let mut idle_since: Option<Instant> = None;
    loop {
        if reply.over() {
            return false;
        }
        match done.recv_timeout(POLL) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return true,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if reply.queued_bytes() > 0 {
                    idle_since = None;
                } else {
                    let started = *idle_since.get_or_insert_with(Instant::now);
                    if started.elapsed() >= idle_limit {
                        return done.try_recv().is_ok();
                    }
                }
            },
        }
    }
}

pub(super) fn supervise(
    mut child: Child,
    stdout_done: &mpsc::Receiver<()>,
    stderr_done: &mpsc::Receiver<()>,
    reply: &Reply,
) {
    let status = loop {
        if reply.over() {
            kill_process_group(&mut child);
            reap_bounded(child, EXIT_DRAIN);
            return;
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status.code()),
            Ok(None) => std::thread::sleep(POLL),
            Err(error) => break Err(error.to_string()),
        }
    };
    let mut out_ok = wait_reader(stdout_done, EXIT_DRAIN, reply);
    let mut err_ok = wait_reader(stderr_done, EXIT_DRAIN, reply);
    if (!out_ok || !err_ok) && !reply.over() {
        // Pipes remained open with an empty queue: tear down any lingering
        // descendants in the process group and allow a brief final drain.
        kill_process_group(&mut child);
        if !out_ok {
            out_ok = wait_reader(stdout_done, KILL_GRACE, reply);
        }
        if !err_ok {
            err_ok = wait_reader(stderr_done, KILL_GRACE, reply);
        }
    }
    if reply.over() {
        return;
    }
    match status {
        Ok(code) if out_ok && err_ok => {
            reply.end(json!({ "event": "exit", "status": code }));
        },
        Ok(code) => {
            // Stop stuck readers before delivering `exit` so no output can ever
            // arrive after `exit`, and flag the abandonment explicitly.
            reply.cancelled.store(true, Ordering::SeqCst);
            reply.end_after_abandon(json!({
                "event": "exit",
                "status": code,
                "truncated": true,
            }));
        },
        Err(error) => {
            reply.cancelled.store(true, Ordering::SeqCst);
            reply.end_after_abandon(json!({ "error": error }));
        },
    }
}
