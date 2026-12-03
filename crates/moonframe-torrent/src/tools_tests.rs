#![allow(clippy::unwrap_used, clippy::expect_used)]

use {
    crate::{
        creator::{self, Request, piece_length, tiers},
        metainfo::{self, Bencode, decode},
    },
    std::{env, fs, thread, time::Duration},
};

fn folder(name: &str) -> std::path::PathBuf {
    let folder = env::temp_dir().join(format!("riptide-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

fn wait(job: &creator::Job) -> creator::Progress {
    for _ in 0..500 {
        let progress = job.progress();
        if progress.finished {
            return progress;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("the creator did not finish");
}

#[test]
fn bencode_reads_and_writes_the_same_bytes() {
    let bytes =
        b"d8:announce9:udp://x/a4:infod6:lengthi3e4:name1:a12:piece lengthi16384e6:pieces0:ee";
    let (value, span) = decode(bytes).unwrap();
    let mut again = Vec::new();
    value.encode(&mut again);
    assert_eq!(again, bytes);
    let (start, end) = span.unwrap();
    assert_eq!(
        &bytes[start..end],
        b"d6:lengthi3e4:name1:a12:piece lengthi16384e6:pieces0:e"
    );
    assert!(decode(b"d3:abc").is_err(), "cut short");
    assert!(decode(b"i1ei2e").is_err(), "bytes after the end");
    assert!(decode(&[b'l'; 200]).is_err(), "nested too deep");
}

/// The same files and settings give the same info hash as an independent
/// implementation (Python's hashlib over its own bencode) gave.
#[test]
fn a_created_private_torrent_matches_an_independent_one() {
    let folder = folder("create");
    let file = folder.join("Prelinger Archives 1950s sample.mkv");
    let line = b"riptide private sample\n";
    let data: Vec<u8> = line.iter().copied().cycle().take(4 * 1024 * 1024).collect();
    fs::write(&file, &data).unwrap();
    let output = folder.join("out.torrent");
    let job = creator::Job::start(Request {
        source: file,
        output: output.clone(),
        trackers: "https://archivo.example/announce/0123456789abcdef0123456789abcdef".to_owned(),
        private: true,
        tag: "ARCHIVO".to_owned(),
        piece_length: 262_144,
        ..Request::default()
    });
    let progress = wait(&job);
    assert_eq!(progress.error, None);
    assert_eq!(
        progress.hash.as_deref(),
        Some("a96698811205e3e50c376e90132fbc64805c070a")
    );
    let info = metainfo::read(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(info.hash, "a96698811205e3e50c376e90132fbc64805c070a");
    assert!(info.private);
    assert_eq!(info.source, "ARCHIVO");
    assert_eq!(info.size, 4 * 1024 * 1024);
    assert_eq!(info.trackers.len(), 1);
    let _ = fs::remove_dir_all(folder);
}

#[test]
fn a_folder_becomes_a_multi_file_torrent_without_hidden_files() {
    let folder = folder("multi");
    let source = folder.join("Album");
    fs::create_dir_all(source.join("CD 2")).unwrap();
    fs::write(source.join("01.flac"), vec![1u8; 40_000]).unwrap();
    fs::write(source.join("CD 2").join("01.flac"), vec![2u8; 30_000]).unwrap();
    fs::write(source.join(".DS_Store"), b"junk").unwrap();
    let output = folder.join("album.torrent");
    let job = creator::Job::start(Request {
        source: source.clone(),
        output: output.clone(),
        trackers:
            "udp://a.example:1/announce\nudp://b.example:1/announce\n\nudp://c.example:1/announce"
                .to_owned(),
        skip_hidden: true,
        ..Request::default()
    });
    assert_eq!(wait(&job).error, None);
    let bytes = fs::read(&output).unwrap();
    let info = metainfo::read(&bytes).unwrap();
    assert_eq!(info.name, "Album");
    assert_eq!(info.files, [
        ("01.flac".to_owned(), 40_000),
        ("CD 2/01.flac".to_owned(), 30_000)
    ]);
    assert!(!info.private);
    assert_eq!(info.trackers.len(), 3);
    let (top, _) = decode(&bytes).unwrap();
    let list = top.get("announce-list").unwrap().list();
    assert_eq!(list.len(), 2, "a blank line starts a tier");
    assert!(
        matches!(top.get("info").unwrap().get("pieces"), Some(Bencode::Bytes(p)) if p.len() % 20 == 0)
    );
    let _ = fs::remove_dir_all(folder);
}

#[test]
fn piece_lengths_and_tiers() {
    assert_eq!(piece_length(1), 16 * 1024);
    assert_eq!(piece_length(4 * 1024 * 1024 * 1024), 4 * 1024 * 1024);
    assert_eq!(piece_length(u64::MAX), 16 * 1024 * 1024, "capped");
    assert_eq!(tiers("a\nb\n\n\nc\n").len(), 2);
    assert!(tiers("\n\n").is_empty());
}

/// Against a real qBittorrent seeding `RIPTIDE_TEST_TORRENT`'s content:
/// the same file tagged for another tracker has another hash, matches
/// the seeded one by name and size, and is added at its save path with
/// the check skipped, so it seeds at once.
#[test]
#[ignore = "needs a running qBittorrent seeding the test torrent"]
fn live_cross_seed() {
    use {
        crate::{Provider, account, qbit::Client, tests::LIVE},
        serde_json::{Value, json},
    };
    let _live = LIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut provider = Provider {
        client: Some(Client::new(account(&Value::Null))),
        ..Provider::default()
    };
    provider.refresh();
    assert!(provider.connected, "{:?}", provider.error);

    // The same 4 MiB file, tagged LUMEN: a different info hash.
    let folder = folder("cross");
    let file = folder.join("Prelinger Archives 1950s sample.mkv");
    let data: Vec<u8> = b"riptide private sample\n"
        .iter()
        .copied()
        .cycle()
        .take(4 * 1024 * 1024)
        .collect();
    fs::write(&file, &data).unwrap();
    let output = folder.join("lumen.torrent");
    let job = creator::Job::start(Request {
        source: file,
        output: output.clone(),
        trackers: "https://lumen.example/announce/feedfacefeedface0000111122223333".to_owned(),
        private: true,
        tag: "LUMEN".to_owned(),
        piece_length: 262_144,
        ..Request::default()
    });
    let hash = wait(&job).hash.unwrap();
    assert_ne!(hash, "a96698811205e3e50c376e90132fbc64805c070a");

    provider.receive_tool(&json!({ "inspect": [output.display().to_string()] }));
    let inspected = provider.inspected[0].clone();
    assert_eq!(inspected["private"], true);
    assert_eq!(inspected["source"], "LUMEN");
    let matches = inspected["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 1, "{inspected}");
    let save_path = matches[0]["save_path"].as_str().unwrap().to_owned();

    let action = crate::actions::parse(
        &json!({ "add": { "files": [output.display().to_string()], "save_path": save_path, "skip_check": true } }),
        None,
    )
    .unwrap();
    provider.act(&action);
    assert_eq!(provider.notices.last().unwrap().level, "success");
    thread::sleep(Duration::from_millis(2500));
    provider.refresh();
    let added = &provider.data.torrents[&hash];
    assert_eq!(
        added["progress"], 1.0,
        "seeded from the existing file, nothing downloaded"
    );
    assert_eq!(
        added["save_path"].as_str().unwrap().trim_end_matches('/'),
        save_path.trim_end_matches('/')
    );

    // Leave qBittorrent as it was.
    provider.act(&crate::actions::Action::Remove {
        hashes: vec![hash],
        files: false,
    });
    let _ = fs::remove_dir_all(folder);
}

#[test]
fn an_rss_rule_is_stored_for_both_qbittorrent_4_and_5() {
    let feeds = vec![(
        "Distro\\Torrents".to_owned(),
        "https://tracker.example/rss/0123456789abcdef0123".to_owned(),
    )];
    let definition = crate::rss::rule_definition(
        &serde_json::json!({
            "name": "Debian", "must": "debian.*netinst", "regex": true, "category": "Linux ISOs",
            "feeds": ["Distro\\Torrents", "gone"],
        }),
        &feeds,
    );
    assert_eq!(
        definition["affectedFeeds"],
        serde_json::json!(["https://tracker.example/rss/0123456789abcdef0123"]),
        "paths become addresses again; unknown ones drop"
    );
    assert_eq!(definition["assignedCategory"], "Linux ISOs");
    assert_eq!(definition["torrentParams"]["category"], "Linux ISOs");
    assert_eq!(definition["useRegex"], true);
    assert_eq!(definition["enabled"], true, "a new rule is on");
}

/// RSS against a real qBittorrent: turn it on, add DistroWatch's torrent
/// feed, see its articles, save a rule, read it back, then remove both.
#[test]
#[ignore = "needs a running qBittorrent and the internet"]
fn live_rss() {
    use {
        crate::{Provider, account, qbit::Client, tests::LIVE},
        serde_json::{Value, json},
    };
    let _live = LIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut provider = Provider {
        client: Some(Client::new(account(&Value::Null))),
        ..Provider::default()
    };
    provider.refresh();
    assert!(provider.connected, "{:?}", provider.error);
    provider.receive_json(&json!({ "page": "rss" }));
    let feed = "https://distrowatch.com/news/torrents.xml";
    provider.receive_tool(&json!({ "rss_enable": true }));
    // qBittorrent takes a feed once: it may be there already, by another
    // name. Only one this test adds is removed after.
    provider.read_rss();
    let had = provider.rss["feeds"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|f| f["url"] == feed);
    if !had {
        provider
            .receive_tool(&json!({ "rss_add_feed": { "url": feed, "name": "Riptide test feed" } }));
    }
    let mut path = String::new();
    let mut articles = 0;
    for _ in 0..20 {
        thread::sleep(Duration::from_secs(1));
        provider.rss_at = None;
        provider.read_rss();
        articles = provider.rss["feeds"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|f| f["url"] == feed)
            .map(|f| {
                path = f["path"].as_str().unwrap_or("").to_owned();
                f["articles"].as_array().map_or(0, Vec::len)
            })
            .unwrap_or(0);
        if articles > 0 {
            break;
        }
    }
    assert!(articles > 0, "{}", provider.rss);
    let first = provider.rss["feeds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == path.as_str())
        .unwrap()["articles"][0]
        .clone();
    assert!(!first["id"].as_str().unwrap().contains("://"), "{first}");
    let client = provider.client.as_mut().unwrap();
    let url = crate::rss::article_url(client, &path, first["id"].as_str().unwrap()).unwrap();
    assert!(url.starts_with("https://"), "{url}");
    provider.receive_tool(&json!({ "rss_rule": { "name": "Riptide test rule", "must": "debian", "enabled": false, "feeds": [path] } }));
    let rule = provider.rss["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "Riptide test rule")
        .cloned();
    let rule = rule.unwrap();
    assert_eq!(rule["must"], "debian");
    assert_eq!(rule["feeds"], json!([path]), "by path, not address");
    provider.receive_tool(&json!({ "rss_remove_rule": "Riptide test rule" }));
    if !had {
        provider.receive_tool(&json!({ "rss_remove": "Riptide test feed" }));
    }
    assert!(
        provider.rss["rules"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["name"] != "Riptide test rule")
    );
}

#[test]
fn a_cross_seed_starts_only_once_checked_whole() {
    use {
        crate::tools::{Checked, checked},
        std::time::Instant,
    };
    let mut data = crate::sync::Maindata::default();
    let now = Instant::now();
    assert_eq!(checked(&data, "aa", now), Checked::Waiting, "not added yet");
    let set = |data: &mut crate::sync::Maindata, state: &str, progress: f64| {
        data.apply(
            &serde_json::json!({ "rid": 1, "full_update": true, "torrents": {
            "aa": { "name": "Show", "state": state, "progress": progress },
        } }),
        );
    };
    set(&mut data, "checkingUP", 0.5);
    assert_eq!(checked(&data, "aa", now), Checked::Waiting);
    set(&mut data, "stoppedUP", 1.0);
    assert_eq!(
        checked(&data, "aa", now),
        Checked::Matched("Show".to_owned())
    );
    set(&mut data, "stoppedDL", 0.4);
    assert_eq!(
        checked(&data, "aa", now),
        Checked::Waiting,
        "its check may be queued"
    );
    let earlier = now.checked_sub(Duration::from_secs(30)).unwrap();
    assert_eq!(
        checked(&data, "aa", earlier),
        Checked::Differs("Show".to_owned())
    );
}

#[test]
fn only_mods_among_the_writers_change_torrents() {
    use serde_json::json;
    assert!(crate::view_only(&json!({ "select": "aa" })));
    assert!(crate::view_only(
        &json!({ "filter": { "kind": "status", "id": "all" }, "query": "x" })
    ));
    for message in [
        json!({ "add": { "links": "magnet:?xt=urn:btih:aa" } }),
        json!({ "remove": { "files": true } }),
        json!({ "vpn": { "enabled": false } }),
        json!({ "inspect": ["/etc/passwd"] }),
        json!({ "select": "aa", "start": true }),
        json!("start"),
    ] {
        assert!(!crate::view_only(&message), "{message}");
    }
}

#[test]
fn a_v2_only_torrent_is_named_by_its_truncated_v2_hash() {
    use sha2::{Digest, Sha256};
    let info = b"d9:file treed1:ad0:d6:lengthi5e11:pieces root32:0123456789abcdef0123456789abcdefeee12:meta versioni2e4:name1:a12:piece lengthi16384ee";
    let mut bytes = b"d4:info".to_vec();
    bytes.extend_from_slice(info);
    bytes.push(b'e');
    let read = metainfo::read(&bytes).unwrap();
    let want: String = Sha256::digest(info)[..20]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(read.hash, want);
    assert_eq!(read.size, 5);
}
