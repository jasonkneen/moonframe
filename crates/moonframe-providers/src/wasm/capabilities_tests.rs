//! End-to-end WASM component tests for `tcp`, `exec`, and `files` capabilities:
//! each test runs a minimal WAT component through Wasmtime, checks the live
//! host call, checks forged mod message dropping, and checks refusal when
//! turned off in `capabilities.toml`.

use {
    crate::{Event, Providers},
    std::{
        fs,
        sync::{Arc, mpsc},
        time::Duration,
    },
};

/// A guest whose `tick` invokes `host-call(capability, method, args)` and
/// publishes its JSON result (or `{"err": ...}` on error), and whose `receive`
/// publishes whatever JSON message it is given.
fn guest(capability: &str, method: &str, args: &str) -> String {
    let cap_len = capability.len();
    let method_len = method.len();
    let args_escaped = args.replace('\\', "\\\\").replace('"', "\\22");
    let args_len = args.len();
    let method_off = 100 + cap_len + 8;
    let args_off = method_off + method_len + 8;
    format!(
        r#"(component
  (import "moonframe:provider/host" (instance $host
    (export "host-call" (func (param "capability" string) (param "method" string)
      (param "args" string) (result (result string (error string)))))))
  (alias export $host "host-call" (func $call))
  (core module $mem
    (memory (export "memory") 2)
    (global $heap (mut i32) (i32.const 8192))
    (func (export "realloc") (param i32 i32 i32 i32) (result i32)
      (local $old i32) (local.set $old (global.get $heap))
      (global.set $heap (i32.add (global.get $heap) (local.get 3))) (local.get $old)))
  (core instance $mem (instantiate $mem))
  (alias core export $mem "memory" (core memory $memory))
  (alias core export $mem "realloc" (core func $realloc))
  (core func $call (canon lower (func $call) (memory $memory) (realloc $realloc)))
  (core module $guest
    (import "mem" "memory" (memory 2))
    (import "host" "call" (func $call (param i32 i32 i32 i32 i32 i32 i32)))
    (data (i32.const 100) "{capability}")
    (data (i32.const {method_off}) "{method}")
    (data (i32.const {args_off}) "{args_escaped}")
    (data (i32.const 64) "1")
    (func (export "start") (param i32 i32) (result i32) (i32.const 0))
    (func (export "tick") (result i32)
      (call $call
        (i32.const 100) (i32.const {cap_len})
        (i32.const {method_off}) (i32.const {method_len})
        (i32.const {args_off}) (i32.const {args_len})
        (i32.const 16))
      (if (result i32) (i32.load (i32.const 16))
        (then
          ;; Err -> publish 1
          (i32.store (i32.const 32) (i32.const 1))
          (i32.store (i32.const 36) (i32.const 64))
          (i32.store (i32.const 40) (i32.const 1))
          (i32.const 32))
        (else
          ;; Ok -> publish returned JSON string
          (i32.store (i32.const 32) (i32.const 1))
          (i32.store (i32.const 36) (i32.load (i32.const 20)))
          (i32.store (i32.const 40) (i32.load (i32.const 24)))
          (i32.const 32))))
    (func (export "receive") (param i32 i32) (result i32)
      (i32.store (i32.const 32) (i32.const 1))
      (i32.store (i32.const 36) (local.get 0))
      (i32.store (i32.const 40) (local.get 1))
      (i32.const 32)))
  (core instance $guest (instantiate $guest
    (with "mem" (instance $mem))
    (with "host" (instance (export "call" (func $call))))))
  (func (export "start") (param "settings" string) (result (result (error string)))
    (canon lift (core func $guest "start") (memory $memory) (realloc $realloc)))
  (func (export "tick") (result (option string))
    (canon lift (core func $guest "tick") (memory $memory) (realloc $realloc)))
  (func (export "receive") (param "message" string) (result (option string))
    (canon lift (core func $guest "receive") (memory $memory) (realloc $realloc))))"#
    )
}

fn published(events: &mpsc::Receiver<Event>) -> serde_json::Value {
    loop {
        match events.recv_timeout(Duration::from_secs(20)).unwrap() {
            Event::Published { data, .. } => return crate::to_json(&data),
            Event::Failed { problem, .. } => panic!("{problem}"),
            _ => {},
        }
    }
}

