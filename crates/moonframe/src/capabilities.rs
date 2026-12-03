//! Compile-time capabilities, shared before the first Luau view runs.

use moonframe_core::{Persist, Roots, Workspace};

/// Keep the names identical to Cargo's features. These describe what was
/// compiled in, not whether a provider is configured or a backend installed.
fn compiled() -> std::collections::BTreeMap<String, bool> {
    macro_rules! features {
        ($($name:literal),* $(,)?) => {
            [$(($name.to_owned(), cfg!(feature = $name))),*].into()
        };
    }
    features![
        // keep-sorted start
        "acp",
        "alacritty",
        "awake",
        "browser",
        "capture",
        "chat",
        "chat-recording",
        "chat-ui",
        "chat-ui-activity",
        "chat-ui-composer",
        "chat-ui-embeds",
        "chat-ui-messages",
        "chat-ui-nav",
        "chat-ui-people",
        "chat-ui-primitives",
        "chat-ui-voice",
        "crash",
        "diagram",
        "displays",
        "dock",
        "docs",
        "documents",
        "files",
        "forge",
        "ghostty",
        "git",
        "guard",
        "herdr-core",
        "hotkey",
        "http",
        "map",
        "map-benchmark",
        "map-vector",
        "markdown",
        "math",
        "messaging",
        "notes",
        "pi",
        "planner",
        "procs",
        "profiler",
        "projects",
        "prose",
        "restart",
        "sealed",
        "secrets",
        "share",
        "shell",
        "socket",
        "speech",
        "status-item",
        "storage",
        "studio",
        "syntax",
        "system",
        "terminal",
        "terminals",
        "tokio",
        "transcripts",
        "updates",
        "usage",
        "video",
        "wasm",
        // keep-sorted end
    ]
}

pub(crate) fn open(
    roots: impl Into<Roots>,
    dark: bool,
    persist: Option<Box<dyn Persist>>,
) -> Workspace {
    Workspace::open_with_capabilities(roots, dark, persist, compiled())
}

/// The same for a window, whose component demos load only when its
/// Components window opens.
pub(crate) fn open_for_window(
    roots: impl Into<Roots>,
    dark: bool,
    persist: Option<Box<dyn Persist>>,
) -> Workspace {
    Workspace::open_for_window(roots, dark, persist, compiled())
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    #[test]
    fn every_cargo_capability_is_exposed() {
        let manifest: toml::Value =
            toml::from_str(include_str!("../Cargo.toml")).expect("Cargo manifest");
        let features = manifest["features"].as_table().expect("features");
        let expected: std::collections::BTreeSet<_> = features
            .keys()
            .filter(|name| name.as_str() != "default")
            .cloned()
            .collect();
        assert_eq!(
            super::compiled()
                .into_keys()
                .collect::<std::collections::BTreeSet<_>>(),
            expected
        );
        #[cfg(feature = "chat-ui")]
        assert!(super::compiled()["chat-ui-voice"]);
    }

    #[test]
    fn capabilities_are_available_on_first_render_and_after_reload() {
        let dir = tempfile::tempdir().expect("temporary app");
        std::fs::write(
            dir.path().join("main.luau"),
            format!(
                r#"return mod {{ view = function(_, app)
                assert(app.capabilities.browser == {})
                assert(app.capabilities.terminal == {})
                assert(app.capabilities.alacritty == {})
                assert(app.capabilities["chat-ui"] == {})
                assert(app.capabilities["chat-ui-activity"] == {})
                assert(app.capabilities["chat-ui-composer"] == {})
                assert(app.capabilities["chat-ui-embeds"] == {})
                assert(app.capabilities["chat-ui-nav"] == {})
                return ui.text "capabilities available"
            end }}"#,
                cfg!(feature = "browser"),
                cfg!(feature = "terminal"),
                cfg!(feature = "alacritty"),
                cfg!(feature = "chat-ui"),
                cfg!(feature = "chat-ui-activity"),
                cfg!(feature = "chat-ui-composer"),
                cfg!(feature = "chat-ui-embeds"),
                cfg!(feature = "chat-ui-nav"),
            ),
        )
        .expect("shell");
        let mut workspace = super::open(dir.path(), false, None);
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
        workspace.reload();
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
    }
    #[test]
    fn chat_ui_capabilities_reflect_compiled_features() {
        let map = super::compiled();
        assert_eq!(map.get("chat-ui"), Some(&cfg!(feature = "chat-ui")));
        assert_eq!(
            map.get("chat-ui-messages"),
            Some(&cfg!(feature = "chat-ui-messages"))
        );
        if cfg!(feature = "chat-ui") {
            assert_eq!(map.get("chat-ui-messages"), Some(&true));
        }
    }

    #[test]
    fn chat_ui_umbrella_enables_chat_ui_people_capability() {
        let caps = super::compiled();
        assert_eq!(caps["chat-ui"], cfg!(feature = "chat-ui"));
        assert_eq!(caps["chat-ui-people"], cfg!(feature = "chat-ui-people"));
        if cfg!(feature = "chat-ui") {
            assert!(caps["chat-ui-people"]);
        }
    }

    #[test]
    fn chat_ui_capabilities_match_compiled_features() {
        let caps = super::compiled();
        assert_eq!(caps.get("chat-ui"), Some(&cfg!(feature = "chat-ui")));
        assert_eq!(
            caps.get("chat-ui-primitives"),
            Some(&cfg!(feature = "chat-ui-primitives"))
        );
        if caps.get("chat-ui") == Some(&true) {
            assert_eq!(caps.get("chat-ui-primitives"), Some(&true));
        }
    }
}
