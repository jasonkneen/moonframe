#![allow(clippy::unwrap_used, clippy::expect_used)]

use {
    super::{leak::*, natpmp::*, *},
    crate::{Provider, account, qbit::Client},
    std::env,
};

#[test]
fn a_nat_pmp_request_and_its_answer() {
    let packet = request(true, 51413, 0, 60);
    assert_eq!(packet, [0, 2, 0, 0, 0xC8, 0xD5, 0, 0, 0, 0, 0, 60]);
    assert_eq!(request(false, 1, 2, 3)[1], 1, "UDP is opcode 1");

    // Version 0, opcode 130 (TCP answer), result 0, seconds since start,
    // internal 51413, external 41722, lifetime 60.
    let mut answer_packet = vec![0u8, 130, 0, 0, 0, 0, 0, 9];
    answer_packet.extend_from_slice(&51413u16.to_be_bytes());
    answer_packet.extend_from_slice(&41722u16.to_be_bytes());
    answer_packet.extend_from_slice(&60u32.to_be_bytes());
    assert_eq!(answer(&answer_packet, true), Ok((41722, 60)));
    assert!(
        answer(&answer_packet, false).is_err(),
        "a TCP answer to a UDP question"
    );
    answer_packet[3] = 2;
    assert!(
        answer(&answer_packet, true)
            .unwrap_err()
            .contains("port forwarding is off")
    );
    assert!(answer(&[0, 130], true).is_err());
    assert_eq!(
        guess_gateway("10.2.0.2".parse().unwrap()),
        "10.2.0.1".parse::<Ipv4Addr>().unwrap()
    );
}

#[test]
fn the_default_route_is_read_on_macos_and_linux() {
    let macos = "   route to: default\ndestination: default\n       mask: default\n    gateway: 10.128.0.1\n  interface: utun4\n";
    assert_eq!(parse_route(macos).as_deref(), Some("utun4"));
    assert_eq!(parse_route("nothing here"), None);
    assert_eq!(
        parse_ip_route("default via 10.7.0.1 dev wg0 proto static").as_deref(),
        Some("wg0")
    );
}

#[test]
fn a_leak_is_trackers_seeing_this_computers_own_address() {
    assert_eq!(
        verdict("185.1.1.1", "82.2.2.2", "utun4", Some("en0"), true),
        Verdict::Safe
    );
    assert_eq!(
        verdict("82.2.2.2", "82.2.2.2", "utun4", Some("en0"), true),
        Verdict::Leak
    );
    assert_eq!(
        verdict("185.1.1.1", "185.1.1.1", "utun4", Some("utun4"), true),
        Verdict::FullTunnel
    );
    assert_eq!(
        verdict("", "82.2.2.2", "utun4", Some("en0"), true),
        Verdict::Unknown,
        "no tracker answered yet"
    );
    assert_eq!(
        verdict("82.2.2.2", "82.2.2.2", "utun4", None, false),
        Verdict::Unknown,
        "a seedbox's route is not ours"
    );
}

#[test]
fn only_a_vpn_address_counts_as_up() {
    let interface = |name: &str, addresses: &[&str]| Interface {
        id: name.to_owned(),
        name: name.to_owned(),
        addresses: addresses.iter().map(|a| (*a).to_owned()).collect(),
    };
    let macos_own = interface("utun0", &["fe80::a0e1:6566:54d3:8454%7"]);
    assert!(macos_own.looks_like_vpn());
    assert_eq!(
        macos_own.routable(),
        None,
        "macOS's own utuns carry only link-local"
    );
    assert_eq!(
        interface("utun4", &["fe80::1%9", "10.2.0.2"]).routable(),
        Some("10.2.0.2".parse().unwrap())
    );
    assert_eq!(
        interface("utun5", &["100.101.7.3"]).routable(),
        None,
        "Tailscale is no exit"
    );
    assert!(!interface("en0", &["192.168.1.4"]).looks_like_vpn());
    assert!(interface("wg0", &[]).looks_like_vpn());
}

#[test]
fn settings_merge_save_and_load() {
    let folder = env::temp_dir().join(format!("riptide-vpn-{}", std::process::id()));
    let file = folder.join("riptide-vpn.json");
    let mut config = Config::default();
    assert!(!config.enabled && config.kill_switch && config.port_method == "static");
    config.merge(
        &json!({ "enabled": true, "interface": "utun4", "port": "41722", "port_method": "bogus" }),
    );
    assert_eq!(
        (config.enabled, config.interface.as_str(), config.port),
        (true, "utun4", 41722)
    );
    assert_eq!(config.port_method, "static", "an unknown method is ignored");
    config.stopped = vec!["abc".to_owned()];
    config.save(&file).unwrap();
    assert_eq!(Config::load(&file), config);
    let _ = std::fs::remove_dir_all(folder);
}

