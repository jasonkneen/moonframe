//! Integration tests for flexible Obsidian-first format, typed relations,
//! embeds, section renames, tag-nodes, citations, kept files, and local graph.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use {
    moonframe_notes::{EmbedMode, Order, Vault},
    serde_json::json,
    std::fs,
    tempfile::TempDir,
};

fn fresh_vault() -> (TempDir, Vault) {
    let temp = tempfile::tempdir().unwrap();
    let index = temp.path().with_extension("index.sqlite");
    let vault = Vault::open_with_index(temp.path(), &index).unwrap();
    (temp, vault)
}

#[test]
fn typed_relations_types_embeds_and_local_graph() {
    let (_temp, mut vault) = fresh_vault();

    vault
        .create(
            "notes/Alice.md",
            "---\ntype: person\naliases: [Dr. Alice]\n---\n\n# Alice\n\nResearcher on memory.\n",
        )
        .unwrap();
    vault
        .create(
            "notes/Memory.md",
            "---\ntype: tag\n---\n\nTag for memory research.\n",
        )
        .unwrap();
    vault
        .create(
            "notes/Apollo.md",
            "---\ntype: project\ndescription: Next-gen memory study.\nfounder: \"[[Alice]]\"\ntagged: [\"[[Memory]]\"]\n---\n\n## Article\n\nApollo builds on spaced repetition.[^1]\n\n## Notes\n\nFirst observation ^n1a2\n\n[^1]: Capture · [Paper](https://example.org/paper)\n",
        )
        .unwrap();
    vault
        .create(
            "wiki/Overview.md",
            "---\nrelated: [\"[[Apollo]]\"]\n---\n\nSee ![[Apollo#Article]] and ![[Apollo|summary]] and ![[Apollo#^n1a2]].\n\nMentioning Dr. Alice in plain prose.\n",
        )
        .unwrap();

    // Dynamic types exclude implicit days when requested.
    let types = vault.index().types(false).unwrap();
    let kinds: Vec<(&str, i64)> = types.iter().map(|t| (t.kind.as_str(), t.count)).collect();
    assert!(kinds.contains(&("person", 1)));
    assert!(kinds.contains(&("project", 1)));
    assert!(kinds.contains(&("tag", 1)));
    assert_eq!(
        vault
            .index()
            .list_by_type("project", Order::Title, 0, 10)
            .unwrap()
            .len(),
        1
    );

    // Outgoing & incoming typed relations.
    let out = vault.index().relations_out("notes/Apollo.md").unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].property, "founder");
    assert_eq!(out[0].label, "Founder");
    assert_eq!(out[0].links[0].path.as_deref(), Some("notes/Alice.md"));

    let incoming = vault.index().relations_in("notes/Alice.md").unwrap();
    assert_eq!(incoming.len(), 1);
    assert_eq!(incoming[0].label, "Founder of");
    assert_eq!(
        incoming[0].links[0].path.as_deref(),
        Some("notes/Apollo.md")
    );

    // Tag members and suggestions (Overview links to Apollo which is tagged Memory).
    let members = vault.index().tag_members("notes/Memory.md", 0, 10).unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].path, "notes/Apollo.md");
    let suggested = vault.index().suggest_tags("wiki/Overview.md", 5).unwrap();
    assert_eq!(suggested.len(), 1);
    assert_eq!(suggested[0].path, "notes/Memory.md");

    // Citations.
    let citations = vault.index().citations("notes/Apollo.md").unwrap();
    assert_eq!(citations.len(), 1);
    assert_eq!(citations[0].author.as_deref(), Some("Capture"));
    assert_eq!(
        citations[0].url.as_deref(),
        Some("https://example.org/paper")
    );

    // Embed resolution (section, summary, block) & reverse Embedded-in.
    let sec = vault
        .resolve_embed("Apollo#Article", "wiki/Overview.md", None)
        .unwrap()
        .unwrap();
    assert_eq!(sec.mode, EmbedMode::Section);
    assert!(sec.markdown.contains("spaced repetition"));

    let summary = vault
        .resolve_embed("Apollo", "wiki/Overview.md", Some("summary"))
        .unwrap()
        .unwrap();
    assert_eq!(summary.mode, EmbedMode::Summary);
    assert!(summary.markdown.contains("Next-gen memory study."));

    let blk = vault
        .resolve_embed("Apollo#^n1a2", "wiki/Overview.md", None)
        .unwrap()
        .unwrap();
    assert_eq!(blk.mode, EmbedMode::Block);
    assert_eq!(blk.markdown, "First observation");

    let embedded_in = vault.index().embeds_of("notes/Apollo.md", 10).unwrap();
    assert_eq!(embedded_in.len(), 3);

    // Local 1-hop graph (Apollo connects to Alice out, Overview in; excludes tag Memory via tagged).
    let graph = vault
        .index()
        .local_graph("notes/Apollo.md", 12)
        .unwrap()
        .unwrap();
    assert_eq!(graph.total, 2);
    let nb_paths: Vec<&str> = graph.neighbours.iter().map(|n| n.path.as_str()).collect();
    assert_eq!(nb_paths, vec!["notes/Alice.md", "wiki/Overview.md"]);

    // One-click unlinked mention linking.
    let linked = vault
        .link_mention("wiki/Overview.md", "notes/Alice.md", "2026-12-01 1000")
        .unwrap();
    assert!(linked.is_some());
    let overview = vault.read("wiki/Overview.md").unwrap();
    assert!(overview.contains("[[Alice|Dr. Alice]]"));

    // Rename section rewrites cross-vault embeds.
    let renamed = vault
        .rename_section("notes/Apollo.md", "Article", "Summary")
        .unwrap();
    assert_eq!(renamed.links, 1);
    assert!(
        vault
            .read("wiki/Overview.md")
            .unwrap()
            .contains("![[Apollo#Summary]]")
    );
}

#[test]
fn lossless_frontmatter_and_kept_files_work_on_plain_obsidian_notes() {
    let (temp, mut vault) = fresh_vault();
    fs::create_dir_all(temp.path().join("notes")).unwrap();
    fs::create_dir_all(temp.path().join("attachments/2026/12")).unwrap();
    fs::write(
        temp.path().join("notes/Plain.md"),
        "# Plain\n\nSee [Paper.pdf](../attachments/2026/12/a1b2.pdf)\n",
    )
    .unwrap();
    vault.scan().unwrap();

    let files = vault.index().files(0, 10).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].label, "Paper.pdf");
    assert_eq!(files[0].month, "2026-12");
    assert!(
        vault
            .index()
            .is_kept_file("attachments/2026/12/a1b2.pdf")
            .unwrap()
    );

    vault
        .set_property("notes/Plain.md", "type", &json!("paper"), "2026-12-01 1000")
        .unwrap();
    vault
        .link("notes/Plain.md", "topic", "Transformers", "2026-12-01 1001")
        .unwrap();
    let updated = vault.read("notes/Plain.md").unwrap();
    assert!(updated.contains("type: paper"));
    assert!(updated.contains("topic: \"[[Transformers]]\""));
    assert!(updated.contains("# Plain"));
}
