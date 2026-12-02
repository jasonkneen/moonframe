//! Integration tests for pure-Rust gitoxide (`gix`) per-node history,
//! rename-following logs, restore, history-derived authorship locks,
//! automated Journal `## Changes`, and content-addressed binary ingestion.

#![cfg(feature = "history")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use {
    moonframe_notes::{Actor, Error, Vault},
    serde_json::json,
    std::{fs, process::Command},
    tempfile::TempDir,
};

fn fresh_vault() -> (TempDir, Vault) {
    let temp = tempfile::tempdir().unwrap();
    let index = temp.path().with_extension("index.sqlite");
    let vault = Vault::open_with_index(temp.path(), &index).unwrap();
    (temp, vault)
}

#[test]
fn gitoxide_auto_init_per_node_history_follows_renames_and_restores() {
    let (temp, mut vault) = fresh_vault();
    assert!(temp.path().join(".git").is_dir());
    assert!(temp.path().join(".gitignore").is_file());

    vault
        .create("notes/Draft.md", "# Draft\n\nVersion one.\n")
        .unwrap();
    let v1 = vault.read("notes/Draft.md").unwrap();
    let v2 = format!("{v1}\nVersion two.\n");
    vault
        .write("notes/Draft.md", &v2, Some(&v1), "2026-12-01 1000")
        .unwrap();

    // Rename the note: per-node history should follow its frontmatter `id:` across the move.
    vault.rename("notes/Draft.md", "notes/Final.md").unwrap();
    let v3 = format!("{v2}\nVersion three.\n");
    vault
        .write("notes/Final.md", &v3, Some(&v2), "2026-12-01 1005")
        .unwrap();

    let entries = vault.node_history("notes/Final.md", 20, None).unwrap();
    // Create Draft -> Edit Draft -> Rename Draft->Final -> Edit Final = 4 commits.
    assert!(
        entries.len() >= 3,
        "expected history across rename, got {entries:?}"
    );
    let old_entry = entries.last().unwrap();
    assert_eq!(old_entry.path.as_deref(), Some("notes/Draft.md"));

    // Diff between oldest commit and working tree.
    let diff = vault
        .node_diff("notes/Final.md", &old_entry.oid, None)
        .unwrap();
    assert!(
        diff.lines
            .iter()
            .any(|l| l.tag == "insert" && l.line.contains("Version three."))
    );

    // Restore to oldest version (creates a new commit without rewriting history).
    vault
        .restore("notes/Final.md", &old_entry.oid, Actor::You)
        .unwrap();
    let restored = vault.read("notes/Final.md").unwrap();
    assert!(restored.contains("Version one."));
    assert!(!restored.contains("Version three."));

    let after_restore = vault.node_history("notes/Final.md", 20, None).unwrap();
    assert_eq!(after_restore.len(), entries.len() + 1);
    assert!(after_restore[0].message.starts_with("Restore Final"));

    // Verify the repository passes `git fsck --full` if git is installed.
    if let Ok(output) = Command::new("git")
        .args(["fsck", "--full"])
        .current_dir(temp.path())
        .output()
    {
        assert!(
            output.status.success(),
            "git fsck failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn history_derived_locks_protect_human_blocks_properties_and_links() {
    let (_temp, mut vault) = fresh_vault();

    // Assistant creates a wiki page with a block and property.
    vault
        .create_as(
            "wiki/Memory.md",
            "---\ntype: concept\nrelated: [\"[[Sleep]]\"]\n---\n\n## Article\n\nInitial synthesis. ^a1b2\n",
            Actor::Assistant,
        )
        .unwrap();

    // Assistant can edit its own block and property.
    vault
        .replace_block_as(
            "wiki/Memory.md",
            "a1b2",
            "Refined synthesis.",
            "2026-12-01 1000",
            Actor::Assistant,
        )
        .unwrap();

    // Human edits block ^a1b2 and appends a human link, and removes Sleep.
    let before_human = vault.read("wiki/Memory.md").unwrap();
    let human_edited = before_human.replace("Refined synthesis.", "My own phrasing.");
    vault
        .write(
            "wiki/Memory.md",
            &human_edited,
            Some(&before_human),
            "2026-12-01 1001",
        )
        .unwrap();
    vault
        .link("wiki/Memory.md", "related", "Attention", "2026-12-01 1002")
        .unwrap();
    vault
        .unlink("wiki/Memory.md", "related", "Sleep", "2026-12-01 1003")
        .unwrap();

    let locks = vault.node_locks("wiki/Memory.md").unwrap();
    assert!(locks.is_block_locked("a1b2"));
    assert!(locks.is_link_kept("related", "Attention"));
    assert!(locks.is_link_refused("related", "Sleep"));

    // Assistant is now refused on the human-locked block, kept link, and refused link.
    let err = vault
        .replace_block_as(
            "wiki/Memory.md",
            "a1b2",
            "Agent overwrite attempt",
            "2026-12-01 1004",
            Actor::Assistant,
        )
        .unwrap_err();
    assert!(matches!(err, Error::Locked(_)));

    let err = vault
        .unlink_as(
            "wiki/Memory.md",
            "related",
            "Attention",
            "2026-12-01 1005",
            Actor::Assistant,
        )
        .unwrap_err();
    assert!(matches!(err, Error::Locked(_)));

    let err = vault
        .link_as(
            "wiki/Memory.md",
            "related",
            "Sleep",
            "2026-12-01 1006",
            Actor::Assistant,
        )
        .unwrap_err();
    assert!(matches!(err, Error::Locked(_)));

    // Assistant CAN still append a new proposal block under ## Notes and add a new link.
    let (_, new_anchor) = vault
        .append_block_as(
            "wiki/Memory.md",
            Some("Notes"),
            "Proposed addition from new paper.",
            true,
            "2026-12-01 1007",
            Actor::Assistant,
        )
        .unwrap();
    assert!(new_anchor.is_some());
    vault
        .link_as(
            "wiki/Memory.md",
            "related",
            "Practice",
            "2026-12-01 1008",
            Actor::Assistant,
        )
        .unwrap();
}

#[test]
fn external_edits_binaries_and_automated_journal_work_together() {
    let (temp, mut vault) = fresh_vault();

    // External edit made outside Moonbase (e.g., Obsidian) is absorbed as Actor::External.
    fs::create_dir_all(temp.path().join("notes")).unwrap();
    fs::write(
        temp.path().join("notes/External.md"),
        "# External\n\nWritten in Obsidian.\n",
    )
    .unwrap();
    let absorbed = vault.absorb_external().unwrap().unwrap();
    assert!(absorbed.1.iter().any(|c| c.path == "notes/External.md"));
    let log = vault.node_history("notes/External.md", 5, None).unwrap();
    assert_eq!(log[0].actor, Some(Actor::External));

    // Ingest a binary PDF as a Karpathy raw/ source (binary stays outside git).
    let pdf_bytes = b"%PDF-1.4 fake paper bytes";
    let ingested = vault
        .ingest_binary(
            pdf_bytes,
            "Attention Paper.pdf",
            Some("Attention Is All You Need"),
            Some("application/pdf"),
            Some("Self-attention replaces recurrence."),
            "2026-12-01",
        )
        .unwrap();
    assert!(!ingested.attachment.reused);
    assert!(ingested.attachment.path.starts_with("attachments/2026/12/"));
    assert!(temp.path().join(&ingested.attachment.path).is_file());
    assert!(ingested.source_path.starts_with("raw/2026-12-01-"));

    // Identical binary drop deduplicates cleanly.
    let dup = vault
        .store_attachment(pdf_bytes, "copy.pdf", Some((2026, 12)))
        .unwrap();
    assert!(dup.reused);
    assert_eq!(dup.path, ingested.attachment.path);

    // Attachment is indexed as a kept file and resolvable, but NOT tracked in git.
    let files = vault.index().files(0, 10).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, ingested.attachment.path);
    assert!(
        vault
            .resolve_attachment(&ingested.attachment.path)
            .unwrap()
            .is_some()
    );
    assert!(
        vault
            .resolve_attachment("notes/External.md")
            .unwrap()
            .is_none()
    );

    // FTS5 immediately searches the extracted text of the ingested binary source!
    let hits = vault.index().search("recurrence", 0, 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, ingested.source_path);

    // Automated Journal `## Changes` synthesizes today's commits.
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let updated = vault.sync_journal_day(&today).unwrap();
    assert!(updated);
    let journal_text = vault.read(&format!("journal/{today}.md")).unwrap();
    assert!(journal_text.contains("## Changes"));
    assert!(journal_text.contains("[[External]]"));

    // Standing points count inbox & health cleanly.
    vault
        .create(
            "inbox.md",
            "- read: [[Attention Is All You Need]]\n- follow up\n",
        )
        .unwrap();
    vault
        .set_property("notes/External.md", "tracked", &json!(true), "2026-12-01")
        .unwrap();
    let standing = vault.standing_points(None).unwrap();
    assert_eq!(standing.inbox_count, 2);
}
