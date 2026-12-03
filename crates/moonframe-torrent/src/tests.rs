#![allow(clippy::unwrap_used, clippy::expect_used)]

use {
    super::*,
    crate::{format, model::Torrent, qbit::sid_from_cookie},
};

/// The live tests share one qBittorrent: one at a time, or one re-adds a
/// torrent while another checks that everything is stopped.
pub(crate) static LIVE: std::sync::Mutex<()> = std::sync::Mutex::new(());

const FULL: &str = include_str!("../tests/fixtures/maindata-full.json");
const DELTA: &str = include_str!("../tests/fixtures/maindata-delta.json");
const PRIVATE: &str = "aaaabbbbccccddddeeeeffff0000111122223333";
const BUNNY: &str = "dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c";
const TEARS: &str = "209c8226b299b308beaf2b9cd3fb49212dbd13ec";

fn provider() -> Provider {
    let mut provider = Provider::default();
    provider.data.apply(&serde_json::from_str(FULL).unwrap());
    provider
}

fn names(value: &Value) -> Vec<String> {
    value["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap().to_owned())
        .collect()
}

fn count(value: &Value, group: &str, id: &str) -> u64 {
    value["filters"][group]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("{group} {id}"))["count"]
        .as_u64()
        .unwrap()
}

#[test]
fn a_full_answer_then_a_delta_keeps_everything_up_to_date() {
    let mut provider = provider();
    assert_eq!(provider.data.rid, 1);
    let torrents = provider.data.torrents.len();
    assert!(provider.data.apply(&serde_json::from_str(DELTA).unwrap()));
    assert_eq!(provider.data.rid, 2);
    assert_eq!(
        provider.data.torrents.len(),
        torrents - 1,
        "Tears of Steel was removed"
    );
    assert!(!provider.data.torrents.contains_key(TEARS));
    assert!(
        provider
            .data
            .trackers
            .values()
            .all(|hashes| !hashes.contains(TEARS))
    );
    let bunny = &provider.data.torrents[BUNNY];
    assert_eq!(bunny["dlspeed"], 1_234_567, "changed fields are taken");
    assert_eq!(bunny["name"], "Big Buck Bunny", "the others are kept");
    assert!(provider.data.tags.contains("new-tag"));
    assert_eq!(provider.data.server["dl_info_speed"], 5_242_880);
    assert_eq!(
        provider.data.server["dht_nodes"], 304,
        "server fields not in the delta stay"
    );
    let _ = provider.published();
}

#[test]
fn a_full_update_forgets_what_came_before() {
    let mut provider = provider();
    provider
        .data
        .apply(&json!({ "rid": 9, "full_update": true, "torrents": {} }));
    assert!(provider.data.torrents.is_empty());
    assert!(provider.data.categories.is_empty());
}

