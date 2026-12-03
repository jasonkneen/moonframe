//! The real engine, offline: it listens on loopback only, with DHT, local
//! discovery and port mapping off, so nothing leaves the machine.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use {
    moonframe_libtorrent::{Engine, Settings, available},
    std::{env, fs, thread, time::Duration},
};

fn settings(state: &std::path::Path) -> Settings {
    Settings {
        listen_interfaces: "127.0.0.1:0".to_owned(),
        outgoing_interfaces: String::new(),
        fingerprint: "-RT0100-".to_owned(),
        user_agent: "Riptide/test".to_owned(),
        dht: false,
        lsd: false,
        upnp: false,
        natpmp: false,
        download_limit: 0,
        upload_limit: 0,
        state_dir: state.display().to_string(),
        proxy_host: String::new(),
        proxy_port: 0,
    }
}

/// A one-file v1 torrent of `data`, bencoded by hand.
fn torrent(name: &str, data: &[u8], private: bool) -> Vec<u8> {
    use sha1_smol::Sha1;
    let piece = 16 * 1024;
    let mut pieces = Vec::new();
    for chunk in data.chunks(piece) {
        pieces.extend_from_slice(&Sha1::from(chunk).digest().bytes());
    }
    let mut info = Vec::new();
    info.extend_from_slice(
        format!(
            "d6:lengthi{}e4:name{}:{name}12:piece lengthi{piece}e6:pieces{}:",
            data.len(),
            name.len(),
            pieces.len()
        )
        .as_bytes(),
    );
    info.extend_from_slice(&pieces);
    if private {
        info.extend_from_slice(b"7:privatei1e");
    }
    info.extend_from_slice(b"e");
    let mut out = b"d8:announce35:http://127.0.0.1:9/announce/secret004:info".to_vec();
    out.extend_from_slice(&info);
    out.extend_from_slice(b"e");
    out
}

