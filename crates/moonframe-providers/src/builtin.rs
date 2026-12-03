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
    "files", "http", "secrets", "storage", "system",
    // keep-sorted end
];

/// What a provider's run needs for Moonframe's own capabilities.
#[cfg_attr(
    not(all(
        feature = "http",
        feature = "files",
        any(feature = "storage", feature = "secrets")
    )),
    allow(dead_code, reason = "each field serves a feature this build may lack")
)]
pub(crate) struct Setup {
    /// Those its provider.toml lists that the user turned off.
    pub(crate) refused: Vec<String>,
    /// Its own messages, where answers that come later go (`http`'s
    /// `send`, `stream` and websockets): a wasm provider with `http` only.
    pub(crate) inbox: Option<mpsc::Sender<Message>>,
    /// Whether its provider.toml lists `http`, on or turned off: a mod's
    /// message shaped as an answer never reaches such a provider.
    pub(crate) guards_http: bool,
    pub(crate) http_grants: HttpGrants,
    pub(crate) file_grants: crate::FileGrants,
    /// Where `storage` and `secrets` keep theirs.
    pub(crate) data_dir: Option<PathBuf>,
}

impl Setup {
    /// Takes from `manifest` what the user turned off, and gathers the rest.
    pub(crate) fn new(
        options: &ProviderOptions,
        name: &str,
        dir: &std::path::Path,
        manifest: &mut Manifest,
        inbox: &mpsc::Sender<Message>,
    ) -> Self {
        let guards_http = manifest.capabilities.contains(&crate::Capability::Http);
        let refused = consent::turned_off(&options.capability_choices, name, dir, manifest);
        consent::apply(manifest, &refused);
        Self {
            refused,
            inbox: (manifest.kind == Kind::Wasm && manifest.http.is_some()).then(|| inbox.clone()),
            guards_http,
            http_grants: options.http_grants.clone(),
            file_grants: options.file_grants.clone(),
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
            not(any(feature = "storage", feature = "secrets", feature = "files")),
            allow(unused_variables)
        )]
        let lists = |capability: &crate::Capability| declared.contains(capability);
        #[cfg(not(any(
            feature = "http",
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
            files: lists(&crate::Capability::Files).then(|| {
                crate::files::Files::new(&context.name, &context.dir, setup.file_grants.clone())
            }),
            declared,
        }
    }

    /// The provider took a message of `size` bytes, as it reads them, that
    /// one of `http`'s answers made: room for the next.
    pub(crate) fn taken(&self, size: usize) {
        #[cfg(feature = "http")]
        if let Some(client) = &self.http {
            client.taken(size);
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
                None => built_without(),
            },
            _ => built_without(),
        })
    }
}
