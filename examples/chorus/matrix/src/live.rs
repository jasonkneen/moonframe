//! The sync loop: folds each `/sync` into the rooms' logs and tells the
//! provider what changed.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};

use {
    matrix_sdk::{
        Client, Room,
        config::SyncSettings,
        encryption::recovery::RecoveryState,
        ruma::{
            UInt,
            api::{
                client::{
                    filter::{FilterDefinition, LazyLoadOptions},
                    sync::sync_events::v3::Filter,
                },
                error::ErrorKind,
            },
        },
        sync::SyncResponse,
    },
    serde_json::{Value, json},
};

use crate::{
    protocol::Out,
    rooms,
    timeline::{Message, RoomLog, event_id},
};

/// What one timeline publish carries: Moonframe refuses a line over 1 MiB or
/// with over 10,000 values, so at most SHOWN messages counting replies (the
/// newest REPLIES of a thread), within BYTES of JSON.
const SHOWN: usize = 150;
const REPLIES: usize = 50;
const BYTES: usize = 512 * 1024;

/// When a message last saw activity: its own time or its newest reply's.
fn active(message: &Message) -> i64 {
    message
        .replies
        .iter()
        .map(|r| r.ts_ms)
        .fold(message.ts_ms, i64::max)
}

/// The most recently active messages that fit one publish, in their own
/// order. A thread counts as recent when a reply is, so a new reply to an
/// old thread still shows.
pub fn bounded(mut messages: Vec<Message>) -> Vec<Message> {
    for message in &mut messages {
        let extra = message.replies.len().saturating_sub(REPLIES);
        message.replies.drain(..extra);
    }
    let mut order: Vec<usize> = (0..messages.len()).collect();
    // Most recent first; of equal times, the later one.
    order.sort_by_key(|&i| std::cmp::Reverse((active(&messages[i]), i)));
    let mut kept = vec![false; messages.len()];
    let (mut total, mut bytes, mut any) = (0, 2, false);
    for i in order {
        // Each message's JSON, and the comma before it.
        let size = serde_json::to_vec(&messages[i]).map_or(0, |v| v.len()) + 1;
        total += 1 + messages[i].replies.len();
        bytes += size;
        if any && (total > SHOWN || bytes > BYTES) {
            break;
        }
        kept[i] = true;
        any = true;
    }
    messages
        .into_iter()
        .zip(kept)
        .filter_map(|(m, keep)| keep.then_some(m))
        .collect()
}

/// What the sync loop and the commands share.
#[derive(Default)]
pub struct Shared {
    pub logs: HashMap<String, RoomLog>,
    pub self_id: String,
    pub active: Option<String>,
    last_rooms: Option<Value>,
    typing: HashMap<String, Vec<String>>,
}

pub type SharedRef = Arc<Mutex<Shared>>;

/// Sends a room's messages as they stand now.
pub fn emit_timeline(shared: &SharedRef, out: &Out, room_id: &str) {
    let guard = shared.lock().unwrap();
    let Some(log) = guard.logs.get(room_id) else {
        return;
    };
    let messages = bounded(log.project(&guard.self_id));
    out.emit(
        "timeline",
        json!({ "room_id": room_id, "messages": messages, "more": log.prev_token.is_some() }),
    );
}

/// Sends the rooms list, when it changed since the last time.
pub async fn emit_rooms(client: &Client, shared: &SharedRef, out: &Out) {
    let list = serde_json::to_value(rooms::summaries(client).await).unwrap_or_default();
    let mut guard = shared.lock().unwrap();
    if guard.last_rooms.as_ref() == Some(&list) {
        return;
    }
    guard.last_rooms = Some(list.clone());
    drop(guard);
    out.emit("rooms", json!({ "rooms": list }));
}

pub fn status(
    client: Option<&Client>,
    out: &Out,
    state: &str,
    error: Option<String>,
    has_saved: bool,
) {
    let (user_id, device_id, server, detail) = match client {
        Some(c) => (
            c.user_id().map(|u| u.to_string()),
            c.device_id().map(|d| d.to_string()),
            Some(c.homeserver().to_string()),
            Some(recovery_detail(c.encryption().recovery().state())),
        ),
        None => (None, None, None, None),
    };
    out.emit(
        "status",
        json!({
            "state": state, "user_id": user_id, "device_id": device_id, "server": server,
            "error": error, "has_saved_session": has_saved, "detail": detail,
        }),
    );
}

/// The line the backend menu shows under the account.
fn recovery_detail(state: RecoveryState) -> String {
    match state {
        RecoveryState::Enabled => "Key backup on · history unlocks on new devices".into(),
        _ => "No recovery key used · older encrypted messages may stay locked".into(),
    }
}