/// Puts qBittorrent back as a live test found it, even when the test
/// fails halfway: its network settings, and the torrents that were running.
struct Restore {
    preferences: Value,
    running: Vec<String>,
}

impl Drop for Restore {
    fn drop(&mut self) {
        let mut client = Client::new(account(&Value::Null));
        let _ = client.login();
        let keys = [
            "current_network_interface",
            "current_interface_address",
            "upnp",
            "lsd",
            "listen_port",
            "random_port",
            "proxy_type",
            "proxy_ip",
            "proxy_port",
            "proxy_peer_connections",
            "proxy_bittorrent",
        ];
        let restore: serde_json::Map<String, Value> = keys
            .iter()
            .filter_map(|k| {
                self.preferences
                    .get(*k)
                    .map(|v| ((*k).to_owned(), v.clone()))
            })
            .collect();
        let _ = client.post_form("app/setPreferences", &[(
            "json",
            &Value::Object(restore).to_string(),
        )]);
        if !self.running.is_empty() {
            // qBittorrent 5 starts; 4 resumes.
            let hashes = self.running.join("|");
            if client
                .post_form("torrents/start", &[("hashes", &hashes)])
                .is_err()
            {
                let _ = client.post_form("torrents/resume", &[("hashes", &hashes)]);
            }
        }
    }
}

/// Against a real qBittorrent (same variables as `live_qbittorrent`): binds
/// it to `RIPTIDE_TEST_INTERFACE` (default en0) with a static port, takes
/// the "VPN" away by naming an interface that does not exist, checks the
/// kill switch stopped everything, gives it back, checks the same torrents
/// started again, then puts qBittorrent's settings back.
#[test]
#[ignore = "needs a running qBittorrent"]
fn live_guard() {
    let _live = crate::tests::LIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let interface = env::var("RIPTIDE_TEST_INTERFACE").unwrap_or_else(|_| "en0".to_owned());
    let folder = env::temp_dir().join(format!("riptide-vpn-live-{}", std::process::id()));
    let mut provider = Provider {
        client: Some(Client::new(account(&Value::Null))),
        ..Provider::default()
    };
    provider.refresh();
    assert!(provider.connected, "{:?}", provider.error);
    let before = provider
        .client
        .as_mut()
        .unwrap()
        .get_json("app/preferences")
        .unwrap();
    let mut guard = Guard::new(
        folder.join("vpn.json"),
        provider.client.as_ref().unwrap().url(),
    );
    // The leak check asks the internet; not this test's business.
    guard.leak_due = false;
    guard.leak.at = Some(Instant::now());
    let settle = |provider: &mut Provider, guard: &mut Guard| {
        guard.looked = None;
        let notice = guard.tick(
            provider.client.as_mut().unwrap(),
            &provider.data,
            provider.api,
        );
        std::thread::sleep(Duration::from_millis(1800));
        provider.refresh();
        notice
    };

    guard
        .receive(&json!({ "vpn": { "enabled": true, "interface": interface, "port": 41722 } }))
        .unwrap();
    settle(&mut provider, &mut guard);
    assert_eq!(guard.state, "protected", "{}", guard.json());
    let preferences = provider
        .client
        .as_mut()
        .unwrap()
        .get_json("app/preferences")
        .unwrap();
    assert_eq!(preferences["current_network_interface"], interface);
    assert_eq!(preferences["upnp"], false);
    assert_eq!(preferences["lsd"], false);
    assert_eq!(preferences["listen_port"], 41722);

    let running = |provider: &Provider| -> Vec<String> {
        let mut hashes: Vec<String> = provider
            .data
            .torrents
            .iter()
            .filter(|(_, f)| !f["state"].as_str().unwrap_or("").starts_with("stopped"))
            .map(|(h, _)| h.clone())
            .collect();
        hashes.sort();
        hashes
    };
    let was_running = running(&provider);
    assert!(!was_running.is_empty(), "start a torrent first");
    let _restore = Restore {
        preferences: before.clone(),
        running: was_running.clone(),
    };

    guard
        .receive(&json!({ "vpn": { "interface": "utun99" } }))
        .unwrap();
    let notice = settle(&mut provider, &mut guard);
    assert_eq!(guard.state, "blocked");
    assert!(notice.is_some_and(|(_, title, _)| title.contains("down")));
    assert!(
        running(&provider).is_empty(),
        "the kill switch left {:?} running",
        running(&provider)
    );
    assert_eq!(guard.config.stopped.len(), was_running.len());
    let preferences = provider
        .client
        .as_mut()
        .unwrap()
        .get_json("app/preferences")
        .unwrap();
    assert_eq!(
        preferences["current_network_interface"], interface,
        "still bound to the last one that worked, never unbound"
    );

    guard
        .receive(&json!({ "vpn": { "interface": interface } }))
        .unwrap();
    settle(&mut provider, &mut guard);
    settle(&mut provider, &mut guard);
    assert_eq!(guard.state, "protected");
    assert_eq!(
        running(&provider),
        was_running,
        "the same torrents started again"
    );
    assert!(guard.config.stopped.is_empty());

    let _ = std::fs::remove_dir_all(folder);
}

