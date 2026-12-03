use {
    super::*,
    crate::{Capability, Manifest, ProviderOptions, Providers},
    std::{collections::BTreeSet, path::Path, sync::Arc},
};

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A wasm provider named `name` with `toml` after its kind and a
/// prebuilt component (never run here).
fn provider(root: &Path, name: &str, toml: &str) -> PathBuf {
    write(
        root,
        &format!("providers/{name}/provider.toml"),
        &format!("kind = 'wasm'\n{toml}"),
    );
    write(root, &format!("providers/{name}/provider.wasm"), "");
    root.join("providers").join(name)
}

#[test]
fn a_manifest_names_the_hosts_it_may_reach() {
    let dir = tempfile::tempdir().unwrap();
    let folder = provider(
        dir.path(),
        "chat",
        "capabilities = ['http']\n[http]\nhosts = ['API.Example.com', '*.example.org', 'bücher.de']\ngrants = ['signin']\n",
    );
    let manifest = Manifest::load("chat", &folder).unwrap();
    assert_eq!(manifest.capabilities, [Capability::Http]);
    let access = manifest.http.unwrap();
    assert_eq!(access, HttpAccess {
        hosts: vec![
            "api.example.com".to_owned(),
            "*.example.org".to_owned(),
            "xn--bcher-kva.de".to_owned(),
        ],
        grants: vec!["signin".to_owned()],
        local: false,
    });
    assert!(access.covers("api.example.com"));
    assert!(access.covers("chat.example.org"));
    assert!(access.covers("a.b.example.org"));
    assert!(
        !access.covers("example.org"),
        "a wildcard is for names under it"
    );
    assert!(!access.covers("badexample.org"));
    assert!(!access.covers("api.example.com.evil.net"));
    assert!(access.covers("xn--bcher-kva.de"));
}

#[test]
fn a_wrong_http_table_is_the_manifests_problem() {
    let dir = tempfile::tempdir().unwrap();
    for (name, toml, problem) in [
        ("a", "capabilities = ['http']", "needs `[http]`"),
        (
            "b",
            "capabilities = ['http']\n[http]\nhosts = []",
            "needs `[http]`",
        ),
        (
            "b2",
            "capabilities = ['http']\n[http]\ngrants = true",
            "invalid type",
        ),
        (
            "b3",
            "capabilities = ['http']\n[http]\ngrants = ['sign in']",
            "`sign in` is not one",
        ),
        ("c", "[http]\nhosts = ['example.org']", "is for a provider"),
        (
            "d",
            "capabilities = ['http']\n[http]\nhosts = ['*']",
            "too wide",
        ),
        (
            "e",
            "capabilities = ['http']\n[http]\nhosts = ['*.org']",
            "too wide",
        ),
        (
            "f",
            "capabilities = ['http']\n[http]\nhosts = ['https://example.org/api']",
            "not a host name",
        ),
        (
            "g",
            "capabilities = ['http']\n[http]\nhosts = ['example.org:8443']",
            "not a host name",
        ),
        (
            "h",
            "capabilities = ['http']\n[http]\nhosts = ['example.org']\nproxy = true",
            "unknown field",
        ),
        (
            "i",
            "capabilities = ['http']\n[http]\nhosts = ['a*.example.org']",
            "not a host name",
        ),
    ] {
        let folder = provider(dir.path(), name, toml);
        let error = Manifest::load(name, &folder).unwrap_err().to_string();
        assert!(error.contains(problem), "{toml}: {error}");
    }
    // A check run outside the host knows the capability too.
    let folder = provider(
        dir.path(),
        "j",
        "capabilities = ['http']\n[http]\ngrants = ['signin']",
    );
    assert!(Manifest::load_declared("j", &folder, &[]).is_ok());
}

#[test]
fn a_host_is_named_as_requests_name_it() {
    assert_eq!(host_name("Chat.Example.org").unwrap(), "chat.example.org");
    assert_eq!(
        host_name(" chat.example.org. ").unwrap(),
        "chat.example.org"
    );
    assert_eq!(
        host_name("https://chat.example.org:8443/login").unwrap(),
        "chat.example.org"
    );
    assert_eq!(host_name("192.168.1.5").unwrap(), "192.168.1.5");
    assert_eq!(host_name("[::1]").unwrap(), "[::1]");
    for bad in [
        "",
        "ftp://example.org",
        "https://me:pw@example.org",
        "me@example.org",
        "example.org/path",
        "exa mple.org",
    ] {
        assert!(host_name(bad).is_err(), "{bad}");
    }
}

