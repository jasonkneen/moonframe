//! Running a program the user installed (an engine, a converter): without a
//! shell, stopped when the user cancels or it takes too long, with what it
//! prints read as it runs so a full pipe never stalls it.

use {
    crate::engine::Cancel,
    std::{
        ffi::OsStr,
        io::{BufRead, BufReader, Read},
        path::Path,
        process::{Command, ExitStatus, Stdio},
        sync::{
            Arc,
            atomic::{AtomicU32, Ordering},
        },
        thread,
        time::{Duration, Instant},
    },
};

/// How often a running program is looked at.
const POLL: Duration = Duration::from_millis(50);
/// How much of a failing program's stderr reaches the user.
const MAX_ERROR: usize = 400;
/// No progress seen yet.
const UNKNOWN: u32 = u32::MAX;

/// What a program that ran to the end printed.
pub(crate) struct Output {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

impl Output {
    /// Its stdout if it succeeded, else why not, named `name`.
    pub(crate) fn ok(self, name: &str) -> Result<String, String> {
        if self.status.success() {
            return Ok(self.stdout);
        }
        let error = self.stderr.trim();
        let tail = error
            .char_indices()
            .rev()
            .nth(MAX_ERROR)
            .map_or(error, |(start, _)| &error[start..]);
        Err(format!("`{name}` failed: {}. {tail}", self.status)
            .trim()
            .to_owned())
    }
}

/// Runs `program` with `arguments` until it ends, `cancel` is set or
/// `timeout` passes. `progress` hears each percentage it prints on stderr
/// as `progress = N%` (whisper.cpp's `-pp`), from 0 to 1. `name` is what
/// errors call it.
pub(crate) fn run<S: AsRef<OsStr>>(
    name: &str,
    program: &Path,
    arguments: impl IntoIterator<Item = S>,
    cancel: &Cancel,
    timeout: Duration,
    progress: &dyn Fn(f32),
) -> Result<Output, String> {
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not run `{name}`: {error}"))?;
    let percent = Arc::new(AtomicU32::new(UNKNOWN));
    let stdout = drain(child.stdout.take());
    let stderr = drain_lines(child.stderr.take(), Arc::clone(&percent));
    let started = Instant::now();
    let mut told = UNKNOWN;
    let status = loop {
        let now = percent.load(Ordering::Relaxed);
        if now != told {
            told = now;
            progress(now as f32 / 100.0);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if cancel.is_set() => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Cancelled".into());
            },
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("`{name}` took too long"));
            },
            Ok(None) => thread::sleep(POLL),
            Err(error) => return Err(format!("Lost `{name}`: {error}")),
        }
    };
    Ok(Output {
        status,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// Reads stderr a line at a time, noting the last percentage it gave.
fn drain_lines(
    pipe: Option<impl Read + Send + 'static>,
    percent: Arc<AtomicU32>,
) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut text = String::new();
        let Some(pipe) = pipe else {
            return text;
        };
        let mut reader = BufReader::new(pipe);
        let mut line = Vec::new();
        while reader
            .read_until(b'\n', &mut line)
            .is_ok_and(|read| read > 0)
        {
            let piece = String::from_utf8_lossy(&line);
            if let Some(value) = percentage(&piece) {
                percent.store(value, Ordering::Relaxed);
            }
            text.push_str(&piece);
            line.clear();
        }
        text
    })
}

/// `N` from a line saying `progress = N%`.
pub(crate) fn percentage(line: &str) -> Option<u32> {
    let (_, rest) = line.split_once("progress =")?;
    let digits: String = rest
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok().filter(|value| *value <= 100)
}
