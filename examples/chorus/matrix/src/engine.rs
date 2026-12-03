//! Carries out the provider's commands on the signed-in client.

use {
    anyhow::{Context, Result, anyhow},
    matrix_sdk::{
        Client, Room,
        room::MessagesOptions,
        ruma::{
            OwnedEventId, OwnedRoomId, OwnedUserId, UInt,
            api::client::{
                receipt::create_receipt::v3::ReceiptType,
                room::{
                    Visibility,
                    create_room::v3::{Request as CreateRoom, RoomPreset},
                },
            },
            events::receipt::ReceiptThread,
            serde::Raw,
        },
    },
    serde_json::{Value, json},
    tokio::task::JoinHandle,
};

use crate::{
    live::{self, SharedRef},
    protocol::{Command, Out},
    rooms,
    session::{self, Paths},
};

pub struct Engine {
    out: Out,
    paths: Paths,
    shared: SharedRef,
    client: Option<Client>,
    sync: Option<JoinHandle<()>>,
}

impl Engine {
    pub fn new(out: Out, paths: Paths) -> Self {
        Self {
            out,
            paths,
            shared: SharedRef::default(),
            client: None,
            sync: None,
        }
    }

    /// Says what this backend is and where it stands: signed in, or signed
    /// out with or without a session to restore.
    pub fn hello(&self) {
        let mut hello: serde_json::Value =
            serde_json::from_str(crate::protocol::HELLO).unwrap_or_default();
        hello["has_saved_session"] = self.paths.has_session().into();
        self.out.emit("hello", hello);
        if let Some(client) = &self.client {
            live::status(Some(client), &self.out, "live", None, true);
            return;
        }
        live::status(
            None,
            &self.out,
            "logged_out",
            None,
            self.paths.has_session(),
        );
    }

    pub async fn handle(&mut self, command: Command) {
        if let Err(error) = self.run(command).await {
            self.out.notice(format!("{error:#}"), "danger");
        }
    }

