//! Where a request may connect, checked as each connection is made (the
//! first and after every redirect): its host must be one the provider may
//! reach, and every address the host's name has must be on the public
//! internet, unless `[http] local = true`. Plain http goes only to this
//! machine and its network, so nothing the provider sends crosses the
//! internet unencrypted. The addresses connected to are the ones checked,
//! so a name that changes its answer between a check and the connection
//! (DNS rebinding) gains nothing.

use {
    crate::{HttpAccess, HttpGrants},
    std::{fmt, net::IpAddr, sync::Arc},
    ureq::{
        config::Config,
        http::Uri,
        unversioned::{
            resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
            transport::NextTimeout,
        },
    },
};

/// What one provider may reach.
pub(super) struct Reach {
    pub(super) provider: String,
    /// Its folder: grants count for a provider of its name there alone.
    pub(super) folder: std::path::PathBuf,
    pub(super) access: HttpAccess,
    pub(super) grants: HttpGrants,
    /// Whether an address is on the public internet; tests count this
    /// machine as public, to stand in for a server out there.
    pub(super) public: fn(IpAddr) -> bool,
    /// Names looked up here rather than in DNS, for tests.
    #[cfg(test)]
    pub(super) names: std::collections::BTreeMap<String, Vec<IpAddr>>,
}

/// A request the guard refused, with why.
#[derive(Debug)]
pub(super) struct Refused(pub(super) String);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

impl Reach {
    /// Whether the provider may reach `host`, a name as
    /// [`crate::host_name`] gives it.
    pub(super) fn allows_host(&self, host: &str) -> bool {
        self.access.covers(host)
            || (!self.access.grants.is_empty()
                && self.grants.allows(&self.provider, &self.folder, host))
    }

    /// Why `host` may not be reached at `ip`, if it may not: off the
    /// public internet without `local`, or public over plain http.
    pub(super) fn refuses_address(&self, host: &str, ip: IpAddr, https: bool) -> Option<String> {
        if !(self.public)(ip) && !self.access.local {
            return Some(format!(
                "`{host}` is on this machine or a private network; `[http] local = true` allows that"
            ));
        }
        if !https && moonframe_core::public_address(ip) {
            return Some(format!(
                "`{host}` is on the internet: use https (plain http is for this machine and its network)"
            ));
        }
        None
    }
}

impl Reach {
    /// The addresses of `name` (a host name or IP address, without
    /// brackets), looked up on a thread of its own so a lookup that never
    /// answers is given up after `wait`. A websocket's connection is made
    /// to one of these, once each is checked.
    pub(super) fn look_up(
        &self,
        name: &str,
        port: u16,
        wait: std::time::Duration,
    ) -> Result<Vec<std::net::SocketAddr>, String> {
        #[cfg(test)]
        if let Some(addresses) = self.names.get(name) {
            return Ok(addresses
                .iter()
                .map(|ip| std::net::SocketAddr::new(*ip, port))
                .collect());
        }
        let (found, find) = std::sync::mpsc::channel();
        let target = (name.to_owned(), port);
        std::thread::Builder::new()
            .name("provider-lookup".to_owned())
            .spawn(move || {
                let addresses = std::net::ToSocketAddrs::to_socket_addrs(&target)
                    .map(Iterator::collect::<Vec<_>>);
                let _ = found.send(addresses);
            })
            .map_err(|error| format!("cannot look `{name}` up: {error}"))?;
        match find.recv_timeout(wait) {
            Ok(Ok(addresses)) if !addresses.is_empty() => Ok(addresses),
            Ok(Ok(_)) => Err(format!("`{name}` has no address")),
            Ok(Err(error)) => Err(format!("cannot look `{name}` up: {error}")),
            Err(_) => Err(format!("looking `{name}` up timed out")),
        }
    }
}

/// The resolver every connection of a provider's requests goes through.
#[derive(Clone)]
pub(super) struct Guard(pub(super) Arc<Reach>);

impl fmt::Debug for Guard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Guard").field(&self.0.provider).finish()
    }
}

impl Resolver for Guard {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let refuse = |why: String| ureq::Error::Other(Box::new(Refused(why)));
        let host = uri
            .host()
            .map(|host| host.trim_end_matches('.').to_ascii_lowercase())
            .ok_or_else(|| refuse("the address has no host".to_owned()))?;
        if !self.0.allows_host(&host) {
            return Err(refuse(format!(
                "`{host}` is not among the hosts this provider may reach"
            )));
        }
        let https = uri.scheme_str() == Some("https");
        let found = self.look_up(uri, config, timeout)?;
        for address in found.iter() {
            if let Some(why) = self.0.refuses_address(&host, address.ip(), https) {
                tracing::debug!(provider = %self.0.provider, host, "http refused an address");
                return Err(refuse(why));
            }
        }
        Ok(found)
    }
}

impl Guard {
    #[cfg(not(test))]
    fn look_up(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        DefaultResolver::default().resolve(uri, config, timeout)
    }

    /// The test's own names first, then this machine's lookup.
    #[cfg(test)]
    fn look_up(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let Some(addresses) = uri.host().and_then(|host| self.0.names.get(host)) else {
            return DefaultResolver::default().resolve(uri, config, timeout);
        };
        let port = uri
            .port_u16()
            .unwrap_or(if uri.scheme_str() == Some("https") {
                443
            } else {
                80
            });
        let mut found = self.empty();
        for ip in addresses {
            found.push(std::net::SocketAddr::new(*ip, port));
        }
        Ok(found)
    }
}
