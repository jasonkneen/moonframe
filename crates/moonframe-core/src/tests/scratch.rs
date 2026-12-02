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
    let dir = app(&[("counter", COUNTER)]);
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "tally/main.luau", TALLY);
    let memory = Memory::default();
    let mut workspace = Workspace::open_with(dir.path(), false, Some(Box::new(memory.clone())));
    let entries = crate::entries::Entries::default();
    let name = entries
        .add_scratch(
            "tally",
            outside.path().join("tally"),
            outside.path().join("state"),
        )
        .unwrap();
    assert_eq!(name, "scratch:tally");
    workspace.set_roots(entries.apply(workspace.roots().clone()));
    workspace.send(&name, &name, Data::from("add"));
    workspace.send(&name, &name, Data::from("add"));
    workspace.flush();
    let kept = memory.0.borrow().0.clone();
    assert!(!kept.contains_key("mod:scratch:tally"), "{kept:?}");
    assert!(!kept.contains_key("topic:tally"), "{kept:?}");
    // The app's own mods are saved as ever.
    workspace.send("counter", "counter", Data::from("add"));
    assert!(memory.0.borrow().0.contains_key("mod:counter"));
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
