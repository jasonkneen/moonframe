use serde_json::{Value, json};

use super::{Redactors, RoomLog};

fn text(id: &str, sender: &str, ts: i64, body: &str) -> Value {
    json!({
        "type": "m.room.message", "event_id": id, "sender": sender, "origin_server_ts": ts,
        "content": { "msgtype": "m.text", "body": body },
    })
}

fn log(events: Vec<Value>) -> RoomLog {
    let mut log = RoomLog::default();
    for event in events {
        log.push(event);
    }
    log
}

#[test]
fn messages_come_oldest_first_with_their_bodies() {
    let log = log(vec![
        text("$1", "@a:x", 10, "hello"),
        text("$2", "@b:x", 20, "hi"),
    ]);
    let shown = log.project("@a:x");
    assert_eq!(shown.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(), [
        "hello", "hi"
    ]);
    assert_eq!(shown[1].author_id, "@b:x");
}

#[test]
fn the_same_event_twice_is_kept_once() {
    let mut log = log(vec![text("$1", "@a:x", 10, "hello")]);
    assert!(!log.push(text("$1", "@a:x", 10, "hello")));
    assert_eq!(log.len(), 1);
}

#[test]
fn an_edit_by_the_author_replaces_the_body() {
    let edit = json!({
        "type": "m.room.message", "event_id": "$2", "sender": "@a:x", "origin_server_ts": 20,
        "content": {
            "msgtype": "m.text", "body": "* fixed",
            "m.new_content": { "msgtype": "m.text", "body": "fixed" },
            "m.relates_to": { "rel_type": "m.replace", "event_id": "$1" },
        },
    });
    let shown = log(vec![text("$1", "@a:x", 10, "typo"), edit]).project("@a:x");
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].body, "fixed");
    assert!(shown[0].edited);
}

#[test]
fn an_edit_by_someone_else_is_ignored() {
    let edit = json!({
        "type": "m.room.message", "event_id": "$2", "sender": "@b:x", "origin_server_ts": 20,
        "content": {
            "msgtype": "m.text", "body": "* hijack",
            "m.new_content": { "msgtype": "m.text", "body": "hijack" },
            "m.relates_to": { "rel_type": "m.replace", "event_id": "$1" },
        },
    });
    let shown = log(vec![text("$1", "@a:x", 10, "mine"), edit]).project("@a:x");
    assert_eq!(shown[0].body, "mine");
    assert!(!shown[0].edited);
}

#[test]
fn reactions_gather_and_mark_mine() {
    let react = |id: &str, who: &str, key: &str| {
        json!({
            "type": "m.reaction", "event_id": id, "sender": who, "origin_server_ts": 30,
            "content": { "m.relates_to": { "rel_type": "m.annotation", "event_id": "$1", "key": key } },
        })
    };
    let log = log(vec![
        text("$1", "@a:x", 10, "ship it"),
        react("$r1", "@a:x", "👍"),
        react("$r2", "@b:x", "👍"),
        react("$r3", "@b:x", "🎉"),
    ]);
    let shown = log.project("@a:x");
    let reactions = &shown[0].reactions;
    assert_eq!(reactions.len(), 2);
    assert_eq!(
        (
            reactions[0].emoji.as_str(),
            reactions[0].count,
            reactions[0].mine
        ),
        ("👍", 2, true)
    );
    assert_eq!(
        (
            reactions[1].emoji.as_str(),
            reactions[1].count,
            reactions[1].mine
        ),
        ("🎉", 1, false)
    );
    assert_eq!(log.reaction_of("@a:x", "$1", "👍").as_deref(), Some("$r1"));
    assert_eq!(log.reaction_of("@a:x", "$1", "🎉"), None);
}

#[test]
fn a_redacted_reaction_or_message_is_gone() {
    let log = log(vec![
        text("$1", "@a:x", 10, "keep"),
        text("$2", "@a:x", 11, "drop"),
        json!({
            "type": "m.reaction", "event_id": "$r", "sender": "@a:x", "origin_server_ts": 12,
            "content": { "m.relates_to": { "rel_type": "m.annotation", "event_id": "$1", "key": "👍" } },
        }),
        json!({ "type": "m.room.redaction", "event_id": "$x", "sender": "@a:x", "origin_server_ts": 13, "redacts": "$2", "content": {} }),
        json!({ "type": "m.room.redaction", "event_id": "$y", "sender": "@a:x", "origin_server_ts": 14, "content": { "redacts": "$r" } }),
    ]);
    let shown = log.project("@a:x");
    assert_eq!(shown.len(), 1);
    assert!(shown[0].reactions.is_empty());
    assert_eq!(log.reaction_of("@a:x", "$1", "👍"), None);
}