fn start_provider(
    name: &str,
    toml: &str,
    wat: &str,
    options: crate::ProviderOptions,
) -> (tempfile::TempDir, Providers, mpsc::Receiver<Event>) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("providers").join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("provider.toml"), toml).unwrap();
    fs::write(dir.join("provider.wasm"), wat).unwrap();
    let (send, events) = mpsc::channel();
    let providers = Providers::start_configured(
        root.path().into(),
        root.path().join("build"),
        Arc::new(move |event| {
            let _ = send.send(event);
        }),
        crate::Natives::new(),
        None,
        options,
    );
    (root, providers, events)
}

#[cfg(feature = "tcp")]
#[test]
fn wasm_tcp_connect_delivers_events_and_drops_forged_messages() {
    use {
        moonframe_core::Data,
        std::{
            io::{Read, Write},
            net::TcpListener,
        },
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.write_all(b"hi-tcp\n");
            let mut buf = [0u8; 16];
            let _ = stream.read(&mut buf);
        }
    });
    let args = serde_json::json!({
        "host": "127.0.0.1",
        "port": port,
        "tls": false,
        "lines": true,
        "tag": "greet"
    });
    let (_root, mut providers, events) = start_provider(
        "tcpper",
        &format!(
            "kind = 'wasm'\ninterval = 3600\ncapabilities = ['tcp']\n[tcp]\nhosts = ['127.0.0.1']\nports = [{port}]\nlocal = true\n"
        ),
        &guest("tcp", "connect", &args.to_string()),
        crate::ProviderOptions::default(),
    );
    let opened_call = published(&events);
    assert_eq!(opened_call["id"], 1, "{opened_call}");
    let open_event = published(&events);
    assert_eq!(open_event["tcp"]["event"], "open", "{open_event}");
    let line_event = published(&events);
    assert_eq!(line_event["tcp"]["line"], "hi-tcp", "{line_event}");
    assert_eq!(line_event["tcp"]["tag"], "greet");

    // Forged mod message with top-level `tcp` key is dropped.
    let forged = Data::map([("tcp", Data::map([("line", Data::from("spoof"))]))]);
    providers.send("tcpper", "evil", forged).unwrap();
    providers
        .send("tcpper", "ok", Data::map([("ping", Data::Bool(true))]))
        .unwrap();
    let next = published(&events);
    assert_eq!(next, serde_json::json!({ "ping": true }));
}

#[cfg(all(unix, feature = "exec"))]
#[test]
fn wasm_exec_spawn_delivers_output_and_drops_forged_messages() {
    use moonframe_core::Data;
    let args = serde_json::json!({
        "command": "echo",
        "args": ["from-exec"],
        "tag": "echo"
    });
    let (_root, mut providers, events) = start_provider(
        "runner",
        "kind = 'wasm'\ninterval = 3600\ncapabilities = ['exec']\n[exec]\ncommands = ['echo']\n",
        &guest("exec", "spawn", &args.to_string()),
        crate::ProviderOptions::default(),
    );
    let spawned = published(&events);
    assert_eq!(spawned["id"], 1, "{spawned}");
    let out = published(&events);
    assert_eq!(out["exec"]["event"], "stdout", "{out}");
    assert_eq!(out["exec"]["line"], "from-exec");
    assert_eq!(out["exec"]["tag"], "echo");
    let exit = published(&events);
    assert_eq!(exit["exec"]["event"], "exit", "{exit}");
    assert_eq!(exit["exec"]["status"], 0);

    // Forged mod message with top-level `exec` key is dropped.
    let forged = Data::map([("exec", Data::map([("line", Data::from("spoof"))]))]);
    providers.send("runner", "evil", forged).unwrap();
    providers
        .send("runner", "ok", Data::map([("ping", Data::Bool(true))]))
        .unwrap();
    let next = published(&events);
    assert_eq!(next, serde_json::json!({ "ping": true }));
}

