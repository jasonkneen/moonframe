use {
    super::*,
    crate::{Capability, Manifest, ProviderOptions, Providers},
    std::{fs, sync::Arc},
};

fn provider(root: &Path, name: &str, toml: &str) -> PathBuf {
    let dir = root.join("providers").join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("provider.toml"), format!("kind = 'wasm'\n{toml}")).unwrap();
    fs::write(dir.join("provider.wasm"), "").unwrap();
    dir
}

#[test]
fn a_manifest_names_the_mods_that_hand_it_files() {
    let dir = tempfile::tempdir().unwrap();
    let folder = provider(
        dir.path(),
        "importer",
        "capabilities = ['files', 'storage', 'secrets']\n[files]\ngrants = ['import']\n",
    );
    let manifest = Manifest::load("importer", &folder).unwrap();
    assert_eq!(manifest.capabilities, [
        Capability::Files,
        Capability::Storage,
        Capability::Secrets
    ]);
    assert_eq!(
        manifest.files,
        Some(FileAccess {
            grants: vec!["import".to_owned()],
            read: Vec::new(),
            write: Vec::new(),
        })
    );
    #[cfg(windows)]
    let write_root = "C:\\moonframe-out";
    #[cfg(not(windows))]
    let write_root = "/tmp/moonframe-out";
    let declared = provider(
        dir.path(),
        "imsg",
        &format!(
            "capabilities = ['files']\n[files]\nread = ['~/Library/Messages']\nwrite = ['{write_root}']\n"
        ),
    );
    let declared = Manifest::load("imsg", &declared).unwrap();
    assert_eq!(
        declared.files,
        Some(FileAccess {
            grants: Vec::new(),
            read: vec!["~/Library/Messages".to_owned()],
            write: vec![write_root.to_owned()],
        })
    );
    #[cfg(windows)]
    let root_only = "C:\\\\";
    #[cfg(not(windows))]
    let root_only = "/";
    for (name, toml, problem) in [
        (
            "a",
            "capabilities = ['files']".to_owned(),
            "needs `[files]`",
        ),
        (
            "b",
            "capabilities = ['files']\n[files]\ngrants = []".to_owned(),
            "needs `[files]`",
        ),
        (
            "c",
            "[files]\ngrants = ['import']".to_owned(),
            "is for a provider",
        ),
        (
            "d",
            "capabilities = ['files']\n[files]\ngrants = ['a b']".to_owned(),
            "not one",
        ),
        (
            "e",
            format!("capabilities = ['files']\n[files]\nread = ['{root_only}']"),
            "too wide",
        ),
        (
            "f",
            "capabilities = ['files']\n[files]\nread = ['~/']".to_owned(),
            "too wide",
        ),
        (
            "g",
            "capabilities = ['files']\n[files]\nwrite = ['~/a/../b']".to_owned(),
            "may not contain `..`",
        ),
        (
            "h",
            "capabilities = ['files']\n[files]\nread = ['relative/path']".to_owned(),
            "absolute path or start with `~/`",
        ),
        (
            "i",
            "capabilities = ['files']\n[files]\nread = ['~//etc/passwd']".to_owned(),
            "leading `/`",
        ),
    ] {
        let folder = provider(dir.path(), name, &toml);
        let error = Manifest::load(name, &folder).unwrap_err().to_string();
        assert!(error.contains(problem), "{toml}: {error}");
    }
}

#[test]
fn only_the_mods_a_provider_names_hand_it_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("app");
    let folder = provider(
        &root,
        "importer",
        "capabilities = ['files']\n[files]\ngrants = ['import']\n",
    );
    provider(&root, "plain", "capabilities = ['storage']\n");
    let picked = dir.path().join("picked.txt");
    fs::write(&picked, "x").unwrap();
    let grants = FileGrants::default();
    let providers = Providers::start_configured(
        root.as_path().into(),
        root.join("build"),
        Arc::new(|_| {}),
        crate::Natives::new(),
        Some(BTreeSet::new()),
        ProviderOptions {
            file_grants: grants.clone(),
            ..ProviderOptions::default()
        },
    );
    let real = picked.canonicalize().unwrap();
    let real_picked = real.clone();
    // A path the user did not give the mod is refused, whatever it asks.
    let other = dir.path().join("other.txt");
    fs::write(&other, "x").unwrap();
    let error = providers
        .allow_files("import", "importer", &[other], &|real| real == real_picked)
        .unwrap_err()
        .to_string();
    assert!(error.contains("did not pick"), "{error}");
    for (from, provider, problem) in [
        ("other", "importer", "not `other`"),
        ("import", "plain", "takes no files"),
        ("import", "gone", "no provider `gone`"),
    ] {
        let error = providers
            .allow_files(from, provider, std::slice::from_ref(&picked), &|_| true)
            .unwrap_err()
            .to_string();
        assert!(error.contains(problem), "{from} {provider}: {error}");
    }
    assert!(!grants.allows("importer", &folder, &real));
    assert_eq!(
        providers
            .allow_files("import/list#1", "importer", &[picked], &|real| real
                == real_picked)
            .unwrap(),
        std::slice::from_ref(&real)
    );
    assert!(grants.allows("importer", &folder, &real));
    assert!(!grants.allows("importer", Path::new("/elsewhere"), &real));
}
