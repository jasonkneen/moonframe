//! The VPN guard: keeps qBittorrent's traffic on the VPN and stops it cold
//! when the VPN goes.
//!
//! - It picks the interface (the one named, or the first that looks like
//!   a VPN and has a routable IPv4 address), as qBittorrent itself lists
//!   them, so it works for a qBittorrent on this Mac or on a seedbox.
//! - It binds qBittorrent to it (Advanced > Network interface), with any of
//!   its addresses, since a VPN may hand out a new one on each reconnect,
//!   and turns off UPnP and local peer discovery, which would reach the
//!   home router and the LAN.
//! - With the kill switch on, while the interface is gone or has no
//!   address, it stops every running torrent and remembers which; when
//!   the VPN is back it starts those again, and only those.
//! - It sets the listening port the VPN forwards: a static one (AirVPN), or
//!   one asked of the gateway over NAT-PMP every 45 seconds (ProtonVPN).
//! - The leak check compares the address trackers see qBittorrent at with
//!   this computer's own; when they are the same and the VPN is not
//!   carrying everything, the kill switch stops the torrents.

// keep-sorted start
mod config;
mod leak;
mod natpmp;
// keep-sorted end

use {
    crate::{
        actions::{self, Action, Api},
        format,
        qbit::{Client, Failure},
        sync::Maindata,
    },
    serde_json::{Value, json},
    std::{
        net::Ipv4Addr,
        path::PathBuf,
        time::{Duration, Instant},
    },
};

pub(crate) use config::{Config, file};

/// How often the interfaces and qBittorrent's settings are read again.
const LOOK: Duration = Duration::from_secs(3);
/// How often a NAT-PMP lease is renewed: three quarters of 60 seconds.
const RENEW: Duration = Duration::from_secs(45);
/// How often the leak check runs while protected.
const LEAK: Duration = Duration::from_secs(30 * 60);
/// How soon a leak check that could not finish is tried again.
const LEAK_RETRY: Duration = Duration::from_secs(60);

/// Interface names VPN apps use: WireGuard and OpenVPN show as utun on
/// macOS, wg0 and tun0 on Linux.
const VPN_NAMES: &[&str] = &[
    "utun", "wg", "tun", "tap", "ppp", "ipsec", "nordlynx", "proton", "mullvad", "airvpn",
];

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Interface {
    /// What qBittorrent binds to (its `value`).
    pub id: String,
    pub name: String,
    pub addresses: Vec<String>,
}

impl Interface {
    fn looks_like_vpn(&self) -> bool {
        let name = self.name.to_ascii_lowercase();
        VPN_NAMES.iter().any(|prefix| name.starts_with(prefix))
    }

