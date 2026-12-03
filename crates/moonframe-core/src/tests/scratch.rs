//! A scratch window's mod (`scratch:<id>`, from a folder outside the app):
//! it runs like any mod, but nothing it keeps is saved.

use super::*;

/// Counts, and publishes the count on `topic:tally`.
const TALLY: &str = r#"
return mod {
  init = function(previous) return previous or { count = 0 } end,
  update = function(state, msg)
    if msg == "add" then
      state.count += 1
      return state, { { to = "topic:tally", msg = state.count } }
    end
  end,
  view = function(state) return ui.text(`count {state.count}`) end,
}
"#;

#[test]
fn a_scratch_mod_runs_but_neither_its_state_nor_its_news_is_saved() {
    let listener = r#"
return mod {
  subscribe = { "tally" },
  init = function() return { heard = 0 } end,
  update = function(state, msg)
    if type(msg) == "table" and msg.topic == "tally" then
      state.heard = msg.value
    end
  end,
  view = function(state) return ui.text(`heard {state.heard}`) end,
}
"#;
    let dir = app(&[("counter", COUNTER), ("listener", listener)]);
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "tally/main.luau", TALLY);
    let memory = Memory::default();
    let mut workspace = Workspace::open_with(dir.path(), false, Some(Box::new(memory.clone())));
    let entries = crate::entries::Entries::default();
    let name = entries
        .add_scratch("tally", outside.path().join("tally"))
        .unwrap();
    assert_eq!(name, "scratch:tally");
    workspace.set_roots(entries.apply(workspace.roots().clone()));
    workspace.send(&name, &name, Data::from("add"));
    workspace.send(&name, &name, Data::from("add"));
    workspace.flush();
    // Live subscribers heard it, but it is neither retained in memory nor saved.
    let heard = format!("{:?}", workspace.slot("listener").and_then(|s| s.view()));
    assert!(heard.contains("heard 2"), "{heard}");
    assert!(
        workspace.topic("tally").is_none(),
        "scratch topic must not stay in workspace.topics"
    );
    let kept = memory.0.borrow().0.clone();
    assert!(!kept.contains_key("mod:scratch:tally"), "{kept:?}");
    assert!(!kept.contains_key("topic:tally"), "{kept:?}");
    // A subscriber loaded after the scratch window closes never sees the old value.
    entries.remove_entry("scratch", "tally");
    write(dir.path(), "mods/late/main.luau", listener);
    workspace.set_roots(entries.apply(workspace.roots().clone()));
    let late = format!("{:?}", workspace.slot("late").and_then(|s| s.view()));
    assert!(
        late.contains("heard 0"),
        "late subscriber must not receive scratch topic: {late}"
    );
    // The app's own mods are saved as ever.
    workspace.send("counter", "counter", Data::from("add"));
    assert!(memory.0.borrow().0.contains_key("mod:counter"));
}

/// Mounts the app's `tally` as `main`, and passes `add` on to it.
const MOUNTER: &str = r#"
return mod {
  update = function(state, msg)
    return state, { { to = "tally#main", msg = msg } }
  end,
  view = function() return ui.mount { "tally", id = "main" } end,
}
"#;

#[test]
fn what_a_scratch_mod_mounts_is_its_own_and_kept_nowhere() {
    let dir = app(&[("tally", TALLY)]);
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "mounter/main.luau", MOUNTER);
    let memory = Memory::default();
    let mut workspace = Workspace::open_with(dir.path(), false, Some(Box::new(memory.clone())));
    let entries = crate::entries::Entries::default();
    let name = entries
        .add_scratch("mounter", outside.path().join("mounter"))
        .unwrap();
    workspace.set_roots(entries.apply(workspace.roots().clone()));
    workspace.send(&name, "scratch:mounter/tally#main", Data::from("add"));
    workspace.flush();
    let kept = memory.0.borrow().0.clone();
    // Its instance lives under it, apart from the app's `tally#main`.
    assert!(workspace.slot("scratch:mounter/tally#main").is_some());
    assert!(workspace.slot("tally#main").is_none());
    assert!(
        kept.keys().all(|key| !key.contains("tally#main")),
        "{kept:?}"
    );
    assert!(!kept.contains_key("topic:tally"), "{kept:?}");
}

