//! A terminal's program, whatever [`Backend`](crate::Backend) runs it, with
//! an emulator reading it.
//!
//! Three threads per session: one reads the pane's output, one runs the
//! emulator (it owns it: libghostty's types cannot change threads), and the
//! window's, which reads the latest [`Screen`] and writes keys straight to
//! the pane. The emulator thread drains every chunk waiting before it
//! publishes, so a burst of output costs one snapshot.
//!
//! A session not on screen ([`Session::set_shown`]) wakes the window only
//! for what the shell reports or its end, so a busy terminal in a hidden tab
//! does not redraw the window, and copies its screen at most every
//! [`HIDDEN_COPY`] while output keeps coming; showing it again asks for a
//! fresh copy at once.

use {
    crate::{Ansi, Engine, Opened, Pane, Screen, Signal, Size, signals::Scanner},
    std::{
        collections::VecDeque,
        path::PathBuf,
        sync::{
            Arc, Mutex, Weak,
            atomic::{AtomicBool, Ordering},
            mpsc::{self, Receiver, RecvTimeoutError, Sender},
        },
        thread,
        time::{Duration, Instant},
    },
};

/// Signals kept for the window between frames. A hidden window draws none,
/// so the oldest go first.
const MAX_SIGNALS: usize = 64;

/// How often a hidden session copies its screen while output keeps coming:
/// nobody reads it until it shows, and showing asks for a fresh one.
const HIDDEN_COPY: Duration = Duration::from_millis(250);

pub struct Session {
    engine: Engine,
    commands: Sender<Command>,
    pane: Arc<dyn Pane>,
    screen: Arc<Mutex<Screen>>,
    signals: Arc<Mutex<VecDeque<Signal>>>,
    size: Mutex<Size>,
    shown: Arc<AtomicBool>,
}

/// Asks a session's program which folder it is in; see [`Session::folder`].
#[derive(Clone)]
pub struct Folder(Weak<dyn Pane>);

impl Folder {
    /// The folder now, when the session still runs and its backend can
    /// tell. It may block briefly (a backend asks its server).
    pub fn get(&self) -> Option<PathBuf> {
        self.0.upgrade()?.cwd()
    }

    /// Whether both ask the same program.
    pub fn same(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.0, &other.0)
    }
}

/// What the emulator thread is asked to do.
enum Command {
    Output(Vec<u8>),
    Resize(Size),
    Scroll(i32),
    Palette(Option<Ansi>),
    Ended {
        exited: bool,
    },
    /// Shown again: copy the screen now.
    Refresh,
}

impl Session {
    /// Emulates `opened`, which is `size` now, on `engine`. `wake` is called,
    /// from another thread, whenever there is a new screen to paint.
    pub fn start(
        opened: Opened,
        engine: Engine,
        size: Size,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        if !engine.available() {
            return Err(format!(
                "this build has no `{}` terminal; enable the `{}` feature",
                engine.name(),
                engine.name()
            ));
        }
        let Opened { pane, output } = opened;
        let pane: Arc<dyn Pane> = Arc::from(pane);
        let (commands, received) = mpsc::channel();
        let screen = Arc::new(Mutex::new(Screen::default()));
        let signals = Arc::new(Mutex::new(VecDeque::new()));
        let shown = Arc::new(AtomicBool::new(true));

        let sender = commands.clone();
        let program = Arc::downgrade(&pane);
        thread::Builder::new()
            .name("terminal-read".into())
            .spawn(move || {
                for chunk in output {
                    if sender.send(Command::Output(chunk)).is_err() {
                        return;
                    }
                }
                let exited = program.upgrade().is_some_and(|pane| pane.exited());
                let _ = sender.send(Command::Ended { exited });
            })
            .map_err(|error| format!("cannot start a thread: {error}"))?;

        let emulate = Emulate {
            engine,
            size,
            received,
            // A backend that answers queries itself must not hear them twice.
            // Held weakly: the session alone keeps the pane, so dropping it
            // ends the program, its output, and so this thread too.
            answers: (!pane.answers_queries()).then(|| Arc::downgrade(&pane)),
            screen: screen.clone(),
            signals: signals.clone(),
            shown: shown.clone(),
            wake,
        };
        thread::Builder::new()
            .name(format!("terminal-{}", engine.name()))
            .spawn(move || emulate.run())
            .map_err(|error| format!("cannot start a thread: {error}"))?;

        Ok(Self {
            engine,
            commands,
            pane,
            screen,
            signals,
            size: Mutex::new(size),
            shown,
        })
    }