    /// Its first address a VPN would use: IPv4, not loopback, link-local
    /// or carrier-grade NAT (Tailscale's 100.64/10, which is no exit).
    pub(crate) fn routable(&self) -> Option<Ipv4Addr> {
        self.addresses
            .iter()
            .filter_map(|a| a.parse::<Ipv4Addr>().ok())
            .find(|ip| {
                let [a, b, ..] = ip.octets();
                !ip.is_loopback()
                    && !ip.is_link_local()
                    && !ip.is_unspecified()
                    && !(a == 100 && (64..128).contains(&b))
            })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Leak {
    trackers_see: String,
    own: String,
    default: Option<String>,
    verdict: Option<String>,
    error: Option<String>,
    at: Option<Instant>,
}

pub(crate) struct Guard {
    file: PathBuf,
    pub(crate) config: Config,
    /// Whether qBittorrent runs on this computer, so its route and NAT-PMP
    /// are ours to see.
    local: bool,
    interfaces: Vec<Interface>,
    chosen: Option<Interface>,
    looked: Option<Instant>,
    /// qBittorrent is bound as the guard wants.
    bound: bool,
    mapped: Option<u16>,
    mapped_at: Option<Instant>,
    port_error: Option<String>,
    leak: Leak,
    leak_due: bool,
    /// The last check that finished found a leak: torrents stay stopped
    /// until one finds none, not merely until one fails to finish.
    leaked: bool,
    /// The SOCKS5 proxy answered the last time it was tried.
    proxy_up: bool,
    state: &'static str,
    since: Instant,
}

impl Guard {
    pub(crate) fn new(file: PathBuf, url: &str) -> Self {
        let rest = url.split("://").nth(1).unwrap_or(url);
        let host = rest.split(['/', ':']).next().unwrap_or("");
        // Riptide's own engine ("native") runs in this process.
        let local = url == "native"
            || rest.starts_with("[::1]")
            || host == "localhost"
            || host.starts_with("127.");
        Self {
            config: Config::load(&file),
            file,
            local,
            interfaces: Vec::new(),
            chosen: None,
            looked: None,
            bound: false,
            mapped: None,
            mapped_at: None,
            port_error: None,
            leak: Leak::default(),
            leak_due: true,
            leaked: false,
            proxy_up: false,
            state: "off",
            since: Instant::now(),
        }
    }

    /// Whether torrents must not start now: the kill switch is on and the
    /// guard has not seen the VPN carry them (down, leaking, not bound
    /// yet, or not looked yet).
    pub(crate) fn holds(&self) -> bool {
        self.config.enabled && self.config.kill_switch && self.state != "protected"
    }

    /// A message from a mod: `vpn = { enabled?, interface?, kill_switch?,
    /// port_method?, port?, gateway? }` or `leak_check = true`. Returns
    /// whether it was one.
    pub(crate) fn receive(&mut self, message: &Value) -> Result<bool, String> {
        if let Some(settings) = message.get("vpn") {
            let before = self.config.clone();
            self.config.merge(settings);
            if self.config.port_method != before.port_method
                || self.config.gateway != before.gateway
            {
                self.mapped = None;
                self.mapped_at = None;
                self.port_error = None;
            }
            self.looked = None;
            self.leak_due = true;
            self.config.save(&self.file)?;
            return Ok(true);
        }
        if message.get("leak_check").is_some() {
            self.leak_due = true;
            self.looked = None;
            return Ok(true);
        }
        Ok(false)
    }

    /// Watch, bind and stop or start what needs it. Returns a notice when
    /// the guard did something the user should hear of.
    pub(crate) fn tick(
        &mut self,
        client: &mut Client,
        data: &Maindata,
        api: Api,
    ) -> Option<(&'static str, String, String)> {
        if !self.config.enabled {
            self.set_state("off");
            return None;
        }
        let looked = self.looked.is_none_or(|at| at.elapsed() >= LOOK);
        if looked {
            self.looked = Some(Instant::now());
            if let Err(failure) = self.look(client) {
                tracing::debug!("vpn guard: {failure}");
            }
        }
        let socks = self.config.route == "socks";
        if socks && looked {
            self.proxy_up = proxy_answers(&self.config.proxy);
        }
        // Through a proxy there is no interface of ours: "up" is the proxy
        // answering.
        let up = if socks {
            self.proxy_up.then_some(Ipv4Addr::UNSPECIFIED)
        } else {
            self.chosen.as_ref().and_then(Interface::routable)
        };
        let mut notice = None;
        if let Some(address) = up {
            if !socks {
                self.forward(address);
            }
            if looked {
                // Only a binding made now counts: settings change, and
                // qBittorrent can lose its own.
                self.bound = false;
                if let Err(failure) = self.bind(client) {
                    tracing::debug!("vpn guard: binding: {failure}");
                }
            }
            let again = if self.leak.error.is_some() {
                LEAK_RETRY
            } else {
                LEAK
            };
            if self.leak_due || self.leak.at.is_some_and(|at| at.elapsed() >= again) {
                self.check_leak(data);
            }
            if self.leaked && self.config.kill_switch {
                notice = self.stop_all(client, data, api, "Leak: trackers see your own address");
                self.set_state("leak");
            } else {
                notice = self.resume(client, api).or(notice);
                self.set_state(if self.bound {
                    "protected"
                } else {
                    "binding"
                });
            }
        } else if self.config.kill_switch {
            self.bound = false;
            notice = self.stop_all(client, data, api, "The VPN is down");
            self.set_state("blocked");
        } else {
            self.bound = false;
            self.set_state("exposed");
        }
        notice
    }

    fn set_state(&mut self, state: &'static str) {
        if self.state != state {
            self.state = state;
            self.since = Instant::now();
        }
    }

    /// Read the interfaces qBittorrent can bind to, and the addresses of
    /// the chosen one (and of each that looks like a VPN), then whether
    /// qBittorrent is bound to it.
    fn look(&mut self, client: &mut Client) -> Result<(), Failure> {
        let list = client.get_json("app/networkInterfaceList")?;
        let mut interfaces = Vec::new();
        for item in list.as_array().into_iter().flatten() {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let id = item
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or(&name)
                .to_owned();
            let mut interface = Interface {
                id,
                name,
                addresses: Vec::new(),
            };
            if interface.looks_like_vpn() || interface.id == self.config.interface {
                let answer = client.get_json(&format!(
                    "app/networkInterfaceAddressList?iface={}",
                    interface.id
                ))?;
                interface.addresses = answer
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|a| a.as_str().map(str::to_owned))
                    .collect();
            }
            interfaces.push(interface);
        }
        self.chosen = if self.config.interface.is_empty() {
            interfaces
                .iter()
                .find(|i| i.looks_like_vpn() && i.routable().is_some())
                .cloned()
        } else {
            interfaces
                .iter()
                .find(|i| i.id == self.config.interface)
                .cloned()
        };
        // Named but gone: keep it chosen, so the binding holds and nothing
        // falls back to another interface.
        if self.chosen.is_none() && !self.config.interface.is_empty() {
            self.chosen = Some(Interface {
                id: self.config.interface.clone(),
                name: self.config.interface.clone(),
                addresses: Vec::new(),
            });
        }
        self.interfaces = interfaces;
        Ok(())
    }

    /// The listening port the guard wants, if any.
    fn port(&self) -> Option<u16> {
        match self.config.port_method.as_str() {
            "static" if self.config.port > 0 => Some(self.config.port),
            "natpmp" => self.mapped,
            _ => None,
        }
    }

    /// Bind qBittorrent to the chosen interface, UPnP and LSD off, and the
    /// forwarded port set, when its settings say otherwise.
    fn bind(&mut self, client: &mut Client) -> Result<(), Failure> {
        let mut want = if self.config.route == "socks" {
            let (host, port) = self
                .config
                .proxy
                .rsplit_once(':')
                .unwrap_or((self.config.proxy.as_str(), "1080"));
            json!({
                "proxy_type": "SOCKS5",
                "proxy_ip": host,
                "proxy_port": port.parse::<u16>().unwrap_or(1080),
                "proxy_peer_connections": true,
                "proxy_bittorrent": true,
                "proxy_hostname_lookup": true,
                // The interface route's binding goes: the proxy carries it.
                "current_network_interface": "",
                "current_interface_address": "",
                "upnp": false,
                "lsd": false,
            })
        } else {
            let Some(chosen) = &self.chosen else {
                return Ok(());
            };
            json!({
                "current_network_interface": chosen.id,
                "current_interface_address": "",
                "upnp": false,
                "lsd": false,
            })
        };
        let preferences = client.get_json("app/preferences")?;
        if self.config.route != "socks" {
            // The SOCKS5 route's proxy goes: the interface carries it.
            // qBittorrent 4.6 and later name the type; earlier ones number
            // it (2 and 4 are SOCKS5).
            match preferences.get("proxy_type") {
                Some(Value::String(kind)) if kind == "SOCKS5" => want["proxy_type"] = json!("None"),
                Some(Value::Number(kind)) if matches!(kind.as_i64(), Some(2 | 4)) => {
                    want["proxy_type"] = json!(-1);
                },
                _ => {},
            }
        }
        if let Some(port) = self.port() {
            want["listen_port"] = json!(port);
            want["random_port"] = json!(false);
        }
        let differs: serde_json::Map<String, Value> = want
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(key, value)| preferences.get(key.as_str()) != Some(value))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        if !differs.is_empty() {
            client.post_form("app/setPreferences", &[(
                "json",
                &Value::Object(differs).to_string(),
            )])?;
        }
        self.bound = true;
        Ok(())
    }

