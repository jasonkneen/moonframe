//! Where a provider with the `http` capability may send requests: the
//! hosts its provider.toml names, and the ones a mod it names grants it
//! while the app runs (`app:allow-http`, for a server the user typed at
//! sign-in). The app keeps those grants for that provider, in that folder,
//! across launches: a provider of the same name from elsewhere starts with
//! none. A provider never picks a destination of its own.
//!
//! ```toml
//! capabilities = ["http"]
//!
//! [http]
//! hosts = ["api.example.com", "*.example.org"]
//! grants = ["signin"]   # the mods that may grant it more hosts, one at a time
//! local = false   # true: an allowed host may be on this machine or its network
//! ```
//!
//! Requests themselves, and the address checks behind them, are in
//! `http.rs` (the `http` feature). This part is always built, so a
//! manifest reads the same with or without the feature.

use {
    serde::Deserialize,
    std::{
        collections::{BTreeMap, BTreeSet},
        fs,
        path::{Path, PathBuf},
        sync::{Arc, Mutex, PoisonError},
    },
};

/// The capability's name, in provider.toml's `capabilities`.
pub const HTTP: &str = "http";

/// Most hosts a provider.toml may name, and a provider may be granted.
const MAX_HOSTS: usize = 64;
/// Longest host name (DNS's own limit).
const MAX_HOST: usize = 253;

/// What a provider with `http` and nowhere to go is told.
pub(crate) const NEEDS_HOSTS: &str = "`http` needs `[http]` with `hosts`, or `grants = [\"<mod>\"]` for the mods that may grant it hosts";

/// A provider's `[http]` table, checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HttpAccess {
    /// Host names, or `*.example.org` for any name under `example.org`
    /// (not `example.org` itself).
    pub hosts: Vec<String>,
    /// The mods that may grant it more hosts with `app:allow-http`.
    pub grants: Vec<String>,
    /// Whether an allowed host may be on this machine or a private network
    /// (and then be reached over plain http). Off, those are refused, by
    /// every address the host's name has, after every redirect.
    pub local: bool,
}

/// The table as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HttpFile {
    #[serde(default)]
    hosts: Vec<String>,
    #[serde(default)]
    grants: Vec<String>,
    #[serde(default)]
    local: bool,
}

impl HttpAccess {
    pub(crate) fn read(file: HttpFile) -> Result<Self, String> {
        if file.hosts.len() > MAX_HOSTS {
            return Err(format!("`[http] hosts` names at most {MAX_HOSTS} hosts"));
        }
        let hosts = file
            .hosts
            .iter()
            .map(|pattern| match pattern.strip_prefix("*.") {
                Some(domain) if domain.contains('.') && !domain.contains('*') => {
                    Ok(format!("*.{}", host_name(domain)?))
                },
                Some(_) => Err(format!(
                    "`[http] hosts`: `{pattern}` is too wide; a wildcard covers a domain, as `*.example.org`"
                )),
                None if pattern == "*" => Err(
                    "`[http] hosts`: `*` is too wide; a wildcard covers a domain, as `*.example.org`"
                        .to_owned(),
                ),
                None if pattern.contains(['*', '/', ':']) && !pattern.starts_with('[') => Err(
                    format!("`[http] hosts`: `{pattern}` is not a host name; write `example.org`"),
                ),
                None => host_name(pattern),
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|problem| {
                if problem.starts_with("`[http]") {
                    problem
                } else {
                    format!("`[http] hosts`: {problem}")
                }
            })?;
        if let Some(name) = file
            .grants
            .iter()
            .find(|name| !moonframe_core::entries::module_name(name))
        {
            return Err(format!(
                "`[http] grants` lists mods by name; `{name}` is not one"
            ));
        }
        if hosts.is_empty() && file.grants.is_empty() {
            return Err(NEEDS_HOSTS.to_owned());
        }
        Ok(Self {
            hosts,
            grants: file.grants,
            local: file.local,
        })
    }

    /// Whether provider.toml names `host`, a name as [`host_name`] gives it.
    pub fn covers(&self, host: &str) -> bool {
        self.hosts
            .iter()
            .any(|pattern| match pattern.strip_prefix("*.") {
                Some(domain) => host
                    .strip_suffix(domain)
                    .is_some_and(|sub| sub.len() > 1 && sub.ends_with('.')),
                None => pattern == host,
            })
    }
}

/// A host name as requests are matched against it: lower case, IDNA's
/// ASCII form, without a trailing dot. `text` may be a bare name, an IP
/// address, or an http(s) address, whose host is taken; never one with a
/// user name or password.
pub fn host_name(text: &str) -> Result<String, String> {
    let text = text.trim();
    let url = if text.contains("://") {
        text.to_owned()
    } else if text.contains(['/', '?', '#', '@']) || text.is_empty() {
        return Err(format!("`{text}` is not a host name"));
    } else {
        format!("https://{text}/")
    };
    let parsed = url::Url::parse(&url).map_err(|error| format!("`{text}`: {error}"))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(format!("`{text}` is not an http or https host"));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| format!("`{text}` has no host"))?
        .trim_end_matches('.')
        .to_owned();
    if host.is_empty() || host.len() > MAX_HOST {
        return Err(format!("`{text}` is not a host name"));
    }
    Ok(host)
}