#[test]
fn a_scratch_mod_runs_no_provider_it_ships() {
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "tally/main.luau", TALLY);
    write(
        outside.path(),
        "tally/provider/provider.toml",
        "kind = 'wasm'\nstart = 'always'\n",
    );
    let entries = crate::entries::Entries::default();
    entries
        .add_scratch("tally", outside.path().join("tally"))
        .unwrap();
    let roots = entries.apply(crate::Roots::new(Vec::<PathBuf>::new()));
    assert!(
        roots
            .folders("mods", "main.luau")
            .contains_key("scratch:tally")
    );
    assert!(roots.folders("providers", "provider.toml").is_empty());
}

#[test]
fn the_scratch_namespace_is_the_apps_alone() {
    let entries = crate::entries::Entries::default();
    assert!(
        entries
            .add_root("scratch", "/tmp", Default::default())
            .is_err()
    );
    assert!(crate::entries::module_name("scratch:tally"));
}

#[test]
fn a_mod_cannot_mount_a_scratch_mod() {
    let stealer = r#"
return mod {
  view = function() return ui.mount { "scratch:tally", id = "main" } end,
}
"#;
    let placer = r#"
return mod {
  view = function() return ui.mount { "scratch:tally" } end,
}
"#;
    let dir = app(&[("stealer", stealer), ("placer", placer)]);
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "tally/main.luau", TALLY);
    let memory = Memory::default();
    let mut workspace = Workspace::open_with(dir.path(), false, Some(Box::new(memory.clone())));
    let entries = crate::entries::Entries::default();
    entries
        .add_scratch("tally", outside.path().join("tally"))
        .unwrap();
    workspace.set_roots(entries.apply(workspace.roots().clone()));
    workspace.flush();
    for mod_name in ["stealer", "placer"] {
        let error = workspace
            .slot(mod_name)
            .and_then(|slot| slot.error())
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(
            error.contains("cannot be mounted"),
            "{mod_name} should be refused: {error}"
        );
    }
    assert!(workspace.slot("scratch:tally#main").is_none());
    let kept = memory.0.borrow().0.clone();
    assert!(
        kept.keys().all(|key| !key.contains("scratch:")),
        "nothing from scratch may reach the store: {kept:?}"
    );
}

#[test]
fn a_scratch_mod_is_kept_out_of_kinds_and_regions() {
    let offering = r#"
return mod {
  title = "Scratch Tab",
  region = "sidebar",
  tab = { title = "Scratch Tab" },
  view = function() return ui.text "scratch" end,
}
"#;
    let inspector = r#"
return mod {
  view = function(_state, app)
    local kinds = {}
    for _, kind in ipairs(app.kinds or {}) do
      table.insert(kinds, kind.kind)
    end
    local sidebar = app.regions and app.regions.sidebar or {}
    return ui.text("kinds=" .. table.concat(kinds, ",") .. "|sidebar=" .. table.concat(sidebar, ","))
  end,
}
"#;
    let dir = app(&[("inspector", inspector)]);
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "offered/main.luau", offering);
    let mut workspace = Workspace::open(dir.path(), false);
    let entries = crate::entries::Entries::default();
    entries
        .add_scratch("offered", outside.path().join("offered"))
        .unwrap();
    workspace.set_roots(entries.apply(workspace.roots().clone()));
    assert!(workspace.region("sidebar").is_empty());
    let shown = format!("{:?}", workspace.slot("inspector").and_then(|s| s.view()));
    assert!(
        !shown.contains("scratch:offered"),
        "scratch mod must not appear in app.kinds or app.regions: {shown}"
    );
}

#[test]
fn a_scratch_mod_cannot_plain_mount_or_draw_a_region() {
    let plain_mount = r#"
return mod {
  view = function() return ui.mount "tally" end,
}
"#;
    let region_draw = r#"
return mod {
  view = function() return ui.region "sidebar" end,
}
"#;
    let dir = app(&[("tally", TALLY)]);
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "plain/main.luau", plain_mount);
    write(outside.path(), "reg/main.luau", region_draw);
    let mut workspace = Workspace::open(dir.path(), false);
    let entries = crate::entries::Entries::default();
    entries
        .add_scratch("plain", outside.path().join("plain"))
        .unwrap();
    entries
        .add_scratch("reg", outside.path().join("reg"))
        .unwrap();
    workspace.set_roots(entries.apply(workspace.roots().clone()));

    let plain_err = workspace
        .slot("scratch:plain")
        .and_then(|s| s.error())
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(
        plain_err.contains("needs an `id`"),
        "plain mount in scratch mod must be refused: {plain_err}"
    );

    let reg_err = workspace
        .slot("scratch:reg")
        .and_then(|s| s.error())
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(
        reg_err.contains("cannot draw a `ui.region`"),
        "ui.region in scratch mod must be refused: {reg_err}"
    );
}
