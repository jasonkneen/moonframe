//! Process-group cleanup, bounded pipe reading, line pumping, and child
//! supervision for the `exec` capability.

use {
    super::{EXIT_DRAIN, KILL_GRACE, MAX_CHUNK, MAX_LINE, MAX_OUTPUT, POLL, Reply},
    base64::Engine as _,
    serde_json::{Value, json},
    std::{
        io::Read,
        path::{Path, PathBuf},
        process::Child,
        sync::{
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

pub(super) fn kill_process_group(child: &mut Child) {
    crate::process::kill_group(child);
}

pub(super) fn reap_bounded(child: &mut Child, max_wait: Duration) {
    let deadline = Instant::now() + max_wait;
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) if Instant::now() >= deadline => return,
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

pub(super) fn resolve_program(command: &str) -> Result<PathBuf, String> {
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
                            reply.cancelled.store(true, Ordering::Relaxed);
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

fn wait_reader(done: &mpsc::Receiver<()>, deadline: Instant, reply: &Reply) -> bool {
    loop {
        if reply.over() {
            return false;
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return done.try_recv().is_ok();
        };
        match done.recv_timeout(remaining.min(POLL)) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return true,
            Err(mpsc::RecvTimeoutError::Timeout) => {},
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
            reap_bounded(&mut child, EXIT_DRAIN);
            return;
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status.code()),
            Ok(None) => std::thread::sleep(POLL),
            Err(error) => break Err(error.to_string()),
        }
    };
    // Drain readers cleanly before sending `exit`, but bound the wait so a
    // lingering descendant holding pipes open cannot pin the slot forever.
    let deadline = Instant::now() + EXIT_DRAIN;
    let out_ok = wait_reader(stdout_done, deadline, reply);
    let err_ok = wait_reader(stderr_done, deadline, reply);
    if (!out_ok || !err_ok) && !reply.over() {
        kill_process_group(&mut child);
        let grace = Instant::now() + KILL_GRACE;
        if !out_ok {
            let _ = wait_reader(stdout_done, grace, reply);
        }
        if !err_ok {
            let _ = wait_reader(stderr_done, grace, reply);
        }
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