/// Hosts mods granted providers, kept in a file of the app's (or only for
/// this run): shared by every running provider, so a grant or a revoke
/// counts from the next request on. Each provider's are kept with its
/// folder, and count only for a provider of that name in that folder.
#[derive(Clone, Default)]
pub struct HttpGrants {
    inner: Arc<Mutex<Granted>>,
}

#[derive(Default)]
struct Granted {
    file: Option<PathBuf>,
    providers: BTreeMap<String, Kept>,
}

/// One provider's grants.
#[derive(Clone, Debug, Default, serde::Serialize, Deserialize)]
struct Kept {
    folder: PathBuf,
    hosts: BTreeSet<String>,
}

impl std::fmt::Debug for HttpGrants {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpGrants").finish_non_exhaustive()
    }
}

impl HttpGrants {
    /// The grants kept in `file`, a JSON object of provider names and
    /// their folder and hosts. One that is missing is empty; one that
    /// cannot be read is set aside with a warning, and written afresh on
    /// the next grant.
    pub fn open(file: PathBuf) -> Self {
        let providers = match fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|error| {
                tracing::warn!(file = %file.display(), "http grants unreadable, starting empty: {error}");
                BTreeMap::new()
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => {
                tracing::warn!(file = %file.display(), "http grants unreadable, starting empty: {error}");
                BTreeMap::new()
            },
        };
        Self {
            inner: Arc::new(Mutex::new(Granted {
                file: Some(file),
                providers,
            })),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Granted> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The hosts granted `provider` in `folder`.
    fn kept<'a>(granted: &'a Granted, provider: &str, folder: &Path) -> Option<&'a Kept> {
        granted
            .providers
            .get(provider)
            .filter(|kept| kept.folder == folder)
    }

    /// Whether `provider`, in `folder`, was granted `host`, a name as
    /// [`host_name`] gives it.
    pub fn allows(&self, provider: &str, folder: &Path, host: &str) -> bool {
        Self::kept(&self.lock(), provider, folder).is_some_and(|kept| kept.hosts.contains(host))
    }