    async fn run(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Hello => self.hello(),
            Command::Login { fields } => {
                self.stop();
                live::status(None, &self.out, "connecting", None, false);
                match session::login(
                    &self.paths,
                    &fields.homeserver,
                    &fields.user,
                    &fields.password,
                )
                .await
                {
                    Ok(client) => {
                        self.start(client.clone());
                        if let Some(key) = fields.recovery_key.filter(|k| !k.trim().is_empty()) {
                            self.recover(&client, &key).await;
                        }
                    },
                    Err(error) => {
                        live::status(None, &self.out, "error", Some(format!("{error:#}")), false)
                    },
                }
            },
            Command::Restore => {
                if self.client.is_some() {
                    return Ok(());
                }
                live::status(None, &self.out, "connecting", None, true);
                match session::restore(&self.paths).await {
                    Ok(Some(client)) => self.start(client),
                    Ok(None) => live::status(None, &self.out, "logged_out", None, false),
                    Err(error) => {
                        live::status(None, &self.out, "error", Some(format!("{error:#}")), true)
                    },
                }
            },
            Command::Logout { forget } => {
                let client = self.client.clone();
                self.stop();
                if forget {
                    if let Some(client) = client {
                        let _ = client.matrix_auth().logout().await;
                    }
                    session::forget(&self.paths);
                }
                live::status(
                    None,
                    &self.out,
                    "logged_out",
                    None,
                    self.paths.has_session(),
                );
            },
            Command::Action { action, fields } => match action.as_str() {
                "recover" => {
                    let client = self.client()?;
                    let key = fields.get("key").cloned().unwrap_or_default();
                    self.recover(&client, &key).await;
                },
                other => return Err(anyhow!("Matrix has no action {other}")),
            },
            Command::Open { room_id } => self.open(&room_id).await?,
            Command::Older { room_id } => {
                let room = self.room(&room_id)?;
                if self.backfill(&room, 50).await? {
                    live::emit_timeline(&self.shared, &self.out, &room_id);
                }
            },
            Command::Send {
                room_id,
                text,
                thread_root,
            } => {
                let room = self.room(&room_id)?;
                let mut content = json!({ "msgtype": "m.text", "body": text });
                if let Some(root) = thread_root {
                    let tail = self
                        .with_log(&room_id, |log| log.thread_tail(&root))
                        .unwrap_or_else(|| root.clone());
                    content["m.relates_to"] = json!({
                        "rel_type": "m.thread", "event_id": root,
                        "is_falling_back": true, "m.in_reply_to": { "event_id": tail },
                    });
                }
                room.send_raw("m.room.message", content)
                    .await
                    .context("could not send")?;
            },
            Command::Edit {
                room_id,
                event_id,
                text,
            } => {
                let room = self.room(&room_id)?;
                let content = json!({
                    "msgtype": "m.text", "body": format!("* {text}"),
                    "m.new_content": { "msgtype": "m.text", "body": text },
                    "m.relates_to": { "rel_type": "m.replace", "event_id": event_id },
                });
                room.send_raw("m.room.message", content)
                    .await
                    .context("could not edit")?;
            },
            Command::Redact { room_id, event_id } => {
                let room = self.room(&room_id)?;
                room.redact(&event(&event_id)?, None, None)
                    .await
                    .context("could not delete")?;
            },
            Command::React {
                room_id,
                event_id,
                key,
            } => {
                let room = self.room(&room_id)?;
                let self_id = self.shared.lock().unwrap().self_id.clone();
                match self
                    .with_log(&room_id, |log| log.reaction_of(&self_id, &event_id, &key))
                    .flatten()
                {
                    Some(mine) => {
                        room.redact(&event(&mine)?, None, None)
                            .await
                            .context("could not take the reaction back")?;
                    },
                    None => {
                        let content = json!({ "m.relates_to": { "rel_type": "m.annotation", "event_id": event_id, "key": key } });
                        room.send_raw("m.reaction", content)
                            .await
                            .context("could not react")?;
                    },
                }
            },
            Command::Typing { room_id, typing } => {
                let room = self.room(&room_id)?;
                let _ = room.typing_notice(typing).await;
            },
            Command::CreateRoom { name, private } => {
                let client = self.client()?;
                let mut request = CreateRoom::new();
                request.name = Some(name.clone());
                if private {
                    request.preset = Some(RoomPreset::PrivateChat);
                    request.visibility = Visibility::Private;
                    request.initial_state = vec![encryption_state()?];
                } else {
                    request.preset = Some(RoomPreset::PublicChat);
                    request.visibility = Visibility::Public;
                }
                let room = client
                    .create_room(request)
                    .await
                    .context("could not create the room")?;
                self.opened(&room).await;
                self.out.notice(format!("Created #{name}"), "accent");
            },
            Command::CreateDm { user_ids, request } => {
                let client = self.client()?;
                let users = user_ids
                    .iter()
                    .map(|u| {
                        OwnedUserId::try_from(u.as_str())
                            .map_err(|_| anyhow!("{u} is not a Matrix user id"))
                    })
                    .collect::<Result<Vec<_>>>()?;
                let room = match users.as_slice() {
                    [] => return Err(anyhow!("pick someone to message")),
                    [one] => client
                        .create_dm(one)
                        .await
                        .context("could not start the chat")?,
                    many => {
                        let mut create = CreateRoom::new();
                        create.invite = many.to_vec();
                        create.is_direct = true;
                        create.preset = Some(RoomPreset::TrustedPrivateChat);
                        create.initial_state = vec![encryption_state()?];
                        client
                            .create_room(create)
                            .await
                            .context("could not start the chat")?
                    },
                };
                self.opened_for(&room, request).await;
            },
            Command::Join { room_id } => {
                let client = self.client()?;
                let room = client
                    .join_room_by_id(&room_ref(&room_id)?)
                    .await
                    .context("could not join")?;
                self.opened(&room).await;
            },
            Command::Leave { room_id } => {
                let room = self.room(&room_id)?;
                room.leave().await.context("could not leave")?;
                self.shared.lock().unwrap().logs.remove(&room_id);
                live::emit_rooms(&self.client()?, &self.shared, &self.out).await;
            },
            Command::SetTopic { room_id, topic } => {
                let room = self.room(&room_id)?;
                room.set_room_topic(&topic)
                    .await
                    .context("could not change the topic")?;
            },
        }
        Ok(())
    }

    fn start(&mut self, client: Client) {
        {
            let mut guard = self.shared.lock().unwrap();
            *guard = live::Shared::default();
            guard.self_id = client.user_id().map(|u| u.to_string()).unwrap_or_default();
        }
        self.client = Some(client.clone());
        self.sync = Some(tokio::spawn(live::run(
            client,
            self.shared.clone(),
            self.out.clone(),
        )));
    }

    /// Stops syncing, as the program leaves.
    pub fn shutdown(&mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        if let Some(task) = self.sync.take() {
            task.abort();
        }
        self.client = None;
    }

    async fn recover(&self, client: &Client, key: &str) {
        match client.encryption().recovery().recover(key.trim()).await {
            Ok(()) => self
                .out
                .notice("Message history unlocked with the recovery key", "accent"),
            Err(error) => self
                .out
                .notice(format!("Recovery key refused: {error}"), "danger"),
        }
    }

    async fn open(&mut self, room_id: &str) -> Result<()> {
        let room = self.room(room_id)?;
        self.shared.lock().unwrap().active = Some(room_id.to_owned());
        let backfilled = self
            .with_log(room_id, |log| log.backfilled)
            .unwrap_or(false);
        if !backfilled {
            self.backfill(&room, 60).await?;
        }
        live::refresh_redactors(&room, &self.shared).await;
        live::unlock(&room, &self.shared).await;
        live::emit_timeline(&self.shared, &self.out, room_id);
        let members = rooms::members(&room).await;
        self.out
            .emit("members", json!({ "room_id": room_id, "members": members }));
        self.mark_read(&room).await;
        Ok(())
    }

    /// Loads up to `count` older events of a room. True when some came.
    async fn backfill(&self, room: &Room, count: u32) -> Result<bool> {
        let id = room.room_id().to_string();
        let (from, first) = {
            let guard = self.shared.lock().unwrap();
            let log = guard.logs.get(&id);
            (
                log.and_then(|l| l.prev_token.clone()),
                log.is_none_or(|l| !l.backfilled),
            )
        };
        if !first && from.is_none() {
            return Ok(false);
        }
        let mut options = MessagesOptions::backward();
        // The first page starts at the newest event, over what sync gave.
        options.from = if first {
            None
        } else {
            from
        };
        options.limit = UInt::from(count);
        let page = room
            .messages(options)
            .await
            .context("could not load the history")?;
        let mut older: Vec<Value> = page
            .chunk
            .iter()
            .filter_map(|e| serde_json::from_str(e.raw().json().get()).ok())
            .collect();
        older.reverse();
        let mut guard = self.shared.lock().unwrap();
        let log = guard.logs.entry(id).or_default();
        let grew = log.prepend(older);
        log.prev_token = page.end;
        log.backfilled = true;
        Ok(grew || first)
    }

    async fn mark_read(&self, room: &Room) {
        let latest = self
            .with_log(room.room_id().as_str(), |log| log.latest_id())
            .flatten();
        if let Some(latest) = latest.and_then(|id| OwnedEventId::try_from(id).ok()) {
            let _ = room
                .send_single_receipt(ReceiptType::Read, ReceiptThread::Unthreaded, latest)
                .await;
        }
    }

    async fn opened(&mut self, room: &Room) {
        self.opened_for(room, None).await;
    }

    /// Tells Chorus to show the room; `request` names the command it answers.
    async fn opened_for(&mut self, room: &Room, request: Option<String>) {
        let id = room.room_id().to_string();
        if let Some(client) = self.client.clone() {
            live::emit_rooms(&client, &self.shared, &self.out).await;
        }
        self.out
            .emit("opened", json!({ "room_id": id, "request": request }));
    }

    fn client(&self) -> Result<Client> {
        self.client
            .clone()
            .ok_or_else(|| anyhow!("not signed in to Matrix"))
    }

    fn room(&self, room_id: &str) -> Result<Room> {
        self.client()?
            .get_room(&room_ref(room_id)?)
            .ok_or_else(|| anyhow!("no room {room_id}"))
    }

    fn with_log<T>(
        &self,
        room_id: &str,
        f: impl FnOnce(&crate::timeline::RoomLog) -> T,
    ) -> Option<T> {
        self.shared.lock().unwrap().logs.get(room_id).map(f)
    }
}

fn room_ref(id: &str) -> Result<OwnedRoomId> {
    OwnedRoomId::try_from(id).map_err(|_| anyhow!("{id} is not a room id"))
}

fn event(id: &str) -> Result<OwnedEventId> {
    OwnedEventId::try_from(id).map_err(|_| anyhow!("{id} is not an event id"))
}

fn encryption_state<T>() -> Result<Raw<T>> {
    let state = json!({ "type": "m.room.encryption", "state_key": "", "content": { "algorithm": "m.megolm.v1.aes-sha2" } });
    Ok(Raw::from_json_string(state.to_string())?)
}
