//! The leak check: which address trackers see qBittorrent at, against the
//! address this computer's default route shows the internet. When the VPN
//! carries everything (a full tunnel) they are the same and that is fine;
//! when it carries only some traffic, trackers must not see the second.

use std::{process::Command, time::Duration};

/// This computer's public IPv4 address as its default route shows it.
pub(crate) fn public_address() -> Result<String, String> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(8)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut response = agent
        .get("https://api.ipify.org")
        .call()
        .map_err(|error| format!("cannot ask api.ipify.org: {error}"))?;
    let text = response
        .body_mut()
        .with_config()
        .limit(256)
        .read_to_string()
        .map_err(|error| error.to_string())?;
    let text = text.trim();
    if text.parse::<std::net::IpAddr>().is_ok() {
        Ok(text.to_owned())
    } else {
        Err("api.ipify.org gave no address".to_owned())
    }
}

/// The interface the default route leaves by, on this computer.
pub(crate) fn default_interface() -> Option<String> {
    if cfg!(target_os = "macos") {
        let output = Command::new("/sbin/route")
            .args(["-n", "get", "default"])
            .output()
            .ok()?;
        parse_route(&String::from_utf8_lossy(&output.stdout))
    } else if cfg!(target_os = "linux") {
        let output = Command::new("ip")
            .args(["route", "show", "default"])
            .output()
            .ok()?;
        parse_ip_route(&String::from_utf8_lossy(&output.stdout))
    } else {
        None
    }
}

/// `interface: utun4` in `route -n get default`.
pub(crate) fn parse_route(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.trim().strip_prefix("interface:"))
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// `default via 10.0.0.1 dev wg0 ...` in `ip route show default`.
pub(crate) fn parse_ip_route(text: &str) -> Option<String> {
    let mut words = text.split_whitespace();
    while let Some(word) = words.next() {
        if word == "dev" {
            return words.next().map(str::to_owned);
        }
    }
    None
}

/// What the check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Trackers see an address other than this computer's own.
    Safe,
    /// The VPN carries all traffic, so both are the VPN's.
    FullTunnel,
    /// Trackers see this computer's own address: the VPN is bypassed.
    Leak,
    /// Not known yet: trackers have not answered, or qBittorrent runs on
    /// another machine whose route this one cannot see.
    Unknown,
}

pub(crate) fn verdict(
    trackers_see: &str,
    own: &str,
    vpn: &str,
    default: Option<&str>,
    local: bool,
) -> Verdict {
    if trackers_see.is_empty() || own.is_empty() || !local {
        return Verdict::Unknown;
    }
    if default == Some(vpn) {
        return Verdict::FullTunnel;
    }
    if trackers_see == own {
        Verdict::Leak
    } else {
        Verdict::Safe
    }
}