#[test]
fn thread_replies_sit_under_their_root() {
    let reply = |id: &str, ts: i64, body: &str| {
        json!({
            "type": "m.room.message", "event_id": id, "sender": "@b:x", "origin_server_ts": ts,
            "content": {
                "msgtype": "m.text", "body": body,
                "m.relates_to": { "rel_type": "m.thread", "event_id": "$root", "is_falling_back": true, "m.in_reply_to": { "event_id": "$root" } },
            },
        })
    };
    let log = log(vec![
        text("$root", "@a:x", 10, "question"),
        reply("$t1", 20, "answer"),
        reply("$t2", 30, "more"),
    ]);
    let shown = log.project("@a:x");
    assert_eq!(shown.len(), 1);
    assert_eq!(
        shown[0]
            .replies
            .iter()
            .map(|m| m.body.as_str())
            .collect::<Vec<_>>(),
        ["answer", "more"]
    );
    assert_eq!(log.thread_tail("$root"), "$t2");
    assert_eq!(log.thread_tail("$other"), "$other");
}

#[test]
fn an_encrypted_event_shows_locked_until_its_clear_copy_arrives() {
    let locked = json!({
        "type": "m.room.encrypted", "event_id": "$1", "sender": "@b:x", "origin_server_ts": 10,
        "content": { "algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "..." },
    });
    let mut log = log(vec![locked]);
    assert!(log.project("@a:x")[0].locked);
    assert!(log.push(text("$1", "@b:x", 10, "secret")));
    let shown = log.project("@a:x");
    assert!(!shown[0].locked);
    assert_eq!(shown[0].body, "secret");
}

#[test]
fn reply_fallback_quotes_are_dropped() {
    let reply = json!({
        "type": "m.room.message", "event_id": "$2", "sender": "@a:x", "origin_server_ts": 20,
        "content": {
            "msgtype": "m.text", "body": "> <@b:x> original\n> second\n\nmy answer",
            "m.relates_to": { "m.in_reply_to": { "event_id": "$1" } },
        },
    });
    let shown = log(vec![reply]).project("@a:x");
    assert_eq!(shown[0].body, "my answer");
}

#[test]
fn files_become_attachments() {
    let image = json!({
        "type": "m.room.message", "event_id": "$1", "sender": "@a:x", "origin_server_ts": 10,
        "content": { "msgtype": "m.image", "body": "cat.png", "url": "mxc://x/abc" },
    });
    let shown = log(vec![image]).project("@a:x");
    assert_eq!(shown[0].attachments[0].name, "cat.png");
    assert_eq!(shown[0].attachments[0].kind, "image");
    assert_eq!(shown[0].body, "");
}

#[test]
fn older_events_go_before_and_skip_known_ones() {
    let mut log = log(vec![text("$2", "@a:x", 20, "second")]);
    assert!(log.prepend(vec![
        text("$1", "@a:x", 10, "first"),
        text("$2", "@a:x", 20, "second")
    ]));
    let shown = log.project("@a:x");
    assert_eq!(shown.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), [
        "$1", "$2"
    ]);
}

fn redaction(id: &str, by: &str, target: &str) -> Value {
    json!({ "type": "m.room.redaction", "event_id": id, "sender": by, "origin_server_ts": 50, "redacts": target, "content": {} })
}

#[test]
fn a_redaction_by_someone_without_the_right_is_ignored() {
    let log = log(vec![
        text("$1", "@a:x", 10, "mine"),
        redaction("$r", "@mallory:x", "$1"),
    ]);
    assert_eq!(log.project("@a:x").len(), 1);
}

#[test]
fn a_moderator_may_redact_others() {
    let mut log = log(vec![
        text("$1", "@a:x", 10, "spam"),
        redaction("$r", "@mod:x", "$1"),
    ]);
    log.redactors = Redactors {
        everyone: false,
        users: ["@mod:x".to_owned()].into(),
    };
    assert!(log.project("@a:x").is_empty());
}

#[test]
fn a_server_applied_redaction_always_counts() {
    let mut gone = text("$1", "@a:x", 10, "");
    gone["unsigned"] = json!({ "redacted_because": { "sender": "@mod:x" } });
    assert!(log(vec![gone]).project("@a:x").is_empty());
}

#[test]
fn a_huge_page_of_history_is_capped() {
    let mut log = log(vec![text("$new", "@a:x", 1_000_000, "newest")]);
    let page: Vec<Value> = (0..5_000)
        .map(|i| text(&format!("$o{i}"), "@a:x", i, "old"))
        .collect();
    assert!(log.prepend(page));
    assert_eq!(log.len(), super::KEEP);
    assert_eq!(log.latest_id().as_deref(), Some("$new"));
}