#[test]
fn the_sidebar_counts_every_filter() {
    let value = provider().published();
    assert_eq!(value["total"], 6);
    assert_eq!(count(&value, "status", "all"), 6);
    assert_eq!(count(&value, "status", "downloading"), 4);
    assert_eq!(count(&value, "status", "seeding"), 1);
    assert_eq!(count(&value, "status", "stopped"), 1);
    assert_eq!(count(&value, "status", "tracker-error"), 1);
    assert_eq!(count(&value, "categories", "Open movies"), 4);
    assert_eq!(count(&value, "categories", "Linux ISOs"), 1);
    assert_eq!(count(&value, "categories", ""), 1, "uncategorized");
    assert_eq!(count(&value, "tags", "keep"), 3);
    assert_eq!(count(&value, "tags", ""), 3, "untagged");
    let archivo = value["filters"]["trackers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "archivo.example")
        .unwrap();
    assert_eq!(archivo["private"], true);
    assert_eq!(archivo["errors"], 1);
    assert_eq!(
        count(&value, "trackers", "opentrackr.org"),
        4,
        "tracker. is dropped from names"
    );
}

#[test]
fn filters_search_and_sort_choose_the_rows() {
    let mut provider = provider();
    provider.receive_json(&json!({ "filter": { "kind": "category", "id": "Open movies" } }));
    assert_eq!(names(&provider.published()), [
        "Big Buck Bunny",
        "Cosmos Laundromat",
        "Sintel",
        "Tears of Steel"
    ]);

    provider.receive_json(&json!({ "query": "bunny" }));
    assert_eq!(names(&provider.published()), ["Big Buck Bunny"]);

    provider.receive_json(
        &json!({ "query": "", "filter": { "kind": "tracker", "id": "archivo.example" } }),
    );
    assert_eq!(names(&provider.published()), ["Prelinger Archives 1950s"]);

    provider.receive_json(&json!({ "filter": { "kind": "tag", "id": "keep" } }));
    provider.receive_json(&json!({ "sort": "size" }));
    assert!(provider.choice.descending, "numbers sort biggest first");
    let value = provider.published();
    assert_eq!(names(&value).len(), 3);
    provider.receive_json(&json!({ "sort": "size" }));
    assert!(
        !provider.choice.descending,
        "the same column again turns it around"
    );
    let mut again = names(&provider.published());
    again.reverse();
    assert_eq!(again, names(&value));
}

#[test]
fn a_selection_shows_its_general_tab_and_clears_on_a_second_click() {
    let mut provider = provider();
    provider.receive_json(&json!({ "select": PRIVATE }));
    let value = provider.published();
    assert_eq!(value["selected"]["name"], "Prelinger Archives 1950s");
    let general = value["selected"]["general"].as_array().unwrap();
    let private = general.iter().find(|row| row[0] == "Private").unwrap();
    assert_eq!(private[1], "Yes · DHT, PeX and LSD off");
    provider.receive_json(&json!({ "select": PRIVATE }));
    assert!(provider.published()["selected"].is_null());
}

#[test]
fn rows_carry_their_state_as_words_icons_and_tones() {
    let value = provider().published();
    let row = |name: &str| {
        value["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap()
            .clone()
    };
    let private = row("Prelinger Archives 1950s");
    assert_eq!(private["status"], "Tracker error");
    assert_eq!(private["tone"], "danger");
    assert_eq!(private["eta"], "", "a finished torrent shows no time left");
    assert_eq!(private["private"], true);
    assert_eq!(row("Tears of Steel")["status"], "Stopped");
    assert_eq!(row("Big Buck Bunny")["icon"], "arrow-down");
}

#[test]
fn tracker_rows_hide_passkeys() {
    let answer = json!([
        { "url": "** [DHT] **", "status": 0, "tier": -1, "msg": "" },
        { "url": "https://archivo.example/announce/0123456789abcdef0123456789abcdef", "status": 2, "tier": 0,
          "num_seeds": 8, "num_leeches": 0, "num_downloaded": 120, "msg": "" },
        { "url": "https://lumen.example/announce.php?passkey=deadbeef1234&uid=9", "status": 4, "tier": 1,
          "num_seeds": -1, "msg": "unregistered torrent" },
    ]);
    let rows = view::tracker_rows(&answer, 0);
    assert_eq!(rows[0]["url"], "** [DHT] **");
    assert_eq!(rows[1]["url"], "https://archivo.example/announce/••••••");
    assert_eq!(rows[1]["status"], "Working");
    assert_eq!(
        rows[2]["url"],
        "https://lumen.example/announce.php?passkey=••••••&uid=••••••"
    );
    assert_eq!(rows[2]["seeds"], "", "unknown counts stay blank");
    assert_eq!(rows[2]["message"], "unregistered torrent");
    let text = rows.to_string();
    assert!(
        !text.contains("deadbeef") && !text.contains("0123456789abcdef"),
        "{text}"
    );
}

#[test]
fn sizes_speeds_and_times_read_as_a_client_shows_them() {
    assert_eq!(format::size(0), "0 B");
    assert_eq!(format::size(512), "512 B");
    assert_eq!(format::size(276_445_467), "264 MiB");
    assert_eq!(format::size(4_187_593_113), "3.9 GiB");
    assert_eq!(format::speed(0), "");
    assert_eq!(format::speed(1_048_576), "1.0 MiB/s");
    assert_eq!(format::rate(0), "0 B/s");
    assert_eq!(format::eta(8_640_000), "∞");
    assert_eq!(format::eta(540), "9m");
    assert_eq!(format::eta(3_840), "1h 4m");
    assert_eq!(format::duration(3_564_000), "41d 6h");
    assert_eq!(format::ratio(3.4166), "3.42");
    assert_eq!(format::ago(-1, 100), "");
    assert_eq!(format::ago(1_000_000 - 3 * 86_400, 1_000_000), "3d 0h ago");
}

#[test]
fn tracker_names_are_their_hosts() {
    assert_eq!(
        format::tracker_name("udp://tracker.opentrackr.org:1337/announce"),
        "opentrackr.org"
    );
    assert_eq!(
        format::tracker_name("http://bttracker.debian.org:6969/announce"),
        "bttracker.debian.org"
    );
    assert_eq!(
        format::tracker_name("https://user@Lumen.Example/a/b?c=d"),
        "lumen.example"
    );
    assert_eq!(
        format::tracker_name("udp://[2001:db8::1]:6969"),
        "[2001:db8::1]"
    );
    assert_eq!(
        format::tracker_name("udp://tracker.lan"),
        "tracker.lan",
        "kept when nothing would be left"
    );
}

#[test]
fn the_session_cookie_is_read_from_set_cookie() {
    assert_eq!(
        sid_from_cookie("SID=abc123; HttpOnly; SameSite=Strict; path=/").as_deref(),
        Some("SID=abc123")
    );
    assert_eq!(
        sid_from_cookie("QBT_SID_8080=M90n; HttpOnly; path=/").as_deref(),
        Some("QBT_SID_8080=M90n"),
        "qBittorrent 5 names it after its port"
    );
    assert_eq!(sid_from_cookie("other=1; SID=x"), None);
    assert_eq!(sid_from_cookie("SID=; path=/"), None);
}

#[test]
fn qbittorrent_states_fall_in_the_right_filters() {
    let torrent = |state: &str, progress: f64| Torrent {
        state: state.to_owned(),
        progress,
        ..Torrent::default()
    };
    assert!(torrent("stalledUP", 1.0).in_status("seeding"));
    assert!(torrent("stalledUP", 1.0).in_status("stalled"));
    assert!(torrent("queuedUP", 1.0).in_status("seeding"));
    assert!(torrent("queuedDL", 0.2).in_status("downloading"));
    assert!(
        torrent("pausedUP", 1.0).in_status("stopped"),
        "qBittorrent 4 calls it paused"
    );
    assert!(torrent("missingFiles", 0.5).in_status("errored"));
    assert!(!torrent("uploading", 1.0).in_status("downloading"));
    assert_eq!(torrent("missingFiles", 0.5).look().0, "Missing files");
}

#[test]
fn settings_default_to_a_local_qbittorrent() {
    let account = account(&json!({ "url": "http://192.168.1.2:8080/", "username": "admin" }));
    if env::var_os("RIPTIDE_QBITTORRENT_URL").is_none() {
        assert_eq!(account.url, "http://192.168.1.2:8080");
    }
    if env::var_os("RIPTIDE_QBITTORRENT_USERNAME").is_none() {
        assert_eq!(account.username, "admin");
    }
}

/// Against a real qBittorrent: `RIPTIDE_QBITTORRENT_URL`,
/// `RIPTIDE_QBITTORRENT_USERNAME` and `RIPTIDE_QBITTORRENT_PASSWORD` say
/// where (`cargo test -p moonframe-torrent -- --ignored`).
#[test]
#[ignore = "needs a running qBittorrent"]
fn live_qbittorrent() {
    let _live = LIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut provider = Provider {
        client: Some(Client::new(account(&Value::Null))),
        ..Provider::default()
    };
    provider.refresh();
    assert!(provider.connected, "{:?}", provider.error);
    assert!(provider.version.starts_with('v'), "{}", provider.version);
    let value = provider.published();
    assert!(value["total"].as_u64().unwrap() > 0, "add a torrent first");
    let first = value["rows"][0]["id"].as_str().unwrap().to_owned();
    for tab in ["trackers", "files", "peers"] {
        provider.receive_json(&json!({ "select": first, "tab": tab }));
        provider.fetched = None;
        provider.refresh();
        assert!(provider.connected, "{tab}: {:?}", provider.error);
        let value = provider.published();
        assert!(
            value["selected"][tab].is_array(),
            "{tab}: {}",
            value["selected"]
        );
        provider.choice.selected = None;
    }
    // A second sync asks only for what changed.
    let rid = provider.data.rid;
    provider.refresh();
    assert!(provider.data.rid > rid);
}

#[test]
fn actions_name_their_torrents_or_take_the_selected_one() {
    use actions::{Action, parse};
    assert_eq!(
        parse(&json!({ "stop": true }), Some(BUNNY)),
        Some(Action::Stop(vec![BUNNY.to_owned()]))
    );
    assert_eq!(
        parse(&json!({ "start": [BUNNY, TEARS] }), None),
        Some(Action::Start(vec![BUNNY.to_owned(), TEARS.to_owned()]))
    );
    assert_eq!(
        parse(&json!({ "remove": { "files": true } }), Some(TEARS)),
        Some(Action::Remove {
            hashes: vec![TEARS.to_owned()],
            files: true
        })
    );
    assert_eq!(
        parse(
            &json!({ "tags": { "add": "keep, 4k", "remove": ["old"] } }),
            Some(BUNNY)
        ),
        Some(Action::Tags {
            hashes: vec![BUNNY.to_owned()],
            add: vec!["keep".to_owned(), "4k".to_owned()],
            remove: vec!["old".to_owned()],
        })
    );
    assert_eq!(
        parse(
            &json!({ "file_priority": { "id": [0, 2], "priority": 0 } }),
            Some(BUNNY)
        ),
        Some(Action::FilePriority {
            hash: BUNNY.to_owned(),
            ids: vec![0, 2],
            priority: 0
        })
    );
    assert_eq!(
        parse(&json!({ "select": BUNNY }), Some(BUNNY)),
        None,
        "a choice, not an action"
    );
}

#[test]
fn adding_keeps_only_real_links() {
    let Some(actions::Action::Add(add)) = actions::parse(
        &json!({ "add": {
            "links": "magnet:?xt=urn:btih:abc\n  not a link \nhttps://example.org/a.torrent\n",
            "category": "Linux ISOs", "tags": ["keep"], "skip_check": true,
        } }),
        None,
    ) else {
        panic!("not an add");
    };
    assert_eq!(add.links, [
        "magnet:?xt=urn:btih:abc",
        "https://example.org/a.torrent"
    ]);
    assert_eq!(add.category, "Linux ISOs");
    assert!(add.skip_check && !add.stopped);
}

#[test]
fn qbittorrent_5_stops_where_4_paused() {
    assert_eq!(actions::Api::parse("2.15.1"), actions::Api {
        major: 2,
        minor: 15
    });
    assert_eq!(actions::Api::parse("2.8.3"), actions::Api {
        major: 2,
        minor: 8
    });
}

#[test]
fn a_private_torrent_seeded_briefly_warns_before_removal() {
    let value = provider().published();
    let private = value["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["private"] == true)
        .unwrap();
    assert_eq!(private["hit_and_run"], true, "ratio 0.74 and 61h seeded");
    assert!(
        value["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["hit_and_run"] == true)
            .count()
            == 1
    );
}

#[test]
fn a_failed_action_says_why_and_notices_go_when_dismissed() {
    let mut provider = provider();
    provider.act(&actions::Action::Stop(vec![BUNNY.to_owned()]));
    let value = provider.published();
    let notice = &value["notices"][0];
    assert_eq!(notice["level"], "error");
    assert!(notice["body"].as_str().unwrap().contains("not connected"));
    provider.receive_json(&json!({ "dismiss": notice["id"] }));
    assert!(
        provider.published()["notices"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

/// Every action against a real qBittorrent, on a torrent of its own: made
/// here from a few random bytes, added stopped, and removed with its files
/// at the end. Nothing else in that qBittorrent is touched. Same variables
/// as `live_qbittorrent`.
#[test]
#[ignore = "needs a running qBittorrent"]
fn live_actions() {
    use crate::creator::{Job, Request};
    let _live = LIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = env::temp_dir().join(format!("riptide-live-actions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut bytes = vec![0u8; 40_000];
    fill_unique(&mut bytes);
    std::fs::write(root.join("riptide-live-test.bin"), &bytes).unwrap();
    let job = Job::start(Request {
        source: root.join("riptide-live-test.bin"),
        output: root.join("riptide-live-test.torrent"),
        trackers: "http://127.0.0.1:9/announce".to_owned(),
        ..Request::default()
    });
    while !job.progress().finished {
        std::thread::sleep(Duration::from_millis(10));
    }
    let ours = job.progress().hash.expect("the torrent's hash");
    let mut provider = Provider {
        client: Some(Client::new(account(&Value::Null))),
        ..Provider::default()
    };
    provider.refresh();
    assert!(provider.connected, "{:?}", provider.error);
    let run = |provider: &mut Provider, message: Value| {
        let action = actions::parse(&message, Some(&ours)).unwrap();
        provider.act(&action);
        let notice = provider.notices.last().unwrap();
        assert_eq!(notice.level, "success", "{message}: {}", notice.body);
        // qBittorrent refreshes what sync tells every 1.5 seconds.
        std::thread::sleep(Duration::from_millis(1800));
        provider.refresh();
    };
    run(
        &mut provider,
        json!({ "add": {
            "files": [root.join("riptide-live-test.torrent").display().to_string()],
            "category": "riptide-test", "stopped": true,
        } }),
    );
    assert!(provider.data.torrents.contains_key(&ours));
    let state = |p: &Provider| {
        p.data.torrents[&ours]["state"]
            .as_str()
            .unwrap_or("")
            .to_owned()
    };
    run(&mut provider, json!({ "start": true }));
    assert!(
        !state(&provider).starts_with("stopped"),
        "{}",
        state(&provider)
    );
    run(&mut provider, json!({ "stop": true }));
    assert!(
        state(&provider).starts_with("stopped") || state(&provider).starts_with("paused"),
        "{}",
        state(&provider)
    );
    run(&mut provider, json!({ "set_category": { "category": "" } }));
    assert_eq!(provider.data.torrents[&ours]["category"], "");
    run(
        &mut provider,
        json!({ "set_category": { "category": "riptide-test" } }),
    );
    assert_eq!(provider.data.torrents[&ours]["category"], "riptide-test");
    run(&mut provider, json!({ "tags": { "add": "riptide-test" } }));
    assert!(
        provider.data.torrents[&ours]["tags"]
            .as_str()
            .unwrap()
            .contains("riptide-test")
    );
    run(
        &mut provider,
        json!({ "tags": { "remove": "riptide-test" } }),
    );
    run(&mut provider, json!({ "reannounce": true }));
    for priority in [6, 1] {
        run(
            &mut provider,
            json!({ "file_priority": { "id": 0, "priority": priority } }),
        );
    }
    run(&mut provider, json!({ "remove": { "files": true } }));
    assert!(!provider.data.torrents.contains_key(&ours));
    let _ = std::fs::remove_dir_all(&root);
}

/// Bytes no other run made, without a dependency: the clock and the
/// process, stirred.
fn fill_unique(bytes: &mut [u8]) {
    let mut state = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos())
        ^ u128::from(std::process::id());
    for byte in bytes {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        *byte = state.to_le_bytes()[8];
    }
}

/// Adds the .torrent file at `RIPTIDE_TEST_TORRENT` through the multipart
/// upload, with its data already in place (`skip_check`), under
/// `RIPTIDE_TEST_CATEGORY`.
#[test]
#[ignore = "needs a running qBittorrent and a .torrent file"]
fn live_add_file() {
    let _live = LIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let path = env::var("RIPTIDE_TEST_TORRENT").expect("RIPTIDE_TEST_TORRENT");
    let mut provider = Provider {
        client: Some(Client::new(account(&Value::Null))),
        ..Provider::default()
    };
    provider.refresh();
    assert!(provider.connected, "{:?}", provider.error);
    let category = env::var("RIPTIDE_TEST_CATEGORY").unwrap_or_default();
    let action = actions::parse(
        &json!({ "add": { "files": [path], "category": category, "skip_check": true, "tags": "keep" } }),
        None,
    )
    .unwrap();
    provider.act(&action);
    let notice = provider.notices.last().unwrap();
    assert_eq!(notice.level, "success", "{}", notice.body);
}

#[test]
fn a_private_torrent_whose_tracker_is_unreachable_is_a_tracker_error() {
    let fields = |private: bool| {
        json!({ "name": "x", "state": "stalledUP", "private": private, "has_other_announce_error": true })
            .as_object()
            .unwrap()
            .clone()
    };
    assert!(Torrent::from_qbittorrent("a", &fields(true)).tracker_error);
    assert!(
        !Torrent::from_qbittorrent("b", &fields(false)).tracker_error,
        "public ones have DHT"
    );
}
