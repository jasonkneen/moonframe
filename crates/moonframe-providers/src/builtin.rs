//! Moonframe's own capabilities for wasm providers, unprefixed in
//! provider.toml's `capabilities`: `files`, `http`, `secrets`, `storage` and
//! `system`. Each is a cargo feature of the same name; a provider listing
//! one the app was built without loads, and its calls answer why not.
//!
//! What a provider's run needs for them is made as it starts
//! ([`Setup`]); the wasm runtime hands each `host_call` to [`Builtins`]
//! first, and to the host's own capabilities only when it is none of these.

use {
    crate::{HttpGrants, Kind, Manifest, Message, ProviderOptions, consent},
    std::{path::PathBuf, sync::mpsc},
};

/// The names, in provider.toml's `capabilities`.
pub const BUILTIN: &[&str] = &[
    // keep-sorted start
    "exec", "files", "http", "secrets", "storage", "system", "tcp",
    // keep-sorted end
];

/// What a provider's run needs for Moonframe's own capabilities.
#[cfg_attr(
    not(all(
        feature = "http",
        feature = "tcp",
        feature = "exec",
        feature = "files",
        any(feature = "storage", feature = "secrets")
    )),
    allow(dead_code, reason = "each field serves a feature this build may lack")
)]
pub(crate) struct Setup {
    /// Those its provider.toml lists that the user turned off.
    pub(crate) refused: Vec<String>,
    /// Its own messages, where answers that come later go (`http`, `tcp`,
    /// `exec`): a wasm provider with any of those only.
    pub(crate) inbox: Option<mpsc::Sender<Message>>,
    /// Whether its provider.toml lists `http`, on or turned off: a mod's
    /// message shaped as an answer never reaches such a provider.
    pub(crate) guards_http: bool,
    /// Same for `tcp`.
    pub(crate) guards_tcp: bool,
    /// Same for `exec`.
    pub(crate) guards_exec: bool,
    pub(crate) http_grants: HttpGrants,
    pub(crate) file_grants: crate::FileGrants,
    /// Declared `[files] write` roots across all discovered and active workers.
    pub(crate) write_roots: crate::file_access::WriteRoots,
    /// App/config/state/package folders that no provider's `[files] write` may touch.
    pub(crate) protected_folders: Vec<PathBuf>,
    /// Where `storage` and `secrets` keep theirs.
    pub(crate) data_dir: Option<PathBuf>,
}

impl Setup {
    /// Takes from `manifest` what the user turned off, and gathers the rest.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        options: &ProviderOptions,
        roots: &moonframe_core::Roots,
        build_dir: &std::path::Path,
        write_roots: &crate::file_access::WriteRoots,
        name: &str,
        dir: &std::path::Path,
        manifest: &mut Manifest,
        inbox: &mpsc::Sender<Message>,
    ) -> Self {
        let guards_http = manifest.capabilities.contains(&crate::Capability::Http);
        let guards_tcp = manifest.capabilities.contains(&crate::Capability::Tcp);
        let guards_exec = manifest.capabilities.contains(&crate::Capability::Exec);
        let refused = consent::turned_off(&options.capability_choices, name, dir, manifest);
        consent::apply(manifest, &refused);
        let needs_inbox = manifest.kind == Kind::Wasm
            && (manifest.http.is_some() || manifest.tcp.is_some() || manifest.exec.is_some());
        let mut protected_folders: Vec<PathBuf> =
            roots.layers().map(std::path::Path::to_owned).collect();
        for entry in roots.external_entries().values() {
            protected_folders.push(entry.root.clone());
            protected_folders.push(entry.path.clone());
        }
        protected_folders.extend(options.capability_choices.protected_folders());
        if let Some(data_dir) = &options.data_dir {
            protected_folders.push(data_dir.clone());
        }
        if let Some(state_dir) = &options.state_dir {
            protected_folders.push(state_dir.clone());
        }
        protected_folders.push(build_dir.to_owned());
        protected_folders.push(dir.to_owned());
        Self {
            refused,
            inbox: needs_inbox.then(|| inbox.clone()),
            guards_http,
            guards_tcp,
            guards_exec,
            http_grants: options.http_grants.clone(),
            file_grants: options.file_grants.clone(),
            write_roots: write_roots.clone(),
            protected_folders,
            data_dir: options.data_dir.clone(),
        }
    }
}

/// A file name for what `provider`, in `folder`, keeps: its name, made
/// safe, and a digest of its folder, so a provider of the same name from
/// another package never reads it.
#[cfg(any(feature = "storage", feature = "secrets"))]
pub(crate) fn slot(provider: &str, folder: &std::path::Path) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(folder.as_os_str().as_encoded_bytes());
    let hex: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let name: String = provider
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{name}-{hex}")
}

/// A wasm provider's built-in capabilities, made as it starts.
#[cfg(feature = "wasm")]
pub(crate) struct Builtins {
    refused: Vec<String>,
    declared: Vec<crate::Capability>,
    #[cfg(feature = "http")]
    http: Option<crate::http::Client>,
    #[cfg(feature = "tcp")]
    tcp: Option<crate::tcp::Client>,
    #[cfg(feature = "exec")]
    exec: Option<crate::exec::Runner>,
    #[cfg(feature = "storage")]
    storage: Option<crate::storage::Storage>,
    #[cfg(feature = "secrets")]
    secrets: Option<crate::secrets::Secrets>,
    #[cfg(feature = "files")]
    files: Option<crate::files::Files>,
}