fn wait_for(engine: &mut Engine, mut done: impl FnMut(&Engine) -> bool) -> bool {
    for _ in 0..100 {
        engine.poll();
        if done(engine) {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn the_engine_adds_seeds_lists_and_resumes() {
    if !available() {
        eprintln!("no libtorrent in this build: skipped");
        return;
    }
    let root = env::temp_dir().join(format!("riptide-engine-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let data_dir = root.join("data");
    let state = root.join("state");
    fs::create_dir_all(&data_dir).unwrap();
    let content: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    fs::write(data_dir.join("sample.bin"), &content).unwrap();
    let bytes = torrent("sample.bin", &content, true);

    let mut engine = Engine::new(&settings(&state)).unwrap();
    assert!(Engine::version().starts_with('2'), "{}", Engine::version());
    let hash = engine
        .add_torrent(&bytes, &data_dir.display().to_string(), false, true, false)
        .unwrap();
    assert_eq!(hash.len(), 40);
    assert!(wait_for(&mut engine, |e| e
        .statuses()
        .iter()
        .any(|s| s.hash == hash && s.progress >= 1.0)));
    let status = engine
        .statuses()
        .into_iter()
        .find(|s| s.hash == hash)
        .unwrap();
    assert_eq!(status.name, "sample.bin");
    assert!(status.is_private);
    assert_eq!(status.total_size, 100_000);
    assert!(
        matches!(status.state, 4 | 5),
        "finished or seeding: {}",
        status.state
    );

    let files = engine.files(&hash);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].size, 100_000);
    let trackers = engine.trackers(&hash);
    assert_eq!(trackers.len(), 1);
    assert!(trackers[0].url.contains("127.0.0.1:9"));

    // A magnet, added stopped: no metadata, nothing to fetch it from.
    let magnet = "magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10&dn=Sintel";
    let sintel = engine
        .add_magnet(magnet, &data_dir.display().to_string(), true)
        .unwrap();
    assert_eq!(sintel, "08ada5a7a6183aae1e09d831df6748d566095a10");
    assert!(wait_for(&mut engine, |e| e
        .statuses()
        .iter()
        .any(|s| s.hash == sintel && s.paused)));
    assert!(engine.add_magnet("not a magnet", "/tmp", true).is_err());

    assert!(engine.pause(&hash));
    assert!(wait_for(&mut engine, |e| e
        .statuses()
        .iter()
        .any(|s| s.hash == hash && s.paused)));
    assert!(engine.set_file_priority(&hash, 0, 7));
    // A file it does not have, or a priority libtorrent does not know.
    assert!(!engine.set_file_priority(&hash, 1, 7));
    assert!(!engine.set_file_priority(&hash, -1, 7));
    assert!(!engine.set_file_priority(&hash, 0, 8));
    assert!(wait_for(&mut engine, |e| e
        .files(&hash)
        .first()
        .is_some_and(|f| f.priority == 7)));
    engine.save_changed();
    assert!(wait_for(&mut engine, |_| state
        .join(format!("{hash}.fastresume"))
        .exists()));
    #[allow(clippy::drop_non_drop)] // the stub build's engine holds nothing
    drop(engine);

    // Started again from its fast-resume data: both come back, as they were.
    let mut engine = Engine::new(&settings(&state)).unwrap();
    assert!(wait_for(&mut engine, |e| e.statuses().len() == 2));
    let back = engine
        .statuses()
        .into_iter()
        .find(|s| s.hash == hash)
        .unwrap();
    assert!(back.paused, "stopped torrents stay stopped");
    assert!(engine.remove(&hash, false));
    assert!(wait_for(&mut engine, |e| e.statuses().len() == 1));
    assert!(!state.join(format!("{hash}.fastresume")).exists());
    assert!(
        data_dir.join("sample.bin").exists(),
        "removing keeps the files"
    );
    let _ = fs::remove_dir_all(root);
}

/// A cross-seed: added stopped, its files checked, then stopped again
/// before anything downloads, whole when they match and short when not.
#[test]
fn a_cross_seed_is_checked_then_stopped() {
    if !available() {
        eprintln!("no libtorrent in this build: skipped");
        return;
    }
    let root = env::temp_dir().join(format!("riptide-cross-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let data_dir = root.join("data");
    fs::create_dir_all(&data_dir).unwrap();
    let content: Vec<u8> = (0..70_000u32).map(|i| (i % 241) as u8).collect();
    fs::write(data_dir.join("there.bin"), &content).unwrap();
    let mut engine = Engine::new(&settings(&root.join("state"))).unwrap();
    let folder = data_dir.display().to_string();

    let there = engine
        .add_torrent(
            &torrent("there.bin", &content, true),
            &folder,
            true,
            false,
            false,
        )
        .unwrap();
    let missing = engine
        .add_torrent(
            &torrent("missing.bin", &content, true),
            &folder,
            true,
            false,
            false,
        )
        .unwrap();
    assert!(engine.check_then_stop(&there));
    assert!(engine.check_then_stop(&missing));
    assert!(!engine.check_then_stop("0000000000000000000000000000000000000000"));
    let checked = |e: &Engine, hash: &str| {
        e.statuses()
            .into_iter()
            .find(|s| s.hash == hash)
            .filter(|s| s.paused && !matches!(s.state, 1 | 7))
    };
    assert!(wait_for(&mut engine, |e| checked(e, &there)
        .is_some_and(|s| s.progress >= 1.0)));
    let found = wait_for(&mut engine, |e| checked(e, &missing).is_some());
    assert!(
        found,
        "{:?}",
        engine.statuses().into_iter().find(|s| s.hash == missing)
    );
    let status = checked(&engine, &missing).unwrap();
    assert!(
        status.progress < 1.0 && status.total_done == 0,
        "{status:?}"
    );
    assert!(
        !data_dir.join("missing.bin").exists()
            || fs::metadata(data_dir.join("missing.bin")).unwrap().len() == 0
    );
    let _ = fs::remove_dir_all(&root);
}