fn filter() -> Filter {
    let mut definition = FilterDefinition::default();
    definition.room.timeline.limit = Some(UInt::from(40u32));
    definition.room.state.lazy_load_options = LazyLoadOptions::Enabled {
        include_redundant_members: false,
    };
    Filter::FilterDefinition(definition)
}

/// Syncs until the task is dropped, retrying with a growing pause on
/// errors, and stopping when the server forgets the session.
pub async fn run(client: Client, shared: SharedRef, out: Out) {
    // The first sync returns at once, so a restored session shows its rooms
    // without waiting for something new; the next ones wait for news.
    let mut settings = SyncSettings::default()
        .filter(filter())
        .timeout(Duration::ZERO);
    let mut first = true;
    let mut failing = false;
    let mut pause = 1u64;
    status(Some(&client), &out, "syncing", None, true);
    loop {
        match client.sync_once(settings.clone()).await {
            Ok(response) => {
                settings = settings
                    .token(response.next_batch.clone())
                    .timeout(Duration::from_secs(30));
                absorb(&client, &shared, &out, response).await;
                // Live once the first sync is in, and again after errors.
                if first || failing {
                    if first {
                        emit_rooms(&client, &shared, &out).await;
                    }
                    first = false;
                    failing = false;
                    status(Some(&client), &out, "live", None, true);
                }
                pause = 1;
            },
            Err(error) => {
                let unknown_token = matches!(
                    error.client_api_error_kind(),
                    Some(ErrorKind::UnknownToken(_))
                );
                if unknown_token {
                    status(
                        None,
                        &out,
                        "logged_out",
                        Some("the server ended this session; sign in again".into()),
                        false,
                    );
                    return;
                }
                failing = true;
                status(Some(&client), &out, "error", Some(error.to_string()), true);
                tokio::time::sleep(Duration::from_secs(pause)).await;
                pause = (pause * 2).min(30);
            },
        }
    }
}

async fn absorb(client: &Client, shared: &SharedRef, out: &Out, response: SyncResponse) {
    let mut changed: HashSet<String> = HashSet::new();
    // Rooms whose power levels changed: who may redact must be read again.
    let mut levels: HashSet<String> = HashSet::new();
    let mut rooms_changed = !response.rooms.invited.is_empty() || !response.rooms.left.is_empty();
    {
        let mut guard = shared.lock().unwrap();
        for room_id in response.rooms.left.keys() {
            guard.logs.remove(room_id.as_str());
        }
        for (room_id, update) in &response.rooms.joined {
            let id = room_id.to_string();
            let log = guard.logs.entry(id.clone()).or_default();
            if update.timeline.limited {
                log.clear();
            }
            if log.len() == 0 {
                log.prev_token = update.timeline.prev_batch.clone();
            }
            for event in &update.timeline.events {
                let Ok(value) = serde_json::from_str::<Value>(event.raw().json().get()) else {
                    continue;
                };
                if value.get("type").and_then(Value::as_str) == Some("m.room.power_levels") {
                    levels.insert(id.clone());
                }
                if log.push(value) {
                    changed.insert(id.clone());
                }
            }
            for raw in &update.ephemeral {
                let Ok(value) = serde_json::from_str::<Value>(raw.json().get()) else {
                    continue;
                };
                if value.get("type").and_then(Value::as_str) != Some("m.typing") {
                    continue;
                }
                let self_id = guard.self_id.clone();
                let users: Vec<String> = value
                    .pointer("/content/user_ids")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .filter(|u| *u != self_id)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                if guard.typing.get(&id) != Some(&users) {
                    out.emit("typing", json!({ "room_id": id, "user_ids": users }));
                    guard.typing.insert(id.clone(), users);
                }
            }
            if !update.timeline.events.is_empty()
                || update.unread_notifications.notification_count > 0
            {
                rooms_changed = true;
            }
        }
    }
    for room_id in levels {
        if let Some(room) = client.get_room(&room_id_of(&room_id)) {
            refresh_redactors(&room, shared).await;
            changed.insert(room_id);
        }
    }
    // Keys that came with this sync may open messages that arrived locked.
    if !response.to_device.is_empty() {
        for room_id in locked_rooms(shared) {
            if let Some(room) = client.get_room(&room_id_of(&room_id))
                && unlock(&room, shared).await
            {
                changed.insert(room_id);
            }
        }
    }
    if rooms_changed || !changed.is_empty() {
        emit_rooms(client, shared, out).await;
    }
    let active = shared.lock().unwrap().active.clone();
    for room_id in changed {
        emit_timeline(shared, out, &room_id);
        // What arrives in the room on show is read.
        if active.as_deref() == Some(room_id.as_str())
            && let Some(room) = client.get_room(&room_id_of(&room_id))
        {
            mark_read(&room, shared).await;
        }
    }
}

