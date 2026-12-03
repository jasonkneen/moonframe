//! Riptide's own engine through the provider, as the app drives it. The
//! session listens on loopback only, with DHT, local discovery and port
//! mapping off, so nothing leaves the machine.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use {
    crate::{
        Provider, actions,
        creator::{Job, Request},
        native::Native,
        qbit::Client,
    },
    serde_json::{Value, json},
    std::{env, fs, path::Path, thread, time::Duration},
};

fn loopback() -> &'static str {
    if cfg!(target_os = "macos") {
        "lo0"
    } else {
        "lo"
    }
}

fn start(folder: &Path) -> Provider {
    let mut provider = Provider {
        client: Some(Client::Native(Box::new(Native::start(folder).unwrap()))),
        ..Provider::default()
    };
    provider.refresh();
    assert!(provider.connected, "{:?}", provider.error);
    provider
}

fn settle(provider: &mut Provider) -> Value {
    thread::sleep(Duration::from_millis(400));
    provider.refresh();
    provider.published()
}

/// Wait (up to 10 s, as libtorrent works on its own threads) until
/// `hash`'s row shows `status`; return what was published then.
fn wait_status(provider: &mut Provider, hash: &str, status: &str) -> Value {
    let mut value = Value::Null;
    for _ in 0..50 {
        value = settle(provider);
        let row = value["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["id"] == hash);
        if row.is_some_and(|r| r["status"] == status) {
            return value;
        }
        thread::sleep(Duration::from_millis(200));
    }
    panic!("{hash} never showed {status}: {}", value["rows"]);
}

#[test]
fn the_native_engine_runs_the_app() {
    if !moonframe_libtorrent::available() {
        eprintln!("no libtorrent in this build: skipped");
        return;
    }
    let root = env::temp_dir().join(format!("riptide-native-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let state = root.join("state");
    let content = root.join("content");
    fs::create_dir_all(&state).unwrap();
    fs::create_dir_all(&content).unwrap();
    fs::write(
        state.join("native.json"),
        json!({ "interface": loopback(), "listen_port": 0, "dht": false, "upnp": false, "lsd": false, "save_path": content.display().to_string() })
            .to_string(),
    )
    .unwrap();

    // A private torrent of a file already here, as the creator makes it.
    let file = content.join("Prelinger sample.mkv");
    fs::write(&file, vec![7u8; 300_000]).unwrap();
    let output = root.join("sample.torrent");
    let job = Job::start(Request {
        source: file,
        output: output.clone(),
        trackers: "http://127.0.0.1:9/announce/0123456789abcdef0123456789abcdef".to_owned(),
        private: true,
        tag: "ARCHIVO".to_owned(),
        ..Request::default()
    });
    for _ in 0..200 {
        if job.progress().finished {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let hash = job.progress().hash.unwrap();

    let mut provider = start(&state);
    assert_eq!(provider.published()["engine"]["kind"], "native");
    assert!(
        provider.version.contains("libtorrent 2"),
        "{}",
        provider.version
    );
    provider.act(&actions::Action::Add(actions::Add {
        files: vec![output.display().to_string()],
        category: "Archive".to_owned(),
        tags: vec!["keep".to_owned()],
        save_path: content.display().to_string(),
        skip_check: true,
        ..actions::Add::default()
    }));
    assert_eq!(
        provider.notices.last().unwrap().level,
        "success",
        "{}",
        provider.notices.last().unwrap().body
    );
    let value = wait_status(&mut provider, &hash, "Seeding");
    let row = value["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == hash.as_str())
        .cloned()
        .unwrap();
    assert_eq!(row["private"], true);
    assert_eq!(row["category"], "Archive");
    assert_eq!(row["tags"], json!(["keep"]));

    let run = |provider: &mut Provider, message: Value| {
        provider.act(&actions::parse(&message, Some(hash.as_str())).unwrap());
        assert_eq!(
            provider.notices.last().unwrap().level,
            "success",
            "{message}: {}",
            provider.notices.last().unwrap().body
        );
        settle(provider)
    };
    let status = |value: &Value| value["rows"][0]["status"].as_str().unwrap().to_owned();
    assert_eq!(
        status(&run(&mut provider, json!({ "stop": true }))),
        "Stopped"
    );
    assert_eq!(
        status(&run(&mut provider, json!({ "start": true }))),
        "Seeding"
    );
    run(
        &mut provider,
        json!({ "tags": { "add": "cross-seed", "remove": "keep" } }),
    );

    provider.receive_json(&json!({ "select": hash, "tab": "trackers" }));
    provider.fetched = None;
    let value = settle(&mut provider);
    let trackers = value["selected"]["trackers"].as_array().unwrap();
    assert_eq!(
        trackers[0]["message"], "This torrent is private",
        "DHT is off for it"
    );
    let tracker = trackers
        .iter()
        .find(|t| t["url"].as_str().unwrap().starts_with("http"))
        .unwrap();
    assert_eq!(tracker["url"], "http://127.0.0.1:9/announce/••••••");
    provider.receive_json(&json!({ "tab": "files" }));
    provider.fetched = None;
    let value = settle(&mut provider);
    assert_eq!(value["selected"]["files"].as_array().unwrap().len(), 1);
    run(
        &mut provider,
        json!({ "file_priority": { "id": 0, "priority": 6 } }),
    );

    // The VPN guard's view: the interfaces qBittorrent would list, and the
    // binding it sets, answered by the native engine.
    let client = provider.client.as_mut().unwrap();
    let interfaces = client.get_json("app/networkInterfaceList").unwrap();
    assert!(
        interfaces
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["name"] == loopback())
    );
    client
        .post_form("app/setPreferences", &[(
            "json",
            &json!({ "current_network_interface": loopback(), "upnp": false }).to_string(),
        )])
        .unwrap();
    assert_eq!(
        client.get_json("app/preferences").unwrap()["current_network_interface"],
        loopback()
    );
    drop(provider);

    // Started again: the torrent, its category and tags come back.
    let mut provider = start(&state);
    let value = settle(&mut provider);
    let row = value["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == hash.as_str())
        .cloned()
        .expect("resumed");
    assert_eq!(row["category"], "Archive");
    assert_eq!(row["tags"], json!(["cross-seed"]));
    run(&mut provider, json!({ "remove": { "files": false } }));
    assert!(settle(&mut provider)["rows"].as_array().unwrap().is_empty());
    assert!(content.join("Prelinger sample.mkv").exists());
    let _ = fs::remove_dir_all(root);
}

/// Every torrent of a real qBittorrent (`RIPTIDE_QBITTORRENT_*`) moved into
/// a native engine on loopback, with categories, tags and save paths; it
/// leaves qBittorrent running them (no `stop`).
#[test]
#[ignore = "needs a running qBittorrent"]
fn live_move_from_qbittorrent() {
    let _live = crate::tests::LIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = env::temp_dir().join(format!("riptide-move-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("native.json"),
        json!({ "interface": loopback(), "listen_port": 0, "dht": false, "upnp": false, "lsd": false }).to_string(),
    )
    .unwrap();
    let mut provider = start(&root);
    provider.receive_tool(&json!({ "import_qbittorrent": { "stop": false } }));
    let (level, body) = {
        let notice = provider.notices.last().unwrap();
        (notice.level, notice.body.clone())
    };
    assert_eq!(level, "success", "{body}");
    let value = settle(&mut provider);
    let mut remote = crate::qbit::Remote::new(crate::account(&Value::Null));
    remote.login().unwrap();
    let theirs = remote.get_json("torrents/info").unwrap();
    let with_metadata: Vec<&Value> = theirs
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["has_metadata"] != false)
        .collect();
    assert!(
        body.starts_with(&format!("{} moved", with_metadata.len())),
        "{body}"
    );
    for torrent in with_metadata {
        let row = value["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == torrent["hash"])
            .expect("moved");
        assert_eq!(row["category"], torrent["category"]);
    }
    // Again: nothing moves twice.
    provider.receive_tool(&json!({ "import_qbittorrent": { "stop": false } }));
    assert!(provider.notices.last().unwrap().body.starts_with("0 moved"));
    drop(provider);
    let _ = fs::remove_dir_all(root);
}

/// The Web API the native engine serves for Sonarr, Radarr and the like,
/// spoken to by Riptide's own qBittorrent client: the same requests, the
/// same answers. A wrong password is refused.
#[test]
fn the_native_engine_serves_qbittorrents_web_api() {
    if !moonframe_libtorrent::available() {
        return;
    }
    let root = env::temp_dir().join(format!("riptide-webapi-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("content")).unwrap();
    fs::write(
        root.join("native.json"),
        json!({ "interface": loopback(), "listen_port": 0, "dht": false, "upnp": false, "lsd": false,
                "save_path": root.join("content").display().to_string(), "categories": { "tv-sonarr": "" } })
            .to_string(),
    )
    .unwrap();
    let mut provider = start(&root);
    let server = crate::webapi::serve(0).unwrap();
    let port = server.port;
    provider.web_api = Some((server, crate::webapi::Gate {
        password: "secret".to_owned(),
        port,
        sessions: Vec::new(),
    }));

    // A tiny torrent to add, as Sonarr uploads one.
    fs::write(root.join("content").join("episode.mkv"), vec![3u8; 50_000]).unwrap();
    let job = Job::start(Request {
        source: root.join("content").join("episode.mkv"),
        output: root.join("episode.torrent"),
        trackers: "http://127.0.0.1:9/announce".to_owned(),
        ..Request::default()
    });
    while !job.progress().finished {
        thread::sleep(Duration::from_millis(10));
    }
    let bytes = fs::read(root.join("episode.torrent")).unwrap();
    let hash = job.progress().hash.unwrap();

    let url = format!("http://127.0.0.1:{port}");
    let arr = thread::spawn(move || {
        let account = |password: &str| crate::qbit::Account {
            url: url.clone(),
            username: "admin".to_owned(),
            password: password.to_owned(),
        };
        let mut wrong = crate::qbit::Remote::new(account("guess"));
        assert!(wrong.login().is_err(), "a wrong password is refused");
        let mut sonarr = crate::qbit::Remote::new(account("secret"));
        sonarr.login().unwrap();
        assert_eq!(sonarr.get_text("app/webapiVersion").unwrap(), "2.11.0");
        assert!(
            sonarr
                .get_text("app/version")
                .unwrap()
                .contains("libtorrent")
        );
        sonarr
            .post_multipart(
                "torrents/add",
                &[("category", "tv-sonarr"), ("skip_checking", "true")],
                &[("torrents", "episode.torrent", bytes.as_slice())],
            )
            .unwrap();
        let listed = sonarr.get_json("torrents/info?category=tv-sonarr").unwrap();
        let row = listed
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["hash"] == hash.as_str())
            .cloned()
            .expect("listed");
        assert_eq!(row["category"], "tv-sonarr");
        assert!(
            sonarr
                .get_json("torrents/categories")
                .unwrap()
                .get("tv-sonarr")
                .is_some()
        );
        assert!(
            sonarr
                .get_json(&format!("torrents/properties?hash={hash}"))
                .unwrap()["save_path"]
                .is_string()
        );
        // Network settings are Riptide's (the VPN guard's), not the API's.
        assert!(
            sonarr
                .post_form("app/setPreferences", &[(
                    "json",
                    r#"{"current_network_interface":""}"#
                )])
                .is_err()
        );
        // A page in a browser reaching the port by another name (DNS
        // rebinding), or from another site, is refused.
        let raw = |headers: &str| {
            use std::io::{Read, Write};
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(stream, "GET /api/v2/app/version HTTP/1.1\r\n{headers}\r\n").unwrap();
            let mut answer = String::new();
            let _ = stream.read_to_string(&mut answer);
            answer
        };
        assert!(raw("Host: evil.example:80\r\n").starts_with("HTTP/1.1 403"));
        assert!(
            raw(&format!(
                "Host: 127.0.0.1:{port}\r\nOrigin: http://evil.example\r\n"
            ))
            .starts_with("HTTP/1.1 403")
        );
        sonarr
            .post_form("torrents/delete", &[
                ("hashes", &hash),
                ("deleteFiles", "false"),
            ])
            .unwrap();
        assert!(
            sonarr
                .get_json("torrents/info")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["hash"] != hash.as_str())
        );
    });
    while !arr.is_finished() {
        provider.answer_api();
        thread::sleep(Duration::from_millis(20));
    }
    arr.join().unwrap();
    drop(provider);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_category_stays_under_the_default_folder() {
    use crate::native::category_name_ok;
    for good in ["tv", "tv/hd", "Linux ISOs", "a.b"] {
        assert!(category_name_ok(good), "{good}");
    }
    for bad in [
        "",
        "/etc",
        "../up",
        "tv/../../x",
        "tv//hd",
        ".",
        "C:\\x",
        "a\\b",
        "tv/",
    ] {
        assert!(!category_name_ok(bad), "{bad}");
    }
}
