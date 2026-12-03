//! The guard's settings and what it stopped, kept in a JSON file so a
//! relaunch neither forgets the VPN nor resumes torrents the guard holds.

use {
    serde_json::{Value, json},
    std::{env, fs, path::PathBuf},
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Config {
    /// The guard is on: qBittorrent is bound to the VPN and watched.
    pub enabled: bool,
    /// The interface to bind to; empty picks the first that looks like a
    /// VPN (utun, wg, tun, ppp, ipsec) with a routable IPv4 address.
    pub interface: String,
    /// Stop every torrent while the VPN is down.
    pub kill_switch: bool,
    /// `static` (a port the VPN reserved, as AirVPN does), `natpmp` (asked
    /// of the VPN's gateway, as ProtonVPN does) or `none`.
    pub port_method: String,
    /// The static port; 0 leaves qBittorrent's own.
    pub port: u16,
    /// The NAT-PMP gateway; empty: the VPN address with a last part of 1.
    pub gateway: String,
    /// `interface` (bind to a VPN's interface) or `socks` (send everything
    /// through a SOCKS5 proxy: a WireGuard tunnel in user space such as
    /// wireproxy, or a VPN's own proxy).
    pub route: String,
    /// The proxy, `host:port`.
    pub proxy: String,
    /// Torrents the kill switch stopped, to start again when the VPN is
    /// back (and only those).
    pub stopped: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            interface: String::new(),
            kill_switch: true,
            port_method: "static".to_owned(),
            port: 0,
            gateway: String::new(),
            route: "interface".to_owned(),
            proxy: String::new(),
            stopped: Vec::new(),
        }
    }
}

impl Config {
    pub(crate) fn from_json(value: &Value) -> Self {
        let mut config = Self::default();
        config.merge(value);
        if let Some(stopped) = value.get("stopped").and_then(Value::as_array) {
            config.stopped = stopped
                .iter()
                .filter_map(|h| h.as_str().map(str::to_owned))
                .collect();
        }
        config
    }

    /// Take the fields a message or the file sets; the others stay.
    pub(crate) fn merge(&mut self, value: &Value) {
        if let Some(enabled) = value.get("enabled").and_then(Value::as_bool) {
            self.enabled = enabled;
        }
        if let Some(interface) = value.get("interface").and_then(Value::as_str) {
            self.interface = interface.to_owned();
        }
        if let Some(kill) = value.get("kill_switch").and_then(Value::as_bool) {
            self.kill_switch = kill;
        }
        if let Some(method) = value.get("port_method").and_then(Value::as_str)
            && matches!(method, "static" | "natpmp" | "none")
        {
            self.port_method = method.to_owned();
        }
        match value.get("port") {
            Some(Value::Number(port)) => {
                self.port = port
                    .as_u64()
                    .and_then(|p| u16::try_from(p).ok())
                    .unwrap_or(self.port)
            },
            Some(Value::String(port)) => self.port = port.trim().parse().unwrap_or(self.port),
            _ => {},
        }
        if let Some(route) = value.get("route").and_then(Value::as_str)
            && matches!(route, "interface" | "socks")
        {
            self.route = route.to_owned();
        }
        if let Some(proxy) = value.get("proxy").and_then(Value::as_str) {
            self.proxy = proxy.trim().to_owned();
        }
        if let Some(gateway) = value.get("gateway").and_then(Value::as_str) {
            self.gateway = gateway.trim().to_owned();
        }
    }

    pub(crate) fn json(&self) -> Value {
        json!({
            "enabled": self.enabled,
            "interface": self.interface,
            "kill_switch": self.kill_switch,
            "port_method": self.port_method,
            "port": self.port,
            "gateway": self.gateway,
            "route": self.route,
            "proxy": self.proxy,
            "stopped": self.stopped,
        })
    }

    pub(crate) fn load(file: &PathBuf) -> Self {
        fs::read_to_string(file)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .map(|value| Self::from_json(&value))
            .unwrap_or_default()
    }

    pub(crate) fn save(&self, file: &PathBuf) -> Result<(), String> {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder).map_err(|error| error.to_string())?;
        }
        let text = serde_json::to_string_pretty(&self.json()).map_err(|error| error.to_string())?;
        let temporary = file.with_extension("json.tmp");
        fs::write(&temporary, text).map_err(|error| error.to_string())?;
        fs::rename(&temporary, file).map_err(|error| error.to_string())
    }
}

/// `$XDG_DATA_HOME/moonframe/<profile>/riptide-vpn.json`, by default under
/// `~/.local/share`; `RIPTIDE_VPN_FILE` names another (tests).
pub(crate) fn file() -> PathBuf {
    if let Some(path) = env::var_os("RIPTIDE_VPN_FILE") {
        return PathBuf::from(path);
    }
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| {
            let home = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE"));
            PathBuf::from(home.unwrap_or_default()).join(".local/share")
        });
    let profile = moonframe_providers::profile()
        .map(|name| name.to_string())
        .or_else(|| env::var("MOONFRAME_PROFILE").ok())
        .unwrap_or_else(|| "riptide".to_owned());
    let folder: String = profile
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    data.join("moonframe").join(folder).join("riptide-vpn.json")
}