    /// Whether a window shows it (as it starts, it does). Hidden, new
    /// output still reaches its screen, read when it shows again, but
    /// only what the shell reports and its end wake the window.
    pub fn set_shown(&self, shown: bool) {
        if shown && !self.shown.swap(shown, Ordering::Relaxed) {
            let _ = self.commands.send(Command::Refresh);
        } else {
            self.shown.store(shown, Ordering::Relaxed);
        }
    }

    pub fn engine(&self) -> Engine {
        self.engine
    }

    /// The latest snapshot.
    pub fn screen(&self) -> Screen {
        self.screen
            .lock()
            .map(|screen| screen.clone())
            .unwrap_or_default()
    }

    /// Whether the shell has exited, without copying the screen.
    pub fn exited(&self) -> bool {
        self.screen.lock().is_ok_and(|screen| screen.exited)
    }

    /// What the shell reported since the last call, oldest first. A wake
    /// follows new ones, as it does a new screen.
    pub fn take_signals(&self) -> Vec<Signal> {
        self.signals
            .lock()
            .map(|mut signals| signals.drain(..).collect())
            .unwrap_or_default()
    }

    /// Where to ask which folder its program is in, from any thread. It
    /// holds the program weakly: once the session goes, it answers `None`.
    pub fn folder(&self) -> Folder {
        Folder(Arc::downgrade(&self.pane))
    }

    /// Sends what the user typed or pasted to the program.
    pub fn write(&self, bytes: &[u8]) {
        self.pane.write(bytes);
    }

    /// Types `bytes` once the shell is ready to read a line: input sent
    /// while it starts can be dropped, by tmux before it attaches or by the
    /// shell's own start-up. Ready is when its line editor turns on
    /// bracketed paste (zsh, fish, bash with readline 8.1 or later), else
    /// when it has drawn something and gone quiet for a moment. Gives up
    /// typing after a while, or once the shell exits.
    pub fn type_when_ready(&self, bytes: Vec<u8>) {
        const STEP: Duration = Duration::from_millis(50);
        const QUIET: Duration = Duration::from_millis(600);
        const SETTLE: Duration = Duration::from_millis(80);
        const GIVE_UP: Duration = Duration::from_secs(15);
        let (pane, screen) = (Arc::downgrade(&self.pane), self.screen.clone());
        let spawned = thread::Builder::new()
            .name("terminal-type".into())
            .spawn(move || {
                let started = Instant::now();
                let mut last: Option<(Option<(u16, u16)>, usize)> = None;
                let mut since = Instant::now();
                while started.elapsed() < GIVE_UP {
                    thread::sleep(STEP);
                    let Some(now) = screen.lock().ok().map(|screen| {
                        let drawn = screen.cells.iter().filter(|cell| cell.ch != ' ').count();
                        (
                            screen.exited || screen.disconnected,
                            screen.bracketed_paste,
                            screen.cursor,
                            drawn,
                        )
                    }) else {
                        return;
                    };
                    let (exited, editing, cursor, drawn) = now;
                    if exited {
                        return;
                    }
                    let seen = (cursor, drawn);
                    if last != Some(seen) {
                        last = Some(seen);
                        since = Instant::now();
                    }
                    if editing || (drawn > 0 && since.elapsed() >= QUIET) {
                        thread::sleep(SETTLE);
                        if let Some(pane) = pane.upgrade() {
                            pane.write(&bytes);
                        }
                        return;
                    }
                }
                tracing::warn!("the shell never became ready; nothing typed");
            });
        if let Err(error) = spawned {
            tracing::warn!("cannot start a thread to type in a terminal: {error}");
        }
    }

