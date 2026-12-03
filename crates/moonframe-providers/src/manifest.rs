//! `provider.toml`: what a provider is, how often it ticks, and what it may
//! ask the host for.
//!
//! ```toml
//! kind = "wasm"            # or "process" with `command = ["bash", "herdr.sh"]`,
//!                          # or "socket" with `socket = "/tmp/engine.sock"`: a
//!                          # program that runs on its own,
//!                          # or "native": the Rust one the app built in
//!                          # under this folder's name, or "static" with
//!                          # `file = "sample.json"`: that file, published
//! interval = 1.0           # seconds between ticks (wasm)
//! capabilities = ["system"]
//! publish = "latest"       # keep only the newest, for readings that repeat
//! urgent = ["stop"]        # messages that jump the queue (process, socket)
//! latest = ["exposure"]    # messages the next of that name replaces (same)
//! stop-grace = 2.0         # seconds a process has once stdin closes
//! restart = "on-failure"   # start a process again when it goes by itself
//!
//! [settings]               # handed to the provider's `start`
//! history = 16
//!
//! [http]                   # with `capabilities = ["http"]` (http_access.rs)
//! hosts = ["api.example.com"]
//! ```

use {
    moonframe_core::Error,
    serde::Deserialize,
    std::{fs, path::Path, time::Duration},
};

/// A wasm provider's prebuilt component, which ships in its folder.
pub const PREBUILT: &str = "provider.wasm";

const MIN_INTERVAL: f64 = 0.1;
const MAX_INTERVAL: f64 = 3600.0;
/// How long a process has once its stdin closes, unless it says.
const STOP_GRACE: f64 = 0.25;
const MAX_STOP_GRACE: f64 = 30.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub kind: Kind,
    /// When it starts.
    pub start: Start,
    pub interval: Duration,
    pub capabilities: Vec<Capability>,
    /// The `[settings]` table, as JSON for the provider's `start`.
    pub settings: serde_json::Value,
    /// What becomes of a publish the app has not got to yet.
    pub publish: Publish,
    /// Messages that jump the queue, by name (process and socket).
    pub urgent: Vec<String>,
    /// Messages the next of that name replaces while waiting (the same).
    pub latest: Vec<String>,
    /// How long a process has to leave once its stdin closes.
    pub stop_grace: Duration,
    /// Whether a process that goes by itself starts again.
    pub restart: Restart,
    /// Where the `http` capability may reach: its `[http]` table.
    pub http: Option<crate::HttpAccess>,
    /// Which mods and paths the `files` capability may access: its `[files]`.
    pub files: Option<crate::FileAccess>,
    /// Where the `tcp` capability may connect: its `[tcp]` table.
    pub tcp: Option<crate::TcpAccess>,
    /// Which commands the `exec` capability may run: its `[exec]` table.
    pub exec: Option<crate::ExecAccess>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A Rust crate in the folder, built to a WebAssembly component.
    Wasm,
    /// A command run in the folder.
    Process { command: Vec<String> },
    /// A program that runs on its own, reached over a Unix socket.
    Socket { path: String },
    /// Rust the app was built with, registered under the folder's name.
    Native,
    /// A JSON file in the folder, published as it is: no code runs.
    Static { file: String },
}

/// When a provider starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Start {
    /// Once something wants it: a view reads `app.<name>`, a mod hears its
    /// topic, or a mod sends it a message. The default, so an app pays for
    /// none it doesn't use.
    #[default]
    OnDemand,
    /// With the app, whether or not anything reads it yet.
    Always,
}

/// What becomes of a publish the app has not got to yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Publish {
    /// It is delivered, each in turn: mods that hear the provider's topic
    /// see every one.
    #[default]
    All,
    /// The next replaces it: however fast the provider publishes, the app
    /// only ever has the newest to handle. For readings, where only the
    /// last one matters.
    Latest,
}

/// Whether a process that goes by itself starts again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Restart {
    /// It stays gone, with its problem shown, until `app:restart` or a
    /// reload.
    #[default]
    Never,
    /// It starts again, waiting longer each time it goes soon after
    /// starting.
    OnFailure,
}

/// What a wasm provider may ask the host for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Capability {
    // keep-sorted start
    /// External commands listed in `[exec] commands`.
    Exec,
    /// Files the user picked, or paths declared in `[files]`.
    Files,
    /// One the embedding host registered, by its name.
    Host(String),
    /// Requests to the hosts its `[http]` table allows.
    Http,
    /// Its own sign-in secrets, in the system's keyring.
    Secrets,
    /// Its own data, kept on this computer.
    Storage,
    /// This machine's CPU, memory, and network load.
    System,
    /// Raw or TLS TCP sockets to hosts listed in `[tcp]`.
    Tcp,
    // keep-sorted end
}

impl Capability {
    pub fn name(&self) -> &str {
        match self {
            Self::System => "system",
            Self::Exec => crate::exec_access::EXEC,
            Self::Files => "files",
            Self::Http => crate::http_access::HTTP,
            Self::Secrets => "secrets",
            Self::Storage => "storage",
            Self::Tcp => crate::tcp_access::TCP,
            Self::Host(name) => name,
        }
    }
}