#[cfg(feature = "wasm")]
impl Builtins {
    pub(crate) fn new(context: &crate::Context) -> Self {
        let setup = &context.builtin;
        let declared = context.manifest.capabilities.clone();
        #[cfg_attr(
            not(any(feature = "storage", feature = "secrets")),
            allow(unused_variables)
        )]
        let lists = |capability: &crate::Capability| declared.contains(capability);
        #[cfg(not(any(
            feature = "http",
            feature = "tcp",
            feature = "exec",
            feature = "storage",
            feature = "secrets",
            feature = "files"
        )))]
        let _ = setup;
        Self {
            refused: setup.refused.clone(),
            #[cfg(feature = "http")]
            http: setup
                .inbox
                .as_ref()
                .zip(context.manifest.http.clone())
                .map(|(inbox, access)| {
                    crate::http::Client::new(
                        &context.name,
                        &context.dir,
                        access,
                        setup.http_grants.clone(),
                        inbox.clone(),
                        context.stop.clone(),
                    )
                }),
            #[cfg(feature = "tcp")]
            tcp: setup
                .inbox
                .as_ref()
                .zip(context.manifest.tcp.clone())
                .map(|(inbox, access)| {
                    crate::tcp::Client::new(
                        &context.name,
                        access,
                        inbox.clone(),
                        context.stop.clone(),
                    )
                }),
            #[cfg(feature = "exec")]
            exec: setup
                .inbox
                .as_ref()
                .zip(context.manifest.exec.clone())
                .map(|(inbox, access)| {
                    crate::exec::Runner::new(
                        &context.name,
                        &context.dir,
                        access,
                        setup.write_roots.clone(),
                        inbox.clone(),
                        context.stop.clone(),
                    )
                }),
            #[cfg(feature = "storage")]
            storage: lists(&crate::Capability::Storage).then(|| {
                crate::storage::Storage::new(
                    setup
                        .data_dir
                        .as_ref()
                        .map(|dir| dir.join("storage").join(slot(&context.name, &context.dir))),
                )
            }),
            #[cfg(feature = "secrets")]
            secrets: lists(&crate::Capability::Secrets).then(|| {
                crate::secrets::Secrets::new(
                    &slot(&context.name, &context.dir),
                    setup.data_dir.as_ref().map(|dir| dir.join("secrets")),
                )
            }),
            #[cfg(feature = "files")]
            files: context.manifest.files.clone().map(|access| {
                crate::files::Files::new(
                    &context.name,
                    &context.dir,
                    access,
                    setup.file_grants.clone(),
                    &setup.write_roots,
                    setup.protected_folders.clone(),
                )
            }),
            declared,
        }
    }

    /// The provider took an async `http` answer of `size` bytes: room for the next.
    pub(crate) fn taken_http(&self, size: usize) {
        #[cfg(feature = "http")]
        if let Some(client) = &self.http {
            client.taken(size);
        }
        let _ = size;
    }

    /// The provider took an async `tcp` answer of `size` bytes: room for the next.
    pub(crate) fn taken_tcp(&self, size: usize) {
        #[cfg(feature = "tcp")]
        if let Some(client) = &self.tcp {
            client.taken(size);
        }
        let _ = size;
    }

    /// The provider took an async `exec` answer of `size` bytes: room for the next.
    pub(crate) fn taken_exec(&self, size: usize) {
        #[cfg(feature = "exec")]
        if let Some(runner) = &self.exec {
            runner.taken(size);
        }
        let _ = size;
    }

    /// `host_call(capability, method, args)` when `capability` is one of
    /// Moonframe's own (but `system`, which has a call of its own); `None`
    /// for any other, which the host's capabilities answer.
    pub(crate) fn call(
        &mut self,
        capability: &str,
        method: &str,
        args: &str,
    ) -> Option<Result<String, String>> {
        if capability == "system" || !BUILTIN.contains(&capability) {
            return None;
        }
        if self.refused.iter().any(|name| name == capability) {
            return Some(Err(format!(
                "`{capability}` is not allowed for this provider: turned off in {}, or its reach changed since it was allowed (`moonframe mod update` asks again)",
                consent::FILE
            )));
        }
        if !self
            .declared
            .iter()
            .any(|declared| declared.name() == capability)
        {
            return Some(Err(format!(
                "needs `capabilities = [\"{capability}\"]` in provider.toml"
            )));
        }
        let _ = (method, args);
        let built_without = || {
            Err(format!(
                "this app was built without the `{capability}` feature"
            ))
        };
        Some(match capability {
            #[cfg(feature = "http")]
            "http" => match &mut self.http {
                Some(client) => client.call(method, args),
                None => Err("needs an `[http]` table in provider.toml".to_owned()),
            },
            #[cfg(feature = "tcp")]
            "tcp" => match &mut self.tcp {
                Some(client) => client.call(method, args),
                None => Err("needs a `[tcp]` table in provider.toml".to_owned()),
            },
            #[cfg(feature = "exec")]
            "exec" => match &mut self.exec {
                Some(runner) => runner.call(method, args),
                None => Err("needs an `[exec]` table in provider.toml".to_owned()),
            },
            #[cfg(feature = "storage")]
            "storage" => match &mut self.storage {
                Some(storage) => storage.call(method, args),
                None => built_without(),
            },
            #[cfg(feature = "secrets")]
            "secrets" => match &mut self.secrets {
                Some(secrets) => secrets.call(method, args),
                None => built_without(),
            },
            #[cfg(feature = "files")]
            "files" => match &mut self.files {
                Some(files) => files.call(method, args),
                None => Err("needs a `[files]` table in provider.toml".to_owned()),
            },
            _ => built_without(),
        })
    }
}