    /// Ask the gateway for the port again when the lease is due.
    fn forward(&mut self, address: Ipv4Addr) {
        if self.config.port_method != "natpmp"
            || self.mapped_at.is_some_and(|at| at.elapsed() < RENEW)
        {
            return;
        }
        self.mapped_at = Some(Instant::now());
        if !self.local {
            self.port_error = Some("NAT-PMP needs qBittorrent on this computer".to_owned());
            return;
        }
        let gateway = self
            .config
            .gateway
            .parse()
            .unwrap_or_else(|_| natpmp::guess_gateway(address));
        match natpmp::map(gateway, address, self.mapped.unwrap_or(0)) {
            Ok(port) => {
                if self.mapped != Some(port) {
                    // A new port: qBittorrent must listen on it.
                    self.looked = None;
                }
                self.mapped = Some(port);
                self.port_error = None;
            },
            Err(problem) => self.port_error = Some(problem),
        }
    }

    fn check_leak(&mut self, data: &Maindata) {
        self.leak_due = false;
        let trackers_see = data
            .server
            .get("last_external_address_v4")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        // Until a tracker has said, there is nothing to compare.
        let (own, error) = if trackers_see.is_empty() {
            (String::new(), None)
        } else {
            match leak::public_address() {
                Ok(address) => (address, None),
                Err(problem) => (String::new(), Some(problem)),
            }
        };
        let default = if self.local {
            leak::default_interface()
        } else {
            None
        };
        let vpn = self
            .chosen
            .as_ref()
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let verdict = match leak::verdict(&trackers_see, &own, &vpn, default.as_deref(), self.local)
        {
            leak::Verdict::Safe => "safe",
            leak::Verdict::FullTunnel => "full-tunnel",
            leak::Verdict::Leak => "leak",
            leak::Verdict::Unknown => "unknown",
        };
        // Fail closed: only a check that finishes clears a leak.
        match verdict {
            "leak" => self.leaked = true,
            "safe" | "full-tunnel" => self.leaked = false,
            _ => {},
        }
        self.leak = Leak {
            trackers_see,
            own,
            default,
            verdict: Some(verdict.to_owned()),
            error,
            at: Some(Instant::now()),
        };
    }