/// The file as written, checked into a [`Manifest`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct File {
    kind: String,
    #[serde(default)]
    start: Start,
    #[serde(default)]
    command: Vec<String>,
    file: Option<String>,
    socket: Option<String>,
    interval: Option<f64>,
    #[serde(default)]
    publish: Publish,
    #[serde(default)]
    urgent: Vec<String>,
    #[serde(default)]
    latest: Vec<String>,
    stop_grace: Option<f64>,
    #[serde(default)]
    restart: Restart,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    settings: toml::Table,
    http: Option<crate::http_access::HttpFile>,
    files: Option<crate::file_access::FilesFile>,
    tcp: Option<crate::tcp_access::TcpFile>,
    exec: Option<crate::exec_access::ExecFile>,
}

impl Manifest {
    pub fn load(name: &str, dir: &Path) -> Result<Self, Error> {
        Self::load_with(name, dir, &crate::Capabilities::default())
    }

    pub fn load_with(
        name: &str,
        dir: &Path,
        registry: &crate::Capabilities,
    ) -> Result<Self, Error> {
        Self::load_known(name, dir, &|capability| registry.contains(capability))
    }

    /// Reads it, knowing only the names of the host's capabilities (and
    /// Moonframe's own), as a check run outside the host does.
    pub fn load_declared(name: &str, dir: &Path, capabilities: &[&str]) -> Result<Self, Error> {
        Self::load_known(name, dir, &|capability| {
            crate::BUILTIN.contains(&capability)
                || capabilities.contains(&capability)
                || crate::MOONFRAME_CAPABILITIES.contains(&capability)
        })
    }

