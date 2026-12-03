//! Where a provider with the `tcp` capability may connect: the hosts (and
//! optional ports) its provider.toml names. By default every connection uses
//! TLS with verified certificates to public addresses only; `local = true`
//! allows this machine and private networks, and `plaintext = true` allows
//! unencrypted TCP to public hosts (for protocols with their own encryption,
//! such as MTProto).
//!
//! ```toml
//! capabilities = ["tcp"]
//!
//! [tcp]
//! hosts = ["irc.libera.chat", "*.telegram.org"]
//! ports = [443, 6697]
//! local = false
//! plaintext = false
//! ```
//!
//! Connections themselves live in `tcp.rs` (the `tcp` feature). This module is
//! always built, so a manifest reads the same with or without the feature.

use serde::Deserialize;

/// The capability's name, in provider.toml's `capabilities`.
pub const TCP: &str = "tcp";

/// Most hosts a provider.toml may name.
const MAX_HOSTS: usize = 64;
/// Most ports a provider.toml may list.
const MAX_PORTS: usize = 64;

/// What a provider with `tcp` and no hosts is told.
pub(crate) const NEEDS_HOSTS: &str = "`tcp` needs `[tcp]` with `hosts`";

/// A provider's `[tcp]` table, checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TcpAccess {
    /// Host names, IP addresses, or `*.example.org` for any name under
    /// `example.org` (not `example.org` itself).
    pub hosts: Vec<String>,
    /// Allowed destination ports; empty means any port from 1 to 65535.
    pub ports: Vec<u16>,
    /// Whether an allowed host may resolve to this machine or a private network.
    pub local: bool,
    /// Whether unencrypted TCP (`tls = false`) may connect to public internet
    /// addresses. Plain TCP to local/private addresses is allowed whenever
    /// `local = true`.
    pub plaintext: bool,
}

/// The table as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TcpFile {
    #[serde(default)]
    hosts: Vec<String>,
    #[serde(default)]
    ports: Vec<u16>,
    #[serde(default)]
    local: bool,
    #[serde(default)]
    plaintext: bool,
}

impl TcpAccess {
    pub(crate) fn read(file: TcpFile) -> Result<Self, String> {
        if file.hosts.len() > MAX_HOSTS {
            return Err(format!("`[tcp] hosts` names at most {MAX_HOSTS} hosts"));
        }
        if file.ports.len() > MAX_PORTS {
            return Err(format!("`[tcp] ports` names at most {MAX_PORTS} ports"));
        }
        if file.ports.contains(&0) {
            return Err("`[tcp] ports`: port 0 is not allowed".to_owned());
        }
        let hosts = file
            .hosts
            .iter()
            .map(|pattern| match pattern.strip_prefix("*.") {
                Some(domain) if domain.contains('.') && !domain.contains('*') => {
                    Ok(format!("*.{}", crate::host_name(domain)?))
                },
                Some(_) => Err(format!(
                    "`[tcp] hosts`: `{pattern}` is too wide; a wildcard covers a domain, as `*.example.org`"
                )),
                None if pattern == "*" => Err(
                    "`[tcp] hosts`: `*` is too wide; a wildcard covers a domain, as `*.example.org`"
                        .to_owned(),
                ),
                None if pattern.contains(['*', '/', ':']) && !pattern.starts_with('[') => Err(
                    format!("`[tcp] hosts`: `{pattern}` is not a host name; write `example.org`"),
                ),
                None => crate::host_name(pattern),
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|problem| {
                if problem.starts_with("`[tcp]") {
                    problem
                } else {
                    format!("`[tcp] hosts`: {problem}")
                }
            })?;
        if hosts.is_empty() {
            return Err(NEEDS_HOSTS.to_owned());
        }
        Ok(Self {
            hosts,
            ports: file.ports,
            local: file.local,
            plaintext: file.plaintext,
        })
    }

    /// Whether provider.toml names `host`, as [`crate::host_name`] gives it.
    pub fn covers_host(&self, host: &str) -> bool {
        self.hosts
            .iter()
            .any(|pattern| match pattern.strip_prefix("*.") {
                Some(domain) => host
                    .strip_suffix(domain)
                    .is_some_and(|sub| sub.len() > 1 && sub.ends_with('.')),
                None => pattern == host,
            })
    }

    /// Whether `port` is permitted by `[tcp] ports`.
    pub fn allows_port(&self, port: u16) -> bool {
        port != 0 && (self.ports.is_empty() || self.ports.contains(&port))
    }
}

/// Whether `message` is one of `tcp`'s answers: the app's own (no mod's name),
/// with a top-level `tcp` key.
#[cfg_attr(not(feature = "wasm"), allow(dead_code))]
pub(crate) fn answer(message: &crate::Message) -> bool {
    message.from.is_empty()
        && matches!(&message.data, moonframe_core::Data::Map(fields) if fields.contains_key(TCP))
}

/// Whether `message`, from a mod, looks like one of `tcp`'s answers: a
/// provider with `tcp` never sees such a message, so no mod can spoof a peer.
#[cfg_attr(not(feature = "wasm"), allow(dead_code))]
pub(crate) fn forged(message: &crate::Message) -> bool {
    !message.from.is_empty()
        && matches!(&message.data, moonframe_core::Data::Map(fields) if fields.contains_key(TCP))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use {crate::Manifest, std::fs};

    fn load(toml: &str) -> Result<Manifest, moonframe_core::Error> {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("provider.toml"), toml).unwrap();
        fs::write(dir.path().join("provider.wasm"), "").unwrap();
        Manifest::load("net", dir.path())
    }

    #[test]
    fn manifest_accepts_hosts_ports_and_flags() {
        let manifest = load(
            "kind = 'wasm'\ncapabilities = ['tcp']\n\
             [tcp]\nhosts = ['IRC.Libera.Chat', '*.telegram.org', '149.154.167.50']\n\
             ports = [443, 6697]\nlocal = true\nplaintext = true\n",
        )
        .unwrap();
        let tcp = manifest.tcp.unwrap();
        assert_eq!(tcp.hosts, [
            "irc.libera.chat",
            "*.telegram.org",
            "149.154.167.50"
        ]);
        assert_eq!(tcp.ports, [443, 6697]);
        assert!(tcp.local);
        assert!(tcp.plaintext);
        assert!(tcp.covers_host("irc.libera.chat"));
        assert!(tcp.covers_host("dc2.telegram.org"));
        assert!(!tcp.covers_host("telegram.org"));
        assert!(tcp.allows_port(443));
        assert!(!tcp.allows_port(80));
        assert!(!tcp.allows_port(0));
    }

    #[test]
    fn manifest_refuses_bad_tcp_tables() {
        assert!(load("kind = 'wasm'\ncapabilities = ['tcp']\n").is_err());
        assert!(load("kind = 'wasm'\n[tcp]\nhosts = ['example.org']\n").is_err());
        assert!(load("kind = 'wasm'\ncapabilities = ['tcp']\n[tcp]\nhosts = ['*']\n").is_err());
        assert!(load("kind = 'wasm'\ncapabilities = ['tcp']\n[tcp]\nhosts = ['*.org']\n").is_err());
        assert!(
            load("kind = 'wasm'\ncapabilities = ['tcp']\n[tcp]\nhosts = ['example.org']\nports = [0]\n")
                .is_err()
        );
    }
}