/// The SOCKS5 route against a real qBittorrent: a proxy that answers (a
/// listener here) is "up" and qBittorrent is told to use it for every
/// connection; when it stops answering, the kill switch stops everything.
#[test]
#[ignore = "needs a running qBittorrent"]
fn live_socks_route() {
    let _live = crate::tests::LIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let folder = env::temp_dir().join(format!("riptide-socks-{}", std::process::id()));
    let mut provider = Provider {
        client: Some(Client::new(account(&Value::Null))),
        ..Provider::default()
    };
    provider.refresh();
    assert!(provider.connected, "{:?}", provider.error);
    let before = provider
        .client
        .as_mut()
        .unwrap()
        .get_json("app/preferences")
        .unwrap();
    let running: Vec<String> = provider
        .data
        .torrents
        .iter()
        .filter(|(_, f)| !f["state"].as_str().unwrap_or("").starts_with("stopped"))
        .map(|(h, _)| h.clone())
        .collect();
    let _restore = Restore {
        preferences: before,
        running,
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
    let mut guard = Guard::new(
        folder.join("vpn.json"),
        provider.client.as_ref().unwrap().url(),
    );
    guard
        .receive(&json!({ "vpn": { "enabled": true, "route": "socks", "proxy": proxy } }))
        .unwrap();
    // The leak check asks the internet; not this test's business (with no
    // real VPN here, it would rightly find a leak and stop everything).
    guard.leak_due = false;
    guard.leak.at = Some(Instant::now());
    let settle = |provider: &mut Provider, guard: &mut Guard| {
        guard.looked = None;
        guard.tick(
            provider.client.as_mut().unwrap(),
            &provider.data,
            provider.api,
        );
        std::thread::sleep(Duration::from_millis(1800));
        provider.refresh();
    };
    settle(&mut provider, &mut guard);
    assert_eq!(guard.state, "protected", "{}", guard.json());
    let preferences = provider
        .client
        .as_mut()
        .unwrap()
        .get_json("app/preferences")
        .unwrap();
    assert_eq!(preferences["proxy_type"], "SOCKS5");
    assert_eq!(preferences["proxy_ip"], "127.0.0.1");
    assert_eq!(preferences["proxy_peer_connections"], true);
    assert_eq!(guard.json()["interface"], format!("SOCKS5 {proxy}"));

    drop(listener);
    settle(&mut provider, &mut guard);
    assert_eq!(guard.state, "blocked", "the proxy stopped answering");
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn the_guard_holds_until_it_sees_the_vpn_carry_torrents() {
    let file = env::temp_dir().join(format!("riptide-holds-{}.json", std::process::id()));
    let mut guard = Guard::new(file.clone(), "native");
    assert!(guard.local, "Riptide's own engine runs on this computer");
    guard.config.enabled = true;
    guard.config.kill_switch = true;
    assert!(guard.holds(), "not looked yet");
    guard.state = "protected";
    assert!(!guard.holds());
    for state in ["binding", "blocked", "leak"] {
        guard.state = state;
        assert!(guard.holds(), "{state}");
    }
    guard.config.kill_switch = false;
    assert!(!guard.holds(), "without the kill switch nothing is held");
    let _ = std::fs::remove_file(file);
}

#[test]
fn a_leak_check_that_cannot_finish_does_not_clear_a_leak() {
    let file = env::temp_dir().join(format!("riptide-leaked-{}.json", std::process::id()));
    let mut guard = Guard::new(file.clone(), "http://127.0.0.1:8080");
    guard.leaked = true;
    // No address from the trackers yet: the check finds nothing either way.
    guard.check_leak(&Maindata::default());
    assert_eq!(guard.leak.verdict.as_deref(), Some("unknown"));
    assert!(guard.leaked, "an unknown verdict keeps torrents held");
    let _ = std::fs::remove_file(file);
}
