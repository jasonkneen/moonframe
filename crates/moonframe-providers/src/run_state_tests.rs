//! How a provider's run stands, as `app.providers.<name>` reads it: each
//! kind starting, running, and ending as it does.

use {
    crate::{Event, Providers, RunEnd, RunStage, RunState},
    moonframe_core::Data,
    std::{
        fs,
        path::Path,
        sync::{Arc, Mutex, mpsc},
        time::{Duration, Instant},
    },
};

const LONG: Duration = Duration::from_secs(10);

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Starts the providers of `root` and gives the states they tell, in
/// order, until `done` says so of the last one.
fn states(root: &Path, done: impl Fn(&RunState) -> bool) -> (Providers, Vec<RunState>) {
    let (sender, received) = mpsc::channel();
    let sender = Mutex::new(sender);
    let events: crate::Events = Arc::new(move |event| {
        if let Event::State { state, .. } = event {
            let _ = sender.lock().unwrap().send(state);
        }
    });
    let providers = Providers::start(root.into(), root.join("build"), events);
    let started = Instant::now();
    let mut told = Vec::new();
    while started.elapsed() < LONG {
        let Ok(state) = received.recv_timeout(LONG) else {
            break;
        };
        let finished = done(&state);
        told.push(state);
        if finished {
            break;
        }
    }
    (providers, told)
}

fn stages(told: &[RunState]) -> Vec<RunStage> {
    let mut stages: Vec<RunStage> = told.iter().map(|state| state.state).collect();
    stages.dedup();
    stages
}

#[cfg(unix)]
#[test]
fn a_process_that_exits_has_run_and_stopped() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "providers/acme/provider.toml",
        "kind = 'process'\ncommand = ['sh', '-c', 'exit 3']\nstart = 'always'\n",
    );
    let (_providers, told) = states(dir.path(), |state| state.state == RunStage::Stopped);
    assert_eq!(stages(&told), [
        RunStage::Starting,
        RunStage::Running,
        RunStage::Stopped
    ]);
    let stopped = told.last().unwrap();
    assert_eq!(stopped.why, Some(RunEnd::Exited));
    assert!(
        stopped
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("exited"))
    );
}

#[test]
fn a_program_that_is_not_there_failed_to_start() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "providers/acme/provider.toml",
        "kind = 'process'\ncommand = ['no-such-acme-program']\nstart = 'always'\n",
    );
    let (_providers, told) = states(dir.path(), |state| state.state == RunStage::Stopped);
    assert_eq!(stages(&told), [RunStage::Starting, RunStage::Stopped]);
    assert_eq!(told.last().unwrap().why, Some(RunEnd::Failed));
}

#[cfg(all(unix, feature = "restart"))]
#[test]
fn a_process_that_starts_again_says_so_then_runs() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "providers/acme/provider.toml",
        "kind = 'process'\ncommand = ['sh', 'flaky.sh']\nrestart = 'on-failure'\nstart = 'always'\n",
    );
    // Dies on its first run, stays up on its second.
    write(
        dir.path(),
        "providers/acme/flaky.sh",
        "if [ -e ran ]; then echo 2; cat >/dev/null; else touch ran; exit 3; fi\n",
    );
    let seen = Mutex::new(false);
    let (_providers, told) = states(dir.path(), |state| {
        let mut restarted = seen.lock().unwrap();
        let done = *restarted && state.state == RunStage::Running;
        *restarted |= state.state == RunStage::Restarting;
        done
    });
    assert_eq!(stages(&told), [
        RunStage::Starting,
        RunStage::Running,
        RunStage::Restarting,
        RunStage::Running
    ]);
    assert_eq!(told[2].why, Some(RunEnd::Exited));
}

