//! The rooms list and a room's members, as Chorus's sidebar wants them.

use {
    matrix_sdk::{Client, Room, RoomMemberships, RoomState},
    serde::Serialize,
};

#[derive(Debug, PartialEq, Serialize)]
pub struct Summary {
    pub id: String,
    pub name: String,
    pub topic: String,
    pub is_dm: bool,
    /// The other people of a direct chat.
    pub dm_members: Vec<String>,
    pub member_count: u64,
    pub unread: u64,
    pub mentions: u64,
    pub encrypted: bool,
    /// False for a room the user is invited to and has not joined.
    pub joined: bool,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Member {
    pub id: String,
    pub name: String,
}

/// Every joined or invited room, spaces left out, busiest first.
pub async fn summaries(client: &Client) -> Vec<Summary> {
    let mut out = Vec::new();
    for room in client.rooms() {
        let joined = match room.state() {
            RoomState::Joined => true,
            RoomState::Invited => false,
            _ => continue,
        };
        if room.is_space() {
            continue;
        }
        out.push(summary(&room, joined).await);
    }
    out.sort_by(|a, b| {
        b.unread
            .cmp(&a.unread)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

async fn summary(room: &Room, joined: bool) -> Summary {
    let name = match room.display_name().await {
        Ok(name) => name.to_string(),
        Err(_) => room.name().unwrap_or_else(|| room.room_id().to_string()),
    };
    let is_dm = room.is_direct().await.unwrap_or(false);
    let mut dm_members: Vec<String> = if is_dm {
        room.direct_targets()
            .iter()
            .filter_map(|t| t.as_user_id())
            .map(|u| u.to_string())
            .collect()
    } else {
        Vec::new()
    };
    dm_members.sort();
    let counts = room.unread_notification_counts();
    Summary {
        id: room.room_id().to_string(),
        name,
        topic: room.topic().unwrap_or_default(),
        is_dm,
        dm_members,
        member_count: room.joined_members_count(),
        unread: room.num_unread_messages().max(counts.notification_count),
        mentions: room.num_unread_mentions().max(counts.highlight_count),
        encrypted: room.encryption_state().is_encrypted(),
        joined,
    }
}

/// A room's joined members, with the names they show.
pub async fn members(room: &Room) -> Vec<Member> {
    let Ok(list) = room.members(RoomMemberships::JOIN).await else {
        return Vec::new();
    };
    list.iter()
        .map(|m| Member {
            id: m.user_id().to_string(),
            name: m.name().to_owned(),
        })
        .collect()
}
