//! Regression tests for history safety: ignored files, diff containment,
//! staged changes, human edits, locks, and journal preservation.

#![cfg(feature = "history")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use {
    moonframe_notes::{Actor, Error, Vault},
    serde_json::json,
    std::{fs, process::Command},
    tempfile::TempDir,
};

fn vault_in(temp: &TempDir) -> Vault {
    let index = temp.path().with_extension("index.sqlite");
    Vault::open_with_index(temp.path(), &index).unwrap()
}

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn gitignored_files_never_enter_history() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join(".gitignore"), "private/\nsecret.md\n").unwrap();
    fs::create_dir_all(temp.path().join("private")).unwrap();
    fs::write(temp.path().join("private/a.md"), "# Private\n").unwrap();
    fs::write(temp.path().join("secret.md"), "# Secret\n").unwrap();
    fs::write(temp.path().join("open.md"), "# Open\n").unwrap();
    let mut vault = vault_in(&temp);
    fs::write(temp.path().join("private/b.md"), "# More\n").unwrap();
    vault.absorb_external().unwrap();

    let tracked = git(temp.path(), &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(tracked.contains("open.md"), "{tracked}");
    assert!(
        !tracked.contains("private") && !tracked.contains("secret"),
        "{tracked}"
    );
}

#[test]
fn diff_refuses_paths_outside_the_vault() {
    let temp = tempfile::tempdir().unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    fs::write(outside.path(), "top secret").unwrap();
    let mut vault = vault_in(&temp);
    vault.create("a.md", "# A\n").unwrap();
    let head = vault.history().unwrap().head_oid().unwrap().unwrap();
    for path in [
        outside.path().to_str().unwrap(),
        "../outside.md",
        "notes.txt",
    ] {
        assert!(matches!(
            vault.node_diff(path, &head, None),
            Err(Error::Invalid(_))
        ));
    }
}

#[test]
fn saving_keeps_unrelated_staged_changes() {
    let temp = tempfile::tempdir().unwrap();
    let mut vault = vault_in(&temp);
    vault.create("a.md", "# A\n").unwrap();
    vault.create("b.md", "# B\n").unwrap();
    fs::write(temp.path().join("b.md"), "# B staged\n").unwrap();
    git(temp.path(), &["add", "b.md"]);
    let before = git(temp.path(), &["diff", "--cached", "--name-only"]);
    assert_eq!(before.trim(), "b.md");

    vault.write("a.md", "# A2\n", Some("# A\n"), "t").unwrap();
    let after = git(temp.path(), &["diff", "--cached", "--name-only"]);
    assert_eq!(after.trim(), "b.md");
}

#[test]
fn diff_follows_a_renamed_note() {
    let temp = tempfile::tempdir().unwrap();
    let mut vault = vault_in(&temp);
    vault.create("Draft.md", "# Draft\n\nOne.\n").unwrap();
    let old = vault.history().unwrap().head_oid().unwrap().unwrap();
    vault.rename("Draft.md", "Final.md").unwrap();
    let diff = vault.node_diff("Final.md", &old, None).unwrap();
    let inserted = serde_json::to_string(&diff).unwrap();
    assert!(!inserted.contains("\"insert\""), "{inserted}");
}

#[test]
fn fresh_human_edits_lock_a_block_before_automation_runs() {
    let temp = tempfile::tempdir().unwrap();
    let mut vault = vault_in(&temp);
    vault
        .create_as("wiki/W.md", "# W\n\nMine. ^a1b2\n", Actor::Assistant)
        .unwrap();
    // A person edits the block in another editor; nothing absorbed it yet.
    fs::write(temp.path().join("wiki/W.md"), "# W\n\nTheirs. ^a1b2\n").unwrap();
    let result = vault.replace_block_as("wiki/W.md", "a1b2", "Bot.", "t", Actor::Assistant);
    assert!(matches!(result, Err(Error::Locked(_))), "{result:?}");
    assert!(vault.read("wiki/W.md").unwrap().contains("Theirs."));
}