/// Sends a read receipt for the newest event of a room.
pub async fn mark_read(room: &Room, shared: &SharedRef) {
    let latest = {
        let guard = shared.lock().unwrap();
        guard
            .logs
            .get(room.room_id().as_str())
            .and_then(RoomLog::latest_id)
    };
    if let Some(latest) = latest.and_then(|id| matrix_sdk::ruma::OwnedEventId::try_from(id).ok()) {
        let _ = room
            .send_single_receipt(
                matrix_sdk::ruma::api::client::receipt::create_receipt::v3::ReceiptType::Read,
                matrix_sdk::ruma::events::receipt::ReceiptThread::Unthreaded,
                latest,
            )
            .await;
    }
}

fn room_id_of(id: &str) -> matrix_sdk::ruma::OwnedRoomId {
    matrix_sdk::ruma::OwnedRoomId::try_from(id).expect("room ids come from the server")
}

fn locked_rooms(shared: &SharedRef) -> Vec<String> {
    let guard = shared.lock().unwrap();
    guard
        .logs
        .iter()
        .filter(|(_, log)| !log.locked_ids().is_empty())
        .map(|(id, _)| id.clone())
        .collect()
}

/// Learns from the room's power levels who may redact others' events.
pub async fn refresh_redactors(room: &Room, shared: &SharedRef) {
    let levels = room.power_levels_or_default().await;
    let everyone = levels.users_default >= levels.redact;
    let users = levels
        .users
        .keys()
        .filter(|u| levels.user_can_redact_event_of_other(u))
        .map(|u| u.to_string())
        .collect();
    let mut guard = shared.lock().unwrap();
    let log = guard.logs.entry(room.room_id().to_string()).or_default();
    log.redactors = crate::timeline::Redactors { everyone, users };
}

/// Fetches the locked events of a room again, which decrypts those whose
/// keys have arrived. True when one opened.
pub async fn unlock(room: &Room, shared: &SharedRef) -> bool {
    let ids = {
        let guard = shared.lock().unwrap();
        guard
            .logs
            .get(room.room_id().as_str())
            .map(RoomLog::locked_ids)
            .unwrap_or_default()
    };
    let mut opened = false;
    for id in ids.into_iter().rev().take(20) {
        let Ok(event_id) = matrix_sdk::ruma::OwnedEventId::try_from(id.as_str()) else {
            continue;
        };
        let Ok(event) = room.event(&event_id, None).await else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(event.raw().json().get()) else {
            continue;
        };
        if event_id_matches(&value, &id) {
            let mut guard = shared.lock().unwrap();
            if let Some(log) = guard.logs.get_mut(room.room_id().as_str()) {
                opened |= log.push(value);
            }
        }
    }
    opened
}

fn event_id_matches(value: &Value, id: &str) -> bool {
    event_id(value).as_deref() == Some(id)
}

#[cfg(test)]
mod tests {
    use {
        super::{BYTES, REPLIES, SHOWN, bounded},
        crate::timeline::Message,
    };

    fn message(id: usize, body: &str, replies: usize) -> Message {
        Message {
            id: format!("${id}"),
            author_id: "@a:x".into(),
            ts_ms: id as i64,
            body: body.into(),
            kind: "text".into(),
            edited: false,
            locked: false,
            attachments: Vec::new(),
            reactions: Vec::new(),
            replies: (0..replies)
                // Replies as old as their root, so threads are not the newest.
                .map(|r| Message { ts_ms: id as i64, ..message(100_000 + r, "reply", 0) })
                .collect(),
        }
    }

    #[test]
    fn a_publish_stays_within_the_host_limits() {
        // Many messages, long threads, and bodies near a homeserver's limit.
        let big = "x".repeat(60_000);
        let messages: Vec<Message> = (0..400)
            .map(|i| {
                message(
                    i,
                    &big,
                    if i % 7 == 0 {
                        300
                    } else {
                        0
                    },
                )
            })
            .collect();
        let shown = bounded(messages);
        let total: usize = shown.iter().map(|m| 1 + m.replies.len()).sum();
        assert!(total <= SHOWN);
        assert!(shown.iter().all(|m| m.replies.len() <= REPLIES));
        assert!(serde_json::to_vec(&shown).unwrap().len() <= BYTES);
        assert_eq!(shown.last().unwrap().id, "$399", "the newest stay");
    }

    #[test]
    fn a_new_reply_keeps_an_old_thread() {
        let mut messages: Vec<Message> = (0..300).map(|i| message(i, "hi", 0)).collect();
        let mut reply = message(5_000, "new reply", 0);
        reply.ts_ms = 10_000;
        messages[0].replies.push(reply);
        let shown = bounded(messages);
        assert_eq!(
            shown[0].id, "$0",
            "the old thread with a new reply stays, first in order"
        );
        assert_eq!(shown[0].replies.len(), 1);
        assert!(shown.windows(2).all(|w| w[0].ts_ms <= w[1].ts_ms));
    }
}
