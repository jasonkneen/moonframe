//! How each provider stands, as the app reads it in `app.providers.<name>`:
//! starting, running, starting again after it ended (a process provider
//! with `restart = "on-failure"`, a socket provider's program gone), or
//! stopped until `app:restart` or a reload. One that stopped says why: its
//! program exited, it trapped (a Wasm trap, a native provider's panic or
//! error), or it failed to start (a build, a missing program).

use {
    crate::{Context, Event, Events},
    moonframe_core::Data,
    std::collections::BTreeMap,
};

/// The provider `name` did not start (its manifest, its thread), with
/// `problem`: stopped, having failed.
pub(crate) fn not_started(events: &Events, name: &str, problem: &str) {
    events(Event::State {
        provider: name.to_owned(),
        state: RunState {
            state: State::Stopped,
            why: Some(Why::Failed),
            reason: Some(problem.to_owned()),
        },
    });
}

/// Where a provider is in its run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    // keep-sorted start
    /// It ended, and starts again by itself after a wait.
    Restarting,
    Running,
    Starting,
    /// It ended, and stays gone until `app:restart` or a reload.
    Stopped,
    // keep-sorted end
}

/// Why it ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    // keep-sorted start
    /// Its program left, or its connection closed.
    Exited,
    /// It never ran: a build, a missing program, a bad manifest.
    Failed,
    /// It failed while running: a Wasm trap, a native provider's panic or
    /// error.
    Trapped,
    // keep-sorted end
}

/// How a provider stands, and when it ended, why and what it said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunState {
    pub state: State,
    pub why: Option<Why>,
    pub reason: Option<String>,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Restarting => "restarting",
            Self::Stopped => "stopped",
        }
    }
}

impl Why {
    pub fn name(self) -> &'static str {
        match self {
            Self::Exited => "exited",
            Self::Trapped => "trapped",
            Self::Failed => "failed",
        }
    }
}

impl RunState {
    pub(crate) fn plain(state: State) -> Self {
        Self {
            state,
            why: None,
            reason: None,
        }
    }

    /// As views read it: `{ state, why?, reason? }`.
    pub fn data(&self) -> Data {
        let mut fields = BTreeMap::from([("state".to_owned(), Data::from(self.state.name()))]);
        if let Some(why) = self.why {
            fields.insert("why".to_owned(), Data::from(why.name()));
        }
        if let Some(reason) = &self.reason {
            fields.insert("reason".to_owned(), Data::from(reason.as_str()));
        }
        Data::Map(fields)
    }
}

impl Context {
    fn tell(&self, state: RunState) {
        (self.events)(Event::State {
            provider: self.name.clone(),
            state,
        });
    }

    /// Its thread began: it builds, spawns or connects next. A new build
    /// of one whose last good build still serves stays `running`: a failed
    /// build leaves that one serving, and says nothing more.
    pub(crate) fn starting(&self) {
        if !self.has_fallback() {
            self.tell(RunState::plain(State::Starting));
        }
    }

    /// It cannot run in this build (a Wasm provider without the `wasm`
    /// feature): stopped, having failed, without the problem a mod's message
    /// to it raises.
    #[cfg_attr(feature = "wasm", allow(dead_code))]
    pub(crate) fn unavailable(&self, reason: &str) {
        self.tell(RunState {
            state: State::Stopped,
            why: Some(Why::Failed),
            reason: Some(reason.to_owned()),
        });
    }

    /// It is up: built and started, its program spawned, connected.
    pub(crate) fn running(&self) {
        self.tell(RunState::plain(State::Running));
    }

    /// Its connection closed, and it connects again by itself (a socket
    /// provider's program, which is not the app's to fail).
    #[cfg_attr(not(all(unix, feature = "socket")), allow(dead_code))]
    pub(crate) fn dropped(&self) {
        self.tell(RunState {
            state: State::Restarting,
            why: Some(Why::Exited),
            reason: None,
        });
    }

    /// It ended with `problem` (said as [`Context::fail`] says it), `why`,
    /// and starts again by itself when `again`. A new build that fails
    /// while the last good one goes on serving ends nothing.
    pub(crate) fn ended(&self, problem: impl Into<String>, why: Why, again: bool) {
        let problem = problem.into();
        let stale = self.has_fallback();
        self.fail(problem.clone());
        if !stale {
            self.tell(RunState {
                state: if again {
                    State::Restarting
                } else {
                    State::Stopped
                },
                why: Some(why),
                reason: Some(problem),
            });
        }
    }
}