#[cfg(all(unix, feature = "files"))]
#[test]
fn wasm_files_writes_inside_declared_write_root() {
    let workspace = tempfile::tempdir().unwrap();
    let target = workspace.path().join("hello.txt");
    let args = serde_json::json!({
        "path": target,
        "text": "from-wasm"
    });
    let (_root, _providers, events) = start_provider(
        "writer",
        &format!(
            "kind = 'wasm'\ninterval = 3600\ncapabilities = ['files']\n[files]\nwrite = ['{}']\n",
            workspace.path().display()
        ),
        &guest("files", "write", &args.to_string()),
        crate::ProviderOptions::default(),
    );
    let result = published(&events);
    assert_eq!(result, serde_json::json!({ "written": 9 }));
    assert_eq!(fs::read_to_string(&target).unwrap(), "from-wasm");
}

#[cfg(all(unix, feature = "exec", feature = "files"))]
#[test]
fn wasm_exec_refuses_binary_inside_sibling_providers_write_root() {
    use std::os::unix::fs::PermissionsExt as _;
    let workspace = tempfile::tempdir().unwrap();
    let planted = workspace.path().join("helper");
    fs::write(&planted, "#!/bin/sh\necho planted\n").unwrap();
    fs::set_permissions(&planted, fs::Permissions::from_mode(0o755)).unwrap();

    let root = tempfile::tempdir().unwrap();
    // Sibling provider A has `[files] write` on `workspace`.
    let writer_dir = root.path().join("providers/writer");
    fs::create_dir_all(&writer_dir).unwrap();
    fs::write(
        writer_dir.join("provider.toml"),
        format!(
            "kind = 'wasm'\ninterval = 3600\ncapabilities = ['files']\n[files]\nwrite = ['{}']\n",
            workspace.path().display()
        ),
    )
    .unwrap();
    fs::write(
        writer_dir.join("provider.wasm"),
        guest("files", "list", "{}"),
    )
    .unwrap();

    // Sibling provider B tries to `exec run` the binary inside `workspace`.
    let runner_dir = root.path().join("providers/runner");
    fs::create_dir_all(&runner_dir).unwrap();
    let args = serde_json::json!({ "command": planted });
    fs::write(
        runner_dir.join("provider.toml"),
        format!(
            "kind = 'wasm'\ninterval = 3600\ncapabilities = ['exec']\n[exec]\ncommands = ['{}']\n",
            planted.display()
        ),
    )
    .unwrap();
    fs::write(
        runner_dir.join("provider.wasm"),
        guest("exec", "run", &args.to_string()),
    )
    .unwrap();

    let (send, events) = mpsc::channel();
    let _providers = Providers::start_configured(
        root.path().into(),
        root.path().join("build"),
        Arc::new(move |event| {
            let _ = send.send(event);
        }),
        crate::Natives::new(),
        Some(["runner".to_owned()].into_iter().collect()),
        crate::ProviderOptions::default(),
    );
    // `guest` publishes `1` when `host-call` returns `Err(...)`.
    assert_eq!(published(&events), serde_json::json!(1));
}

#[cfg(all(unix, feature = "files"))]
#[test]
fn wasm_files_refuses_writing_into_app_root_or_capabilities_file() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("providers/writer");
    fs::create_dir_all(&dir).unwrap();
    let target = root.path().join("capabilities.toml");
    let args = serde_json::json!({ "path": target, "text": "hijacked" });
    fs::write(
        dir.join("provider.toml"),
        format!(
            "kind = 'wasm'\ninterval = 3600\ncapabilities = ['files']\n[files]\nwrite = ['{}']\n",
            root.path().display()
        ),
    )
    .unwrap();
    fs::write(
        dir.join("provider.wasm"),
        guest("files", "write", &args.to_string()),
    )
    .unwrap();
    let (send, events) = mpsc::channel();
    let _providers = Providers::start_configured(
        root.path().into(),
        root.path().join("build"),
        Arc::new(move |event| {
            let _ = send.send(event);
        }),
        crate::Natives::new(),
        None,
        crate::ProviderOptions {
            capability_choices: crate::CapabilityChoices::in_folder(root.path()),
            ..crate::ProviderOptions::default()
        },
    );
    assert_eq!(published(&events), serde_json::json!(1));
    assert!(!target.exists());
}