#[test]
fn grants_are_kept_per_provider_and_folder_across_launches() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("state/http-grants.json");
    let (here, elsewhere) = (
        Path::new("/packages/a/providers/chat"),
        Path::new("/packages/b/providers/chat"),
    );
    let grants = HttpGrants::open(file.clone());
    grants.set("chat", here, "chat.example.org", true).unwrap();
    grants.set("chat", here, "other.example.org", true).unwrap();
    grants.set("mail", here, "mail.example.org", true).unwrap();
    assert!(grants.allows("chat", here, "chat.example.org"));
    assert!(
        !grants.allows("mail", here, "chat.example.org"),
        "another provider's"
    );
    assert!(
        !grants.allows("chat", elsewhere, "chat.example.org"),
        "a provider of the same name from another package"
    );
    grants
        .set("chat", here, "other.example.org", false)
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "readable by the user alone");
    }
    let again = HttpGrants::open(file.clone());
    assert_eq!(again.hosts("chat", here), ["chat.example.org"]);
    assert_eq!(again.hosts("mail", here), ["mail.example.org"]);
    again.set("mail", here, "mail.example.org", false).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(!text.contains("mail"), "{text}");
    // A grant to the same name elsewhere starts over.
    again
        .set("chat", elsewhere, "new.example.org", true)
        .unwrap();
    assert!(again.hosts("chat", here).is_empty());
    assert_eq!(again.hosts("chat", elsewhere), ["new.example.org"]);
    // An unreadable file starts empty, and is written afresh.
    fs::write(&file, "not json").unwrap();
    let broken = HttpGrants::open(file.clone());
    assert!(broken.hosts("chat", here).is_empty());
    broken.set("chat", here, "x.example.org", true).unwrap();
    assert_eq!(HttpGrants::open(file).hosts("chat", here), [
        "x.example.org"
    ]);
}

#[test]
fn only_the_mods_a_provider_names_grant_it_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let folder = provider(
        root,
        "chat",
        "capabilities = ['http']\n[http]\ngrants = ['signin']",
    );
    provider(
        root,
        "fixed",
        "capabilities = ['http']\n[http]\nhosts = ['api.example.com']",
    );
    let grants = HttpGrants::default();
    let providers = Providers::start_configured(
        root.into(),
        root.join("build"),
        Arc::new(|_| {}),
        crate::Natives::new(),
        Some(BTreeSet::new()),
        ProviderOptions {
            http_grants: grants.clone(),
            ..ProviderOptions::default()
        },
    );
    assert_eq!(
        providers
            .allow_http(
                "signin/form#main",
                "chat",
                "https://Chat.Example.org/",
                true
            )
            .unwrap(),
        "chat.example.org"
    );
    assert!(grants.allows("chat", &folder, "chat.example.org"));
    providers
        .allow_http("signin", "chat", "chat.example.org", false)
        .unwrap();
    assert!(!grants.allows("chat", &folder, "chat.example.org"));
    for (from, provider, host, problem) in [
        (
            "signin",
            "fixed",
            "chat.example.org",
            "takes no granted hosts",
        ),
        ("signin", "gone", "chat.example.org", "no provider `gone`"),
        ("signin", "chat", "ftp://chat.example.org", "not an http"),
        ("rogue", "chat", "evil.example.net", "not `rogue`"),
        ("signin#2", "chat", "evil.example.net", "not `signin#2`"),
    ] {
        let error = providers
            .allow_http(from, provider, host, true)
            .unwrap_err()
            .to_string();
        assert!(error.contains(problem), "{from} {provider}: {error}");
    }
    assert!(grants.hosts("chat", &folder).is_empty());
}

#[test]
fn only_the_host_answers_as_http() {
    let message = |from: &str, data: moonframe_core::Data| crate::Message {
        from: from.to_owned(),
        data,
        origin: None,
    };
    let answer = moonframe_core::Data::map([("http", moonframe_core::Data::from("x"))]);
    assert!(forged(&message("evil", answer.clone())));
    assert!(!forged(&message("", answer)));
    assert!(!forged(&message(
        "signin",
        moonframe_core::Data::map([("server", moonframe_core::Data::from("x"))])
    )));
}

#[test]
fn a_grant_that_cannot_be_kept_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    // The grants' folder is a file: nothing can be written there.
    fs::write(dir.path().join("state"), "").unwrap();
    let grants = HttpGrants::open(dir.path().join("state/http-grants.json"));
    let here = Path::new("/p");
    assert!(grants.set("chat", here, "chat.example.org", true).is_err());
    assert!(!grants.allows("chat", here, "chat.example.org"));
}