    /// The hosts `provider`, in `folder`, was granted.
    pub fn hosts(&self, provider: &str, folder: &Path) -> Vec<String> {
        Self::kept(&self.lock(), provider, folder)
            .map(|kept| kept.hosts.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Grants `provider`, in `folder`, the host `host` (as [`host_name`]
    /// gives it), or takes it back, and keeps the change. Grants kept for
    /// a provider of that name elsewhere are dropped.
    pub(crate) fn set(
        &self,
        provider: &str,
        folder: &Path,
        host: &str,
        allow: bool,
    ) -> Result<(), String> {
        let mut granted = self.lock();
        // Changed on a copy, which replaces the live grants only once it is
        // kept: a grant or a revoke that cannot be saved changes nothing.
        let mut providers = granted.providers.clone();
        let kept = providers.entry(provider.to_owned()).or_default();
        if kept.folder != folder {
            *kept = Kept {
                folder: folder.to_owned(),
                hosts: BTreeSet::new(),
            };
        }
        if allow {
            if kept.hosts.len() >= MAX_HOSTS && !kept.hosts.contains(host) {
                return Err(format!(
                    "`{provider}` already has {MAX_HOSTS} granted hosts"
                ));
            }
            kept.hosts.insert(host.to_owned());
        } else {
            kept.hosts.remove(host);
            if kept.hosts.is_empty() {
                providers.remove(provider);
            }
        }
        save(granted.file.as_deref(), &providers)?;
        granted.providers = providers;
        Ok(())
    }
}

/// Writes `providers` to `file`, replacing it whole; nothing to do with
/// no file.
fn save(file: Option<&Path>, providers: &BTreeMap<String, Kept>) -> Result<(), String> {
    let Some(file) = file else {
        return Ok(());
    };
    let text = serde_json::to_string_pretty(providers).map_err(|error| error.to_string())?;
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)
            .map_err(|error| format!("cannot make {}: {error}", dir.display()))?;
    }
    let written = file.with_extension("json.new");
    fs::write(&written, text)
        .and_then(|()| fs::rename(&written, file))
        .map_err(|error| format!("cannot keep http grants in {}: {error}", file.display()))
}

/// Whether `message` is one of `http`'s answers: the app's own (no mod's
/// name), with a top-level `http` key.
#[cfg_attr(not(feature = "wasm"), allow(dead_code))]
pub(crate) fn answer(message: &crate::Message) -> bool {
    message.from.is_empty()
        && matches!(&message.data, moonframe_core::Data::Map(fields) if fields.contains_key("http"))
}

/// Whether `message`, from a mod, looks like one of `http`'s `send`
/// answers: a provider with the capability never sees such a message, so
/// no mod can pass for a server.
#[cfg_attr(not(feature = "wasm"), allow(dead_code))]
pub(crate) fn forged(message: &crate::Message) -> bool {
    !message.from.is_empty()
        && matches!(&message.data, moonframe_core::Data::Map(fields) if fields.contains_key("http"))
}

impl crate::Providers {
    /// Grants the provider `provider` the host `host` for its `http`
    /// capability, or takes it back (`allow` false), for the mod `from`:
    /// only a mod its provider.toml names in `[http] grants` may, and, for
    /// an entry's provider, only one of its namespace. Answers the host as
    /// kept.
    pub fn allow_http(
        &self,
        from: &str,
        provider: &str,
        host: &str,
        allow: bool,
    ) -> Result<String, moonframe_core::Error> {
        let problem = |text: String| moonframe_core::Error::new(text);
        let (folder, manifest) = match self.found.get(provider) {
            Some((folder, Ok(manifest))) => (folder, manifest),
            Some((_, Err(error))) => {
                return Err(problem(format!("provider `{provider}`: {error}")));
            },
            None => return Err(problem(format!("there is no provider `{provider}`"))),
        };
        let grants = manifest
            .http
            .as_ref()
            .map(|access| access.grants.as_slice())
            .unwrap_or_default();
        if grants.is_empty() {
            return Err(problem(format!(
                "`{provider}` takes no granted hosts: its provider.toml needs `[http] grants = [\"<mod>\"]`"
            )));
        }
        if !grants
            .iter()
            .map(String::as_str)
            .collect::<crate::Mods>()
            .allows(from)
        {
            return Err(problem(format!(
                "only the mods `{provider}`'s `[http] grants` names may grant it a host, not `{from}`"
            )));
        }
        if let Some((namespace, _)) = provider.split_once(':')
            && from.split_once(':').map(|(theirs, _)| theirs) != Some(namespace)
        {
            return Err(problem(format!(
                "only a mod of `{namespace}` may grant `{provider}` a host"
            )));
        }
        let host = host_name(host).map_err(problem)?;
        self.options
            .http_grants
            .set(provider, folder, &host, allow)
            .map_err(problem)?;
        tracing::info!(provider, host, from, allow, "http grant");
        Ok(host)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