#[test]
fn property_writes_respect_link_entry_locks() {
    let temp = tempfile::tempdir().unwrap();
    let mut vault = vault_in(&temp);
    vault
        .create_as(
            "wiki/R.md",
            "---\nrelated: [\"[[Sleep]]\"]\n---\n\nBody\n",
            Actor::Assistant,
        )
        .unwrap();
    vault
        .link("wiki/R.md", "related", "Attention", "t1")
        .unwrap();
    vault.unlink("wiki/R.md", "related", "Sleep", "t2").unwrap();

    let dropped = vault.set_property_as(
        "wiki/R.md",
        "related",
        &json!(["[[Sleep]]"]),
        "t3",
        Actor::Assistant,
    );
    assert!(matches!(dropped, Err(Error::Locked(_))), "{dropped:?}");
    let kept = vault.set_property_as(
        "wiki/R.md",
        "related",
        &json!(["[[Attention]]", "[[Other]]"]),
        "t4",
        Actor::Assistant,
    );
    assert!(kept.is_ok(), "{kept:?}");
}

#[test]
fn journal_sync_keeps_human_edited_bullets() {
    let temp = tempfile::tempdir().unwrap();
    let mut vault = vault_in(&temp);
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    vault.create("notes/One.md", "# One\n").unwrap();
    assert!(vault.sync_journal_day(&today).unwrap());
    let path = format!("journal/{today}.md");
    let text = vault.read(&path).unwrap();
    let edited = text.replace("- Created [[One]]", "- Created [[One]] (my words)");
    assert_ne!(edited, text);
    vault.write(&path, &edited, Some(&text), "t").unwrap();

    vault.create("notes/Two.md", "# Two\n").unwrap();
    vault.sync_journal_day(&today).unwrap();
    let after = vault.read(&path).unwrap();
    assert!(after.contains("(my words)"), "{after}");
    assert!(after.contains("Two"), "{after}");
}

#[test]
fn nested_gitignore_can_whitelist_a_note() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join(".gitignore"), "*.md\n").unwrap();
    fs::create_dir_all(temp.path().join("notes")).unwrap();
    fs::write(temp.path().join("notes/.gitignore"), "!keep.md\n").unwrap();
    fs::write(temp.path().join("notes/keep.md"), "# Keep\n").unwrap();
    fs::write(temp.path().join("notes/drop.md"), "# Drop\n").unwrap();
    let _vault = vault_in(&temp);
    let tracked = git(temp.path(), &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(tracked.contains("notes/keep.md"), "{tracked}");
    assert!(!tracked.contains("drop.md"), "{tracked}");
}

#[cfg(unix)]
#[test]
fn symlinked_notes_are_never_read_into_history() {
    let temp = tempfile::tempdir().unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    fs::write(outside.path(), "private key").unwrap();
    let mut vault = vault_in(&temp);
    vault.create("wiki/s.md", "# S\n").unwrap();
    fs::remove_file(temp.path().join("wiki/s.md")).unwrap();
    std::os::unix::fs::symlink(outside.path(), temp.path().join("wiki/s.md")).unwrap();
    vault.absorb_external().unwrap();
    let log = git(temp.path(), &["log", "-p", "--all"]);
    assert!(!log.contains("private key"), "{log}");
}

#[test]
fn diff_of_a_deleted_note_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let mut vault = vault_in(&temp);
    vault.create("old.md", "# Old\n\napi key\n").unwrap();
    let head = vault.history().unwrap().head_oid().unwrap().unwrap();
    vault.trash("old.md").unwrap();
    assert!(vault.node_diff("old.md", &head, None).is_err());
}

#[test]
fn nested_whitelist_cannot_reopen_an_excluded_folder() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join(".gitignore"), "private/\n").unwrap();
    fs::create_dir_all(temp.path().join("private")).unwrap();
    fs::write(temp.path().join("private/.gitignore"), "!keep.md\n").unwrap();
    fs::write(temp.path().join("private/keep.md"), "# Keep\n").unwrap();
    fs::write(temp.path().join("open.md"), "# Open\n").unwrap();
    let _vault = vault_in(&temp);
    let tracked = git(temp.path(), &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(tracked.contains("open.md"), "{tracked}");
    assert!(!tracked.contains("private"), "{tracked}");
}