    fn load_known(name: &str, dir: &Path, known: &dyn Fn(&str) -> bool) -> Result<Self, Error> {
        let problem = Error::new;
        if !moonframe_core::entries::module_name(name) {
            return Err(problem(
                "use a-z, 0-9, - and _ in provider names".to_owned(),
            ));
        }
        let path = dir.join("provider.toml");
        let text = fs::read_to_string(&path)
            .map_err(|error| problem(format!("cannot read {}: {error}", path.display())))?;
        let file: File = toml::from_str(&text).map_err(|error| problem(error.to_string()))?;
        for capability in &file.capabilities {
            if !known(capability) {
                return Err(problem(format!("unknown capability `{capability}`")));
            }
        }
        let kind = match (file.kind.as_str(), file.command.is_empty()) {
            ("wasm", true) => Kind::Wasm,
            ("wasm", false) => {
                return Err(problem("a wasm provider takes no `command`".to_owned()));
            },
            ("process", false) => Kind::Process {
                command: file.command,
            },
            ("process", true) => {
                return Err(problem("a process provider needs a `command`".to_owned()));
            },
            ("native", true) => Kind::Native,
            ("native", false) => {
                return Err(problem("a native provider takes no `command`".to_owned()));
            },
            ("static", true) => Kind::Static {
                file: file
                    .file
                    .clone()
                    .ok_or_else(|| problem("a static provider needs a `file`".to_owned()))?,
            },
            ("static", false) => {
                return Err(problem("a static provider takes no `command`".to_owned()));
            },
            ("socket", true) => Kind::Socket {
                path: file
                    .socket
                    .clone()
                    .filter(|path| !path.is_empty())
                    .ok_or_else(|| problem("a socket provider needs a `socket`".to_owned()))?,
            },
            ("socket", false) => {
                return Err(problem("a socket provider takes no `command`".to_owned()));
            },
            (other, _) => {
                return Err(problem(format!(
                    "unknown kind `{other}`; expected wasm, process, socket, native or static"
                )));
            },
        };
        match &kind {
            Kind::Static { file: name } => {
                // A name in the folder: never a path out of it.
                if name.is_empty()
                    || name.starts_with('.')
                    || name.contains(['/', '\\'])
                    || Path::new(name).is_absolute()
                {
                    return Err(problem(format!(
                        "`file` is a file name in the provider's folder, not `{name}`"
                    )));
                }
                // Never a link: it could reach any file the user can read, and
                // a static provider is installed without asking.
                match fs::symlink_metadata(dir.join(name)) {
                    Ok(meta) if meta.is_file() => {},
                    Ok(meta) if meta.file_type().is_symlink() => {
                        return Err(problem(format!(
                            "{name} is a link; a static provider publishes a file of its own"
                        )));
                    },
                    _ => {
                        return Err(problem(format!("there is no {name} beside provider.toml")));
                    },
                }
                if file.interval.is_some() {
                    return Err(problem(
                        "a static provider publishes its file as it changes; it takes no `interval`"
                            .to_owned(),
                    ));
                }
            },
            _ if file.file.is_some() => {
                return Err(problem("only a static provider takes a `file`".to_owned()));
            },
            _ => {},
        }
        if file.socket.is_some() && !matches!(kind, Kind::Socket { .. }) {
            return Err(problem(
                "only a socket provider takes a `socket`".to_owned(),
            ));
        }
        if !matches!(kind, Kind::Process { .. } | Kind::Socket { .. })
            && !(file.urgent.is_empty() && file.latest.is_empty())
        {
            return Err(problem(
                "`urgent` and `latest` are for process and socket providers".to_owned(),
            ));
        }
        if matches!(kind, Kind::Static { .. }) && file.publish != Publish::All {
            return Err(problem(
                "a static provider publishes its file; it takes no `publish`".to_owned(),
            ));
        }
        if file.stop_grace.is_some() && !matches!(kind, Kind::Process { .. }) {
            return Err(problem(
                "only a process provider takes a `stop-grace`".to_owned(),
            ));
        }
        if file.restart != Restart::Never && !matches!(kind, Kind::Process { .. }) {
            return Err(problem(
                "only a process provider takes a `restart`".to_owned(),
            ));
        }
        let stop_grace = file.stop_grace.unwrap_or(STOP_GRACE);
        if !(0.0..=MAX_STOP_GRACE).contains(&stop_grace) {
            return Err(problem(format!(
                "`stop-grace` is 0 to {MAX_STOP_GRACE} seconds"
            )));
        }
        if kind == Kind::Wasm && !dir.join(PREBUILT).is_file() && !dir.join("Cargo.toml").is_file()
        {
            return Err(problem(format!(
                "a wasm provider needs a {PREBUILT}, or a Cargo.toml to build one, beside provider.toml"
            )));
        }
        // A native provider has the user's access anyway; it may still
        // declare what a portable one asks for, as its wasm build does.
        if !matches!(kind, Kind::Wasm | Kind::Native) && !file.capabilities.is_empty() {
            return Err(problem(
                "capabilities are for wasm and native providers; the others have the user's own access"
                    .to_owned(),
            ));
        }
        let interval = file.interval.unwrap_or(1.0);
        if !(MIN_INTERVAL..=MAX_INTERVAL).contains(&interval) {
            return Err(problem(format!(
                "`interval` is {MIN_INTERVAL} to {MAX_INTERVAL} seconds"
            )));
        }
        let declares_http = file
            .capabilities
            .iter()
            .any(|name| name == crate::http_access::HTTP);
        let http = match file.http {
            Some(table) if declares_http => Some(crate::HttpAccess::read(table).map_err(problem)?),
            Some(_) => {
                return Err(problem(
                    "`[http]` is for a provider with `capabilities = [\"http\"]`".to_owned(),
                ));
            },
            None if declares_http => {
                return Err(problem(crate::http_access::NEEDS_HOSTS.to_owned()));
            },
            None => None,
        };
        let declares_files = file.capabilities.iter().any(|name| name == "files");
        let files = match file.files {
            Some(table) if declares_files => Some(crate::FileAccess::read(table).map_err(problem)?),
            Some(_) => {
                return Err(problem(
                    "`[files]` is for a provider with `capabilities = [\"files\"]`".to_owned(),
                ));
            },
            None if declares_files => {
                return Err(problem(crate::file_access::NEEDS_GRANTS.to_owned()));
            },
            None => None,
        };
        let declares_tcp = file
            .capabilities
            .iter()
            .any(|name| name == crate::tcp_access::TCP);
        let tcp = match file.tcp {
            Some(table) if declares_tcp => Some(crate::TcpAccess::read(table).map_err(problem)?),
            Some(_) => {
                return Err(problem(
                    "`[tcp]` is for a provider with `capabilities = [\"tcp\"]`".to_owned(),
                ));
            },
            None if declares_tcp => {
                return Err(problem(crate::tcp_access::NEEDS_HOSTS.to_owned()));
            },
            None => None,
        };
        let declares_exec = file
            .capabilities
            .iter()
            .any(|name| name == crate::exec_access::EXEC);
        let exec = match file.exec {
            Some(table) if declares_exec => Some(crate::ExecAccess::read(table).map_err(problem)?),
            Some(_) => {
                return Err(problem(
                    "`[exec]` is for a provider with `capabilities = [\"exec\"]`".to_owned(),
                ));
            },
            None if declares_exec => {
                return Err(problem(crate::exec_access::NEEDS_COMMANDS.to_owned()));
            },
            None => None,
        };
        let settings =
            serde_json::to_value(file.settings).map_err(|error| problem(error.to_string()))?;
        Ok(Self {
            kind,
            start: file.start,
            interval: Duration::from_secs_f64(interval),
            capabilities: file
                .capabilities
                .into_iter()
                .map(|name| match name.as_str() {
                    "files" => Capability::Files,
                    "secrets" => Capability::Secrets,
                    "storage" => Capability::Storage,
                    "system" => Capability::System,
                    crate::exec_access::EXEC => Capability::Exec,
                    crate::http_access::HTTP => Capability::Http,
                    crate::tcp_access::TCP => Capability::Tcp,
                    _ => Capability::Host(name),
                })
                .collect(),
            settings,
            publish: file.publish,
            urgent: file.urgent,
            latest: file.latest,
            stop_grace: Duration::from_secs_f64(stop_grace),
            restart: file.restart,
            http,
            files,
            tcp,
            exec,
        })
    }
}
