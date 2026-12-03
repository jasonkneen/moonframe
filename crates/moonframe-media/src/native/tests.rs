//! The relay with a real engine: ignored by `cargo test`, as CI has no
//! FFmpeg; `just test-media` runs it on the engine it built.

use {
    super::*,
    moonframe_providers::Event,
    std::sync::{Arc, Mutex, mpsc},
};

/// The engine `just media-engine` built, if it did.
fn built() -> Option<std::path::PathBuf> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("engine/target/release").join(crate::ENGINE);
    path.is_file().then_some(path)
}

#[test]
#[ignore = "needs the engine built (just media-engine)"]
fn the_relay_starts_the_engine_and_publishes_its_state() {
    let engine = built().expect("just media-engine first");
    // SAFETY: the only test that sets it, before the relay reads it.
    unsafe { std::env::set_var("MOONFRAME_MEDIA_ENGINE", &engine) };
    let (sender, events) = mpsc::channel();
    let sender = Arc::new(Mutex::new(sender));
    let host = Handle::new(
        "media",
        std::path::Path::new("."),
        Data::Nil,
        Arc::new(move |event| {
            let _ = sender.lock().map(|sender| sender.send(event));
        }),
    );
    let mut relay = Relay::default();
    relay.start(&host).unwrap();
    let document = json!({ "fps": 25, "width": 64, "height": 36, "tracks": [] });
    relay.receive(&host, "test", from_json(&json!({ "open": document })).unwrap());
    relay.receive(&host, "test", from_json(&json!({ "peaks": { "path": "/nowhere" } })).unwrap());
    let (mut opened, mut replied) = (false, false);
    let until = Instant::now() + Duration::from_secs(30);
    while !(opened && replied) && Instant::now() < until {
        match events.recv_timeout(Duration::from_millis(200)) {
            Ok(Event::Published { data, .. }) => {
                let state = to_json(&data);
                assert_ne!(state["state"], json!("failed"), "{state}");
                opened |= state["open"] == json!(true) && state["ring"].as_str().is_some();
            },
            Ok(Event::Sent { to, msg, .. }) => {
                assert_eq!(to, "test");
                assert_eq!(to_json(&msg)["peaks"]["pending"], json!(true));
                replied = true;
            },
            _ => {},
        }
    }
    assert!(opened && replied, "opened {opened}, replied {replied}");
    drop(relay);
}