#[test]
fn a_static_provider_runs_and_a_bad_manifest_never_starts() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "providers/acme/provider.toml",
        "kind = 'static'\nfile = 'data.json'\nstart = 'always'\n",
    );
    write(dir.path(), "providers/acme/data.json", "{ \"ok\": true }");
    let (_providers, told) = states(dir.path(), |state| state.state == RunStage::Running);
    assert_eq!(stages(&told), [RunStage::Starting, RunStage::Running]);

    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "providers/acme/provider.toml",
        "kind = 'nonsense'\nstart = 'always'\n",
    );
    let (_providers, told) = states(dir.path(), |state| state.state == RunStage::Stopped);
    assert_eq!(stages(&told), [RunStage::Stopped]);
    assert_eq!(told[0].why, Some(RunEnd::Failed));
}

#[test]
fn a_native_provider_that_panics_trapped() {
    struct Panics;
    impl crate::Native for Panics {
        fn start(&mut self, _: &crate::native::Handle) -> Result<(), String> {
            Ok(())
        }

        fn tick(&mut self, _: &crate::native::Handle) {
            panic!("acme gave out");
        }

        fn receive(&mut self, _: &crate::native::Handle, _: &str, _: Data) {}
    }
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "providers/acme/provider.toml",
        "kind = 'native'\ninterval = 0.1\nstart = 'always'\n",
    );
    let (sender, received) = mpsc::channel();
    let sender = Mutex::new(sender);
    let events: crate::Events = Arc::new(move |event| {
        if let Event::State { state, .. } = event {
            let _ = sender.lock().unwrap().send(state);
        }
    });
    let mut natives = crate::Natives::new();
    natives.insert(
        "acme".to_owned(),
        Arc::new(|| Box::new(Panics) as Box<dyn crate::Native>),
    );
    let _providers =
        Providers::start_with(dir.path().into(), dir.path().join("build"), events, natives);
    let mut told = Vec::new();
    while let Ok(state) = received.recv_timeout(LONG) {
        let stopped = state.state == RunStage::Stopped;
        told.push(state);
        if stopped {
            break;
        }
    }
    assert_eq!(stages(&told), [
        RunStage::Starting,
        RunStage::Running,
        RunStage::Stopped
    ]);
    let stopped = told.last().unwrap();
    assert_eq!(stopped.why, Some(RunEnd::Trapped));
    assert!(
        stopped
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("acme gave out"))
    );
}

#[test]
fn views_read_its_state_why_and_reason() {
    let stopped = RunState {
        state: RunStage::Stopped,
        why: Some(RunEnd::Trapped),
        reason: Some("wasm trap: unreachable".into()),
    };
    let Data::Map(fields) = stopped.data() else {
        panic!("a map")
    };
    assert_eq!(fields.get("state"), Some(&Data::from("stopped")));
    assert_eq!(fields.get("why"), Some(&Data::from("trapped")));
    assert_eq!(
        fields.get("reason"),
        Some(&Data::from("wasm trap: unreachable"))
    );
    let Data::Map(running) = RunState::plain(RunStage::Running).data() else {
        panic!("a map")
    };
    assert_eq!(running.len(), 1);
}

#[test]
fn a_folder_found_is_discovered_until_it_goes_though_it_never_ran() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "providers/acme/provider.toml",
        "kind = 'nonsense'\nstart = 'always'\n",
    );
    let (mut providers, _) = states(dir.path(), |state| state.state == RunStage::Stopped);
    assert_eq!(providers.discovered().collect::<Vec<_>>(), ["acme"]);
    assert_eq!(providers.names().count(), 0);
    fs::remove_dir_all(dir.path().join("providers/acme")).unwrap();
    providers.reload();
    assert_eq!(providers.discovered().count(), 0);
}

#[cfg(not(feature = "wasm"))]
#[test]
fn without_the_feature_a_wasm_provider_says_it_cannot_run() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "providers/acme/provider.toml",
        "kind = 'wasm'\nstart = 'always'\n",
    );
    write(dir.path(), "providers/acme/provider.wasm", "not built here");
    let (_providers, told) = states(dir.path(), |state| state.state == RunStage::Stopped);
    assert_eq!(stages(&told), [RunStage::Starting, RunStage::Stopped]);
    let stopped = told.last().unwrap();
    assert_eq!(stopped.why, Some(RunEnd::Failed));
    assert!(
        stopped
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("`wasm` feature"))
    );
}
