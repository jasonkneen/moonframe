//! The `media` provider: starts the engine (crates/moonframe-media/engine,
//! a program of its own, so a decoder that crashes never takes the window
//! with it) and relays. A mod's message goes to the engine as a
//! `{"from": MOD, "message": ...}` line; the engine's `{"publish": STATE}`
//! lines become `app.media`, and its `{"send": {"to": MOD, "msg": ...}}`
//! lines go to that mod.
//!
//! An engine that ends is started again on the next message or tick,
//! waiting longer after each failure, and handed the last document opened.
//! Other messages sent while there is none are dropped. Built from source in a checkout,
//! the first start compiles it, which takes a while: meanwhile
//! `app.media.state` is `"building"`.

mod locate;

use {
    moonframe_core::Data,
    moonframe_providers::{Handle, Native, from_json, lines, to_json},
    serde_json::{Value, json},
    std::{
        io::Write,
        process::{Child, ChildStdin, Command, Stdio},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::{Duration, Instant},
    },
};

/// The longest line the engine may print: what a provider publishes is
/// capped at 1 MiB.
const MAX_LINE: usize = 2 << 20;
/// How long the engine has to leave once its input closes.
const LEAVE: Duration = Duration::from_secs(2);
/// The first wait before starting a failed engine again; each doubles.
const QUICKEST: Duration = Duration::from_millis(500);
const SLOWEST: Duration = Duration::from_secs(30);

/// The `media` provider, for `kind = "native"` in a provider.toml.
pub fn native() -> Box<dyn Native> {
    Box::new(Relay::default())
}

#[derive(Default)]
struct Relay {
    engine: Option<Engine>,
    /// A build from source under way, done when its flag is.
    building: Option<(
        thread::JoinHandle<Result<std::path::PathBuf, String>>,
        Arc<AtomicBool>,
    )>,
    /// When to try starting again after a failure, and the wait after.
    retry: Option<(Instant, Duration)>,
    /// The last document opened, as its line: the engine's state rather
    /// than a command, so an engine that starts (after a build, or again
    /// after a crash) is handed it.
    document: Option<String>,
}

struct Engine {
    child: Child,
    input: Option<ChildStdin>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Its cue to leave: input closed.
        self.input = None;
        let until = Instant::now() + LEAVE;
        while Instant::now() < until {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Relay {
    /// Starts the engine unless it runs, is being built or failed a moment
    /// ago.
    fn ensure(&mut self, host: &Handle) {
        if self
            .engine
            .as_mut()
            .is_some_and(|engine| matches!(engine.child.try_wait(), Ok(None)))
        {
            return;
        }
        if self.engine.take().is_some() {
            self.failed(host, "the media engine stopped".into());
        }
        if self.retry.is_some_and(|(at, _)| Instant::now() < at) {
            return;
        }
        if let Some((_, done)) = &self.building {
            if !done.load(Ordering::Acquire) {
                return;
            }
            let Some((thread, _)) = self.building.take() else {
                return;
            };
            match thread.join() {
                Ok(Ok(path)) => self.spawn(host, &path),
                Ok(Err(error)) => self.failed(host, error),
                Err(_) => self.failed(host, "building the media engine panicked".into()),
            }
            return;
        }
        match locate::find() {
            Ok(locate::Found::Ready(path)) => self.spawn(host, &path),
            Ok(locate::Found::Source(source)) => {
                host.publish_json(&json!({ "ready": false, "state": "building" }));
                let done = Arc::new(AtomicBool::new(false));
                let finished = done.clone();
                let thread = thread::spawn(move || {
                    let built = locate::build(&source);
                    finished.store(true, Ordering::Release);
                    built
                });
                self.building = Some((thread, done));
            },
            Err(error) => self.failed(host, error),
        }
    }

    fn spawn(&mut self, host: &Handle, path: &std::path::Path) {
        let mut command = Command::new(path);
        // A group of its own: stopping it reaches all it started.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let spawned = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => {
                return self.failed(host, format!("cannot start {}: {error}", path.display()));
            },
        };
        if let Some(output) = child.stdout.take() {
            let host = host.clone();
            thread::spawn(move || {
                lines::bounded_lines(output, MAX_LINE, |line| relay(&host, &line))
            });
        }
        if let Some(errors) = child.stderr.take() {
            thread::spawn(move || {
                lines::log_lines(errors, |line| tracing::info!(provider = "media", "{line}"))
            });
        }
        self.retry = None;
        let mut input = child.stdin.take();
        if let (Some(input), Some(line)) = (input.as_mut(), &self.document) {
            let _ = writeln!(input, "{line}").and_then(|()| input.flush());
        }
        self.engine = Some(Engine { input, child });
    }

    /// Says what went wrong as `app.media`, and waits before trying again.
    fn failed(&mut self, host: &Handle, error: String) {
        tracing::warn!(provider = "media", "{error}");
        host.publish_json(&json!({ "ready": false, "state": "failed", "error": error }));
        let wait = self
            .retry
            .map_or(QUICKEST, |(_, wait)| (wait * 2).min(SLOWEST));
        self.retry = Some((Instant::now() + wait, wait));
    }
}

/// One line of the engine's: its state, or a message to a mod.
fn relay(host: &Handle, line: &str) {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        tracing::warn!(provider = "media", "not JSON from the engine: {line}");
        return;
    };
    if let Some(state) = value.get("publish") {
        host.publish_json(state);
    } else if let Some(send) = value.get("send") {
        let to = send.get("to").and_then(Value::as_str).unwrap_or_default();
        match send.get("msg").map(from_json) {
            Some(Ok(msg)) if !to.is_empty() => host.send(to, msg),
            Some(Err(error)) => {
                tracing::warn!(provider = "media", "a reply too large to send: {error}")
            },
            _ => {},
        }
    }
}

impl Native for Relay {
    fn start(&mut self, host: &Handle) -> Result<(), String> {
        self.ensure(host);
        Ok(())
    }

    fn tick(&mut self, host: &Handle) {
        self.ensure(host);
    }

    fn receive(&mut self, host: &Handle, from: &str, message: Data) {
        let message = to_json(&message);
        let line = json!({ "from": from, "message": message }).to_string();
        if message.get("open").is_some() {
            self.document = Some(line.clone());
        }
        self.ensure(host);
        let Some(input) = self
            .engine
            .as_mut()
            .and_then(|engine| engine.input.as_mut())
        else {
            // Like any link that is down, the message is dropped rather
            // than played at some later moment.
            tracing::debug!(provider = "media", "no engine yet: a message dropped");
            return;
        };
        if writeln!(input, "{line}")
            .and_then(|()| input.flush())
            .is_err()
        {
            self.engine = None;
            self.failed(host, "the media engine stopped".into());
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, unsafe_code)]
mod tests;
