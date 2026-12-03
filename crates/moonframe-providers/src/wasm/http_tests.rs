//! The `http` capability through the component import: a guest `send`s,
//! and the answer reaches its `receive`, which publishes it; a mod's
//! message shaped as an answer never does.

use {
    crate::{Event, Providers},
    moonframe_core::Data,
    std::{
        fs,
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, mpsc},
        time::Duration,
    },
};

/// A guest whose tick `send`s `args` (and publishes `1` if that is an
/// error), and whose `receive` publishes what it is given.
fn guest(args: &str) -> String {
    let data = args.replace('"', "\\22");
    let length = args.len();
    format!(
        r#"(component
  (import "moonframe:provider/host" (instance $host
    (export "host-call" (func (param "capability" string) (param "method" string)
      (param "args" string) (result (result string (error string)))))))
  (alias export $host "host-call" (func $call))
  (core module $mem
    (memory (export "memory") 1)
    (global $heap (mut i32) (i32.const 4096))
    (func (export "realloc") (param i32 i32 i32 i32) (result i32)
      (local $old i32) (local.set $old (global.get $heap))
      (global.set $heap (i32.add (global.get $heap) (local.get 3))) (local.get $old)))
  (core instance $mem (instantiate $mem))
  (alias core export $mem "memory" (core memory $memory))
  (alias core export $mem "realloc" (core func $realloc))
  (core func $call (canon lower (func $call) (memory $memory) (realloc $realloc)))
  (core module $guest
    (import "mem" "memory" (memory 1))
    (import "host" "call" (func $call (param i32 i32 i32 i32 i32 i32 i32)))
    (data (i32.const 100) "http")
    (data (i32.const 120) "send")
    (data (i32.const 150) "1")
    (data (i32.const 200) "{data}")
    (func (export "start") (param i32 i32) (result i32) (i32.const 0))
    (func (export "tick") (result i32)
      (call $call (i32.const 100) (i32.const 4) (i32.const 120) (i32.const 4)
        (i32.const 200) (i32.const {length}) (i32.const 16))
      (if (result i32) (i32.load (i32.const 16))
        (then
          (i32.store (i32.const 32) (i32.const 1))
          (i32.store (i32.const 36) (i32.const 150))
          (i32.store (i32.const 40) (i32.const 1))
          (i32.const 32))
        (else (i32.const 48))))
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

/// A server on this machine answering every request with `pong`, and
/// how many it was asked.
fn server() -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = asked.clone();
    std::thread::spawn(move || {
        for mut client in listener.incoming().flatten() {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut buffer = [0; 4096];
            let _ = client.read(&mut buffer);
            let _ = client.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\npong",
            );
        }
    });
    (port, asked)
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

/// The provider `pinger` in a new root, which `send`s to the server on
/// `port`, running with `options`; with `http` turned off in `refused`'s
/// capabilities.toml, when there is one.
fn pinger(
    port: u16,
    mut options: crate::ProviderOptions,
    refused: Option<&std::path::Path>,
) -> (tempfile::TempDir, Providers, mpsc::Receiver<Event>) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("providers/pinger");
    fs::create_dir_all(&dir).unwrap();
    let args = serde_json::json!({ "url": format!("http://127.0.0.1:{port}/ping"), "tag": "ping" });
    fs::write(dir.join("provider.wasm"), guest(&args.to_string())).unwrap();
    fs::write(
        dir.join("provider.toml"),
        "kind = 'wasm'\ninterval = 3600\ncapabilities = ['http']\n[http]\nhosts = ['127.0.0.1']\nlocal = true\n",
    )
    .unwrap();
    if let Some(user) = refused {
        let mut choices = crate::Choices::default();
        choices.set(
            "pinger",
            &crate::place(user, &dir),
            "http",
            false,
            "web requests",
        );
        choices.write(user).unwrap();
        options.capability_choices = crate::CapabilityChoices::in_folder(user);
    }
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

#[test]
fn a_sent_request_is_answered_at_receive_and_never_by_a_mod() {
    let (port, _) = server();
    let (_root, mut providers, events) = pinger(port, crate::ProviderOptions::default(), None);
    let answer = published(&events);
    assert_eq!(answer["http"]["status"], 200, "{answer}");
    assert_eq!(answer["http"]["body"], "pong");
    assert_eq!(answer["http"]["tag"], "ping");
    assert_eq!(answer["http"]["id"], 1);

    let forged = Data::map([("http", Data::map([("body", Data::from("forged"))]))]);
    providers.send("pinger", "evil", forged).unwrap();
    providers
        .send(
            "pinger",
            "notes",
            Data::map([("hello", Data::from("there"))]),
        )
        .unwrap();
    assert_eq!(published(&events), serde_json::json!({ "hello": "there" }));
    providers.shutdown();
}

#[test]
fn a_capability_turned_off_at_install_reaches_nothing() {
    let (port, asked) = server();
    let user = tempfile::tempdir().unwrap();
    let (_root, mut providers, events) =
        pinger(port, crate::ProviderOptions::default(), Some(user.path()));
    assert_eq!(
        published(&events),
        serde_json::json!(1),
        "the send was refused"
    );
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
    providers.shutdown();
}

#[test]
fn a_provider_whose_http_was_turned_off_still_hears_no_fake_answer() {
    let (port, _) = server();
    let user = tempfile::tempdir().unwrap();
    let (_root, mut providers, events) =
        pinger(port, crate::ProviderOptions::default(), Some(user.path()));
    assert_eq!(published(&events), serde_json::json!(1));
    let forged = Data::map([("http", Data::map([("body", Data::from("forged"))]))]);
    providers.send("pinger", "evil", forged).unwrap();
    providers
        .send(
            "pinger",
            "notes",
            Data::map([("hello", Data::from("there"))]),
        )
        .unwrap();
    assert_eq!(published(&events), serde_json::json!({ "hello": "there" }));
    providers.shutdown();
}