    /// Fits the program and the emulator to `size`, if it changed.
    /// Returns whether it did.
    pub fn resize(&self, size: Size) -> bool {
        let Ok(mut current) = self.size.lock() else {
            return false;
        };
        if *current == size || size.cols == 0 || size.rows == 0 {
            return false;
        }
        *current = size;
        self.pane.resize(size);
        let _ = self.commands.send(Command::Resize(size));
        true
    }

    /// Moves through the scrollback: negative goes up.
    pub fn scroll(&self, lines: i32) {
        let _ = self.commands.send(Command::Scroll(lines));
    }

    /// Paints the 16 named colors as the theme's, or xterm's when `None`.
    pub fn set_palette(&self, palette: Option<Ansi>) {
        let _ = self.commands.send(Command::Palette(palette));
    }
}

/// The emulator thread's state.
struct Emulate {
    engine: Engine,
    size: Size,
    received: Receiver<Command>,
    /// Where the emulator's answers to queries go, unless the backend
    /// answers them itself.
    answers: Option<Weak<dyn Pane>>,
    screen: Arc<Mutex<Screen>>,
    signals: Arc<Mutex<VecDeque<Signal>>>,
    shown: Arc<AtomicBool>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Emulate {
    fn run(self) {
        let Some(mut emulator) = self.engine.emulator(self.size) else {
            return;
        };
        let mut scanner = Scanner::default();
        let mut found = Vec::new();
        let mut exited = false;
        let mut disconnected = false;
        // When the screen was last copied, and whether output came since
        // that a hidden session left for later.
        let mut copied: Option<Instant> = None;
        let mut behind = false;
        loop {
            let first = if behind {
                let due = copied.map_or_else(Instant::now, |at| at + HIDDEN_COPY);
                match self
                    .received
                    .recv_timeout(due.saturating_duration_since(Instant::now()))
                {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                match self.received.recv() {
                    Ok(command) => Some(command),
                    Err(_) => return,
                }
            };
            let mut ended = false;
            let mut refresh = false;
            for command in first.into_iter().chain(self.received.try_iter()) {
                match command {
                    Command::Output(bytes) => {
                        scanner.feed(&bytes, &mut found);
                        emulator.feed(&bytes);
                    },
                    Command::Resize(size) => emulator.resize(size),
                    Command::Scroll(lines) => emulator.scroll(lines),
                    Command::Palette(palette) => emulator.set_palette(palette),
                    Command::Ended { exited: confirmed } => {
                        exited = confirmed;
                        disconnected = !confirmed;
                        ended = true;
                    },
                    Command::Refresh => refresh = true,
                }
            }
            let replies = emulator.replies();
            if !replies.is_empty()
                && let Some(pane) = self.answers.as_ref().and_then(Weak::upgrade)
            {
                pane.write(&replies);
            }
            let reported = !found.is_empty();
            self.keep(&mut found);
            let shown = self.shown.load(Ordering::Relaxed);
            let due = copied.is_none_or(|at| at.elapsed() >= HIDDEN_COPY);
            if !(shown || reported || ended || refresh || due) {
                behind = true;
                continue;
            }
            copied = Some(Instant::now());
            behind = false;
            let mut screen = emulator.screen();
            screen.exited = exited;
            screen.disconnected = disconnected;
            if let Ok(mut shared) = self.screen.lock() {
                *shared = screen;
            }
            if reported || ended || shown {
                (self.wake)();
            }
        }
    }

    /// Moves `found` to the window's queue. A title or folder replaces one
    /// still waiting right before it: a program can set them at any rate,
    /// and only the last one means anything.
    fn keep(&self, found: &mut Vec<Signal>) {
        let Ok(mut signals) = self.signals.lock() else {
            found.clear();
            return;
        };
        for signal in found.drain(..) {
            if matches!(
                (signals.back(), &signal),
                (Some(Signal::Title(_)), Signal::Title(_))
                    | (Some(Signal::Folder { .. }), Signal::Folder { .. })
            ) {
                signals.pop_back();
            }
            if signals.len() == MAX_SIGNALS {
                signals.pop_front();
            }
            signals.push_back(signal);
        }
    }
}