    /// Stop every running torrent, remembering which. Returns a notice the
    /// first time.
    fn stop_all(
        &mut self,
        client: &mut Client,
        data: &Maindata,
        api: Api,
        why: &str,
    ) -> Option<(&'static str, String, String)> {
        let running: Vec<String> = data
            .torrents
            .iter()
            .filter(|(_, fields)| {
                let state = fields.get("state").and_then(Value::as_str).unwrap_or("");
                !state.starts_with("stopped") && !state.starts_with("paused")
            })
            .map(|(hash, _)| hash.clone())
            .collect();
        if running.is_empty() {
            return None;
        }
        match actions::run(client, api, &Action::Stop(running.clone())) {
            Ok(_) => {
                for hash in running.iter() {
                    if !self.config.stopped.contains(hash) {
                        self.config.stopped.push(hash.clone());
                    }
                }
                let _ = self.config.save(&self.file);
                Some((
                    "error",
                    format!("{why}: torrents stopped"),
                    format!("{} stopped until it is back", running.len()),
                ))
            },
            Err(failure) => Some((
                "error",
                format!("{why}, and stopping failed"),
                failure.to_string(),
            )),
        }
    }

    /// Start what the kill switch stopped.
    fn resume(&mut self, client: &mut Client, api: Api) -> Option<(&'static str, String, String)> {
        if self.config.stopped.is_empty() || !self.bound {
            return None;
        }
        let hashes = std::mem::take(&mut self.config.stopped);
        let count = hashes.len();
        let result = actions::run(client, api, &Action::Start(hashes.clone()));
        match result {
            Ok(_) => {
                let _ = self.config.save(&self.file);
                Some((
                    "success",
                    "The VPN is back".to_owned(),
                    format!("{count} torrents started again"),
                ))
            },
            Err(failure) => {
                self.config.stopped = hashes;
                Some((
                    "error",
                    "The VPN is back, but starting failed".to_owned(),
                    failure.to_string(),
                ))
            },
        }
    }

    pub(crate) fn json(&self) -> Value {
        let chosen = self.chosen.as_ref();
        let address = chosen
            .and_then(Interface::routable)
            .map(|a| a.to_string())
            .unwrap_or_default();
        let interfaces: Vec<Value> = self
            .interfaces
            .iter()
            .map(|i| {
                json!({
                    "id": i.id,
                    "name": i.name,
                    "address": i.routable().map(|a| a.to_string()).unwrap_or_default(),
                    "vpn": i.looks_like_vpn() && i.routable().is_some(),
                })
            })
            .collect();
        let port_note = match (
            self.config.port_method.as_str(),
            self.port(),
            &self.port_error,
        ) {
            (_, _, Some(problem)) => problem.clone(),
            ("static", Some(port), _) => format!("Port {port}, reserved at the VPN"),
            ("static", None, _) => "Enter the port your VPN reserved for you".to_owned(),
            ("natpmp", Some(port), _) => {
                format!("Port {port} from the gateway, renewed every 45 s")
            },
            ("natpmp", None, _) => "Asking the gateway…".to_owned(),
            _ => "No port forwarded: fewer peers can reach you".to_owned(),
        };
        json!({
            "enabled": self.config.enabled,
            "state": self.state,
            "since": format::duration(i64::try_from(self.since.elapsed().as_secs()).unwrap_or(0)),
            "interface": if self.config.route == "socks" { format!("SOCKS5 {}", self.config.proxy) } else { chosen.map(|c| c.name.clone()).unwrap_or_default() },
            "route": self.config.route,
            "proxy": self.config.proxy,
            "automatic": self.config.interface.is_empty(),
            "address": address,
            "kill_switch": self.config.kill_switch,
            "port_method": self.config.port_method,
            "port": self.port(),
            "static_port": self.config.port,
            "port_note": port_note,
            "gateway": self.config.gateway,
            "stopped": self.config.stopped.len(),
            "same_machine": self.local,
            "interfaces": interfaces,
            "leak": {
                "verdict": self.leak.verdict,
                "trackers_see": self.leak.trackers_see,
                "own": self.leak.own,
                "default": self.leak.default,
                "error": self.leak.error,
                "checked": self.leak.at.map(|at| format!("{} ago", format::duration(i64::try_from(at.elapsed().as_secs()).unwrap_or(0)))),
            },
        })
    }
}

/// The interface this computer's default route leaves by.
#[cfg(feature = "native")]
pub(crate) fn default_route() -> Option<String> {
    leak::default_interface()
}

/// Whether a SOCKS5 proxy at `host:port` takes a connection within a
/// second: the guard's "up" on the SOCKS5 route.
fn proxy_answers(proxy: &str) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    let target = if proxy.contains(':') {
        proxy.to_owned()
    } else {
        format!("{proxy}:1080")
    };
    let Ok(mut addresses) = target.to_socket_addrs() else {
        return false;
    };
    addresses.any(|address| TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok())
}

#[cfg(test)]
mod tests;
