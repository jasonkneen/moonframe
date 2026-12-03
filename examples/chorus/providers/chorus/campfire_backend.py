"""Campfire backend adapter translating `basecamp/once-campfire` into Chorus state."""

import json
import os
import re
import time
from urllib.parse import urlparse
import uuid

from campfire_client import CampfireClient, CampfireError, USER_AGENT, normalize_base_url
from campfire_parse import (
    MESSAGE_KEY,
    parse_boost,
    parse_messages,
    parse_presentation_fragment,
    parse_turbo_streams,
)
from campfire_state import (
    CAMPFIRE_CAPABILITIES,
    aggregate_reactions,
    apply_sidebar,
    convert_attachments,
    convert_message,
    empty_store,
    format_search_hit,
    ingest_room_page,
    make_member,
    rebuild_channel_files,
)
from campfire_ws import ActionCableClient


# Message targets carry Message#to_key, the client_message_id (see MESSAGE_KEY).
_PRES_TARGET_RE = re.compile(r"^presentation_message_" + MESSAGE_KEY + "$")
_MSG_TARGET_RE = re.compile(r"^message_" + MESSAGE_KEY + "$")
_BOOSTS_TARGET_RE = re.compile(r"^boosts_message_" + MESSAGE_KEY + "$")
_BOOST_TARGET_RE = re.compile(r"^boost_(\d+)$")
# dom_id(room, :messages): Rooms::Open, Rooms::Closed and Rooms::Direct.
_ROOM_MSGS_TARGET_RE = re.compile(r"^messages_rooms_(?:open|closed|direct)_(\d+)$")

_MAX_JUMP_BACK_PAGES = 20
_RESYNC_RETRY_DELAY = 2.0


def _try_int(value):
    try:
        return int(value)
    except (TypeError, ValueError):
        return None


class CampfireBackend:
    """Manages an authenticated Campfire HTTP + ActionCable session and Chorus store."""

    def __init__(self, config_path, on_wake=None):
        self.config_path = config_path
        self._on_wake = on_wake
        self.client = None
        self.cable = None
        self.connected = False
        self.error = None
        self.url = ""
        self.email = ""
        self._saved_url = ""
        self._saved_email = ""
        self._saved_cookie = None
        self.self_id = ""
        self.cable_path = "/cable"
        self._room_streams = {}
        self._sidebar_streams = []
        self._subscribed_room_id = None
        self._subscribed_room_stream = None
        self._typing_expires = {}
        self._last_presence_refresh = 0.0
        self._last_sidebar_refresh = 0.0
        self._sidebar_refresh_due = 0.0
        self._sidebar_refresh_interval = 1.0
        self._cable_connected_once = False
        self._needs_resync = False
        self._resync_retry_due = 0.0
        self._viewing_history_room = None
        self.store = empty_store()
        self._load_saved_config()

    def status_dict(self):
        return {
            "url": self.url,
            "email": self.email,
            "connected": self.connected,
            "live_ws": bool(self.cable and self.cable.connected),
            "error": self.error,
            "server_name": self._server_name(),
            "has_saved_session": bool(self._saved_cookie and self._saved_url),
            "saved_url": self._saved_url,
            "saved_email": self._saved_email,
        }

    def has_pending_work(self):
        if self._sidebar_refresh_due > 0.0:
            return True
        return bool(self._needs_resync and self.cable is not None and self.cable.connected)

    def _server_name(self):
        target = self.url or self._saved_url
        if not target:
            return "ONCE Campfire"
        return urlparse(target).hostname or target

    def _load_saved_config(self):
        self._saved_cookie = None
        self._saved_url = ""
        self._saved_email = ""
        try:
            with open(self.config_path, encoding="utf-8") as fh:
                data = json.load(fh)
            if isinstance(data, dict):
                raw_url = str(data.get("url") or "").strip()
                norm_url = ""
                if raw_url:
                    try:
                        norm_url = normalize_base_url(raw_url)
                    except CampfireError:
                        norm_url = ""
                raw_email = str(data.get("email") or "").strip()
                raw_token = str(data.get("session_token") or "").strip() or None
                self.url = norm_url
                self.email = raw_email
                if raw_token and norm_url:
                    self._saved_cookie = raw_token
                    self._saved_url = norm_url
                    self._saved_email = raw_email.lower()
        except (OSError, ValueError):
            pass

    def _save_config(self, save_cookie=True):
        try:
            os.makedirs(os.path.dirname(self.config_path), exist_ok=True)
            token = self.client.get_session_cookie() if (save_cookie and self.client) else None
            payload = {
                "url": self.url,
                "email": self.email,
                "session_token": token,
            }
            tmp = self.config_path + ".tmp"
            fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
            with os.fdopen(fd, "w", encoding="utf-8") as fh:
                fh.write(json.dumps(payload, indent=2) + "\n")
            os.replace(tmp, self.config_path)
            self._saved_cookie = token
            if token and self.url:
                self._saved_url = self.url
                self._saved_email = self.email.strip().lower()
            else:
                self._saved_url = ""
                self._saved_email = ""
        except OSError:
            pass

    def _saved_cookie_matches(self, target_url, target_email):
        if not self._saved_cookie or not self._saved_url:
            return False
        if target_url != self._saved_url:
            return False
        req_email = (target_email or "").strip().lower()
        if req_email:
            return req_email == self._saved_email
        return True

    def reconnect_saved(self):
        if not (self._saved_cookie and self._saved_url):
            self.error = "No saved Campfire session"
            return False, self.error
        return self.connect(
            url=self._saved_url,
            email=self._saved_email,
            save_session=True,
            allow_saved_session=True,
        )

    def connect(
        self,
        url,
        email="",
        password="",
        cookie=None,
        save_session=True,
        allow_saved_session=True,
    ):
        """Authenticate against a Campfire instance and populate the initial store."""
        self.error = None
        try:
            client = CampfireClient(url)
            target_url = client.base_url
            target_email = (email or "").strip()
            explicit_cookie = (cookie or "").strip()

            used_saved = False
            token = explicit_cookie
            if not password and not token and allow_saved_session:
                if self._saved_cookie_matches(target_url, target_email):
                    token = self._saved_cookie
                    used_saved = True

            if password:
                if not target_email:
                    raise CampfireError("Email address is required when signing in with a password")
                home = client.login(target_email, password)
            elif token:
                client.set_session_cookie(token)
                home = client.fetch_home()
            else:
                raise CampfireError("Enter your password or a Campfire session_token cookie")

            resolved_email = target_email or (self._saved_email if used_saved else "")
            boot = self._build_bootstrap(client, home, target_url, resolved_email)

            self.disconnect(clear_saved=False)
            self.client = client
            self.url = target_url
            self.email = resolved_email
            self.self_id = boot["self_id"]
            self.cable_path = boot["cable_path"]
            self._room_streams = boot["room_streams"]
            self._sidebar_streams = boot["sidebar_streams"]
            self.store = boot["store"]
            self.connected = True
            self._last_sidebar_refresh = time.time()
            self._sidebar_refresh_due = 0.0
            self._viewing_history_room = None
            self._save_config(save_cookie=save_session)
            self._start_cable(home.get("meta") or {})
            return True, None
        except CampfireError as exc:
            self.error = str(exc)
            if self.client is None:
                self.connected = False
            return False, self.error

    def disconnect(self, clear_saved=False):
        if self.cable is not None:
            self.cable.stop()
            self.cable = None
        if clear_saved and self.client is not None:
            self.client.logout()
        self.client = None
        self.connected = False
        self._room_streams = {}
        self._sidebar_streams = []
        self._subscribed_room_id = None
        self._subscribed_room_stream = None
        self._typing_expires = {}
        self._sidebar_refresh_due = 0.0
        self._cable_connected_once = False
        self._needs_resync = False
        self._resync_retry_due = 0.0
        self._viewing_history_room = None
        if clear_saved:
            self._saved_cookie = None
            self._saved_url = ""
            self._saved_email = ""
            self._save_config(save_cookie=False)

    def _build_bootstrap(self, client, home, target_url, target_email):
        meta = home.get("meta") or {}
        self_id = str(meta.get("user_id") or "self")
        self_name = meta.get("user_name") or target_email or "Me"
        cable_path = meta.get("cable_url") or "/cable"

        store = empty_store()
        store["self_id"] = self_id
        server_name = urlparse(target_url).hostname or target_url or "ONCE Campfire"
        initial = (server_name[:2] or "CF").upper()
        store["workspaces"] = [{
            "id": "campfire",
            "name": server_name,
            "initial": initial,
            "color": "#ea580c",
            "unread": False,
            "mentions": 0,
        }]

        members = {}
        try:
            for u in client.fetch_users():
                uid = str(u.get("value") or u.get("id") or "")
                name = str(u.get("name") or "User")
                if not uid:
                    continue
                members[uid] = make_member(
                    uid, name, is_self=(uid == self_id), self_email=target_email
                )
        except CampfireError:
            pass

        if self_id not in members:
            members[self_id] = make_member(
                self_id, self_name, is_self=True, self_email=target_email
            )
        else:
            members[self_id]["status"] = "online"
            members[self_id]["email"] = target_email or members[self_id].get("email")

        store["members"] = members

        sidebar = client.fetch_sidebar()
        sidebar_streams = sidebar.get("streams") or []
        apply_sidebar(store, sidebar)

        room_streams = {}
        rid = home.get("room_id")
        if rid:
            ingest_room_page(store, self_id, room_streams, home, base_url=target_url)
            store["channel_id"] = rid
        elif store["channels"]:
            first_id = next(iter(store["channels"]))
            store["channel_id"] = first_id
            try:
                page = client.fetch_room(first_id)
                ingest_room_page(store, self_id, room_streams, page, base_url=target_url)
            except CampfireError:
                pass

        return {
            "self_id": self_id,
            "cable_path": cable_path,
            "room_streams": room_streams,
            "sidebar_streams": sidebar_streams,
            "store": store,
        }

    def _ingest_room(self, store, page):
        ingest_room_page(store, self.self_id, self._room_streams, page, base_url=self.url)

    def _start_cable(self, _meta):
        if self.client is None:
            return
        ws_url = self.client.cable_ws_url(self.cable_path)
        self._cable_connected_once = False
        self._needs_resync = False
        self._resync_retry_due = 0.0
        self.cable = ActionCableClient(
            ws_url=ws_url,
            cookie_header=self.client.cookie_header(),
            origin=self.client.origin,
            user_agent=USER_AGENT,
            on_wake=self._on_wake,
        )
        self.cable.subscribe({"channel": "UnreadRoomsChannel"})
        self.cable.subscribe({"channel": "ReadRoomsChannel"})
        for s in self._sidebar_streams:
            self.cable.subscribe({"channel": s["channel"], "signed_stream_name": s["signed_stream_name"]})
        self.cable.start()
        active = self.store.get("channel_id")
        if active:
            self._subscribe_active_room(active)

    def _subscribe_active_room(self, rid):
        if self.cable is None or not rid:
            return
        prev = self._subscribed_room_id
        prev_stream = self._subscribed_room_stream
        if prev and prev != rid:
            try:
                prev_int = int(prev)
                self.cable.unsubscribe({"channel": "TypingNotificationsChannel", "room_id": prev_int})
                self.cable.unsubscribe({"channel": "PresenceChannel", "room_id": prev_int})
            except ValueError:
                pass
            if prev_stream:
                self.cable.unsubscribe({
                    "channel": "RoomMessagesChannel",
                    "signed_stream_name": prev_stream,
                })
        elif prev == rid and prev_stream and prev_stream != self._room_streams.get(rid):
            self.cable.unsubscribe({
                "channel": "RoomMessagesChannel",
                "signed_stream_name": prev_stream,
            })

        self._subscribed_room_id = rid
        stream = self._room_streams.get(rid)
        self._subscribed_room_stream = stream
        if stream:
            self.cable.subscribe({"channel": "RoomMessagesChannel", "signed_stream_name": stream})
        try:
            rid_int = int(rid)
            self.cable.subscribe({"channel": "TypingNotificationsChannel", "room_id": rid_int})
            self.cable.subscribe({"channel": "PresenceChannel", "room_id": rid_int})
        except ValueError:
            pass
        self._last_presence_refresh = time.time()

    def _refresh_sidebar(self, now=None):
        if self.client is None:
            return False
        ts = time.time() if now is None else now
        try:
            sidebar = self.client.fetch_sidebar()
            apply_sidebar(self.store, sidebar)
            new_streams = sidebar.get("streams") or []
            if new_streams:
                self._sidebar_streams = new_streams
                if self.cable is not None:
                    for s in new_streams:
                        self.cable.subscribe({
                            "channel": s["channel"],
                            "signed_stream_name": s["signed_stream_name"],
                        })
            self._last_sidebar_refresh = ts
            return True
        except CampfireError:
            return False

    def _resync_after_reconnect(self):
        if self.client is None:
            return False
        now = time.time()
        try:
            sidebar = self.client.fetch_sidebar()
            apply_sidebar(self.store, sidebar)
            new_streams = sidebar.get("streams") or []
            if new_streams:
                self._sidebar_streams = new_streams
                if self.cable is not None:
                    for s in new_streams:
                        self.cable.subscribe({
                            "channel": s["channel"],
                            "signed_stream_name": s["signed_stream_name"],
                        })
            self._last_sidebar_refresh = now
            self._sidebar_refresh_due = 0.0

            rid = self.store.get("channel_id")
            if rid:
                focus_mid = (
                    self.store.get("focused_message_id")
                    if self._viewing_history_room == rid
                    else None
                )
                page = self._fetch_room_for_focus(rid, focus_mid)
                self._ingest_room(self.store, page)
                self._subscribe_active_room(rid)

            self._needs_resync = False
            self._resync_retry_due = 0.0
            return True
        except CampfireError:
            self._needs_resync = True
            self._resync_retry_due = now + _RESYNC_RETRY_DELAY
            return False

    def step(self):
        """Process queued ActionCable events and run pending refresh/presence/typing timers."""
        changed = False
        now = time.time()

        if self.cable is not None:
            for kind, ident, payload in self.cable.drain_events():
                if self._handle_cable_event(kind, ident, payload):
                    changed = True

            if self._needs_resync and self.cable.connected and now >= self._resync_retry_due:
                if self._resync_after_reconnect():
                    changed = True

            if self._sidebar_refresh_due and now >= self._sidebar_refresh_due:
                self._sidebar_refresh_due = 0.0
                if self._refresh_sidebar(now):
                    changed = True

            if self.cable.connected and self._subscribed_room_id and (now - self._last_presence_refresh >= 45.0):
                self._last_presence_refresh = now
                try:
                    self.cable.perform(
                        {"channel": "PresenceChannel", "room_id": int(self._subscribed_room_id)},
                        {"action": "refresh"},
                    )
                except ValueError:
                    pass
        elif self._sidebar_refresh_due and now >= self._sidebar_refresh_due:
            self._sidebar_refresh_due = 0.0
            if self._refresh_sidebar(now):
                changed = True

        expired = [k for k, exp in self._typing_expires.items() if now >= exp]
        if expired:
            for k in expired:
                self._typing_expires.pop(k, None)
            self._rebuild_typing()
            changed = True

        return changed

    def _rebuild_typing(self):
        typing = {}
        for (rid, name) in self._typing_expires:
            typing.setdefault(rid, []).append(name)
        self.store["typing"] = typing

    def _handle_cable_event(self, kind, ident, payload):
        if kind == "disconnected":
            self._needs_resync = True
            return True
        if kind == "resync_needed":
            self._needs_resync = True
            self._resync_retry_due = 0.0
            if self.cable is not None and self.cable.connected:
                self._resync_after_reconnect()
            return True
        if kind == "connected":
            should_resync = self._cable_connected_once or self._needs_resync
            self._cable_connected_once = True
            if should_resync:
                self._resync_after_reconnect()
            return True
        if kind != "message" or not isinstance(ident, dict):
            return False

        ch_name = ident.get("channel")
        if ch_name == "TypingNotificationsChannel" and isinstance(payload, dict):
            user = payload.get("user") or {}
            uid = str(user.get("id") or "")
            name = str(user.get("name") or "")
            rid = str(ident.get("room_id") or "")
            if not rid or not name or uid == self.self_id:
                return False
            if payload.get("action") == "start":
                self._typing_expires[(rid, name)] = time.time() + 5.0
            else:
                self._typing_expires.pop((rid, name), None)
            self._rebuild_typing()
            return True

        if ch_name == "UnreadRoomsChannel":
            data = json.loads(payload) if isinstance(payload, str) else payload
            if isinstance(data, dict):
                rid = str(data.get("roomId") or data.get("room_id") or "")
                ch = self.store["channels"].get(rid)
                if ch and rid != self.store.get("channel_id"):
                    ch["unread"] = True
                    return True
            return False

        if ch_name == "ReadRoomsChannel":
            data = json.loads(payload) if isinstance(payload, str) else payload
            if isinstance(data, dict):
                rid = str(data.get("room_id") or data.get("roomId") or "")
                ch = self.store["channels"].get(rid)
                if ch:
                    ch["unread"] = False
                    return True
            return False

        if ch_name == "RoomMessagesChannel" and isinstance(payload, str):
            return self._apply_room_turbo(payload)

        if ch_name == "Turbo::StreamsChannel" and isinstance(payload, str):
            if self.client is not None:
                now = time.time()
                if now - self._last_sidebar_refresh >= self._sidebar_refresh_interval:
                    self._sidebar_refresh_due = 0.0
                    return self._refresh_sidebar(now)
                due = self._last_sidebar_refresh + self._sidebar_refresh_interval
                if not self._sidebar_refresh_due or due < self._sidebar_refresh_due:
                    self._sidebar_refresh_due = due
        return False

    def _apply_room_turbo(self, html):
        changed = False
        for frame in parse_turbo_streams(html):
            action = frame["action"]
            target = frame["target"]
            inner = frame["html"]

            m_room = _ROOM_MSGS_TARGET_RE.match(target)
            if action == "append" and m_room:
                rid = m_room.group(1)
                for raw in parse_messages(inner):
                    self._upsert_message(rid, raw)
                    changed = True
                continue

            m_pres = _PRES_TARGET_RE.match(target)
            if action == "replace" and m_pres:
                _pid, body, atts = parse_presentation_fragment(inner)
                found = self._find_message_by_key(m_pres.group(1))
                if found is not None:
                    rid, msg = found
                    msg["body"] = body
                    msg["edited"] = True
                    msg["attachments"] = convert_attachments(atts, base_url=self.url)
                    rebuild_channel_files(self.store, rid)
                    changed = True
                continue

            m_msg = _MSG_TARGET_RE.match(target)
            if action == "remove" and m_msg:
                key = m_msg.group(1)
                for rid, msgs in self.store["messages"].items():
                    before = len(msgs)
                    msgs[:] = [x for x in msgs if x.get("client_message_id") != key]
                    if len(msgs) != before:
                        rebuild_channel_files(self.store, rid)
                        changed = True
                continue

            m_boosts = _BOOSTS_TARGET_RE.match(target)
            if action == "append" and m_boosts:
                found = self._find_message_by_key(m_boosts.group(1))
                msg = found[1] if found is not None else None
                if msg is not None:
                    boosts = msg.setdefault("_boosts", [])
                    existing_ids = {b["id"] for b in boosts}
                    for b in parse_boost(inner):
                        if b["id"] not in existing_ids:
                            boosts.append(b)
                            existing_ids.add(b["id"])
                    msg["reactions"] = aggregate_reactions(boosts, self.self_id, self.store["members"])
                    changed = True
                continue

            m_boost = _BOOST_TARGET_RE.match(target)
            if action == "remove" and m_boost:
                bid = m_boost.group(1)
                for msgs in self.store["messages"].values():
                    for msg in msgs:
                        boosts = msg.get("_boosts")
                        if boosts and any(b["id"] == bid for b in boosts):
                            msg["_boosts"] = [b for b in boosts if b["id"] != bid]
                            msg["reactions"] = aggregate_reactions(
                                msg["_boosts"], self.self_id, self.store["members"]
                            )
                            changed = True
        return changed

    def _find_message_with_room(self, mid):
        target = str(mid)
        for rid, msgs in self.store["messages"].items():
            for m in msgs:
                if m.get("id") == target:
                    return rid, m
        return None

    def _find_message_by_key(self, key):
        """Find a message by its DOM key, the client_message_id."""
        for rid, msgs in self.store["messages"].items():
            for m in msgs:
                if m.get("client_message_id") == key:
                    return rid, m
        return None

    def _find_message_any(self, mid):
        found = self._find_message_with_room(mid)
        return found[1] if found is not None else None

    def _upsert_message(self, rid, raw):
        converted = convert_message(self.store, self.self_id, raw, base_url=self.url)
        msgs = self.store["messages"].setdefault(str(rid), [])
        for idx, existing in enumerate(msgs):
            if existing.get("id") == converted["id"] or (
                converted["client_message_id"]
                and existing.get("client_message_id") == converted["client_message_id"]
            ):
                msgs[idx] = converted
                rebuild_channel_files(self.store, rid)
                return
        msgs.append(converted)
        rebuild_channel_files(self.store, rid)

    def _fetch_room_for_focus(self, rid, focus_mid=None):
        page = self.client.fetch_room(rid, message_id=focus_mid)
        if not focus_mid:
            return page
        target = str(focus_mid)
        msgs = list(page.get("messages") or [])
        if any(str(m.get("id")) == target for m in msgs):
            return page

        target_int = _try_int(target)
        seen_ids = {str(m.get("id")) for m in msgs}
        for _ in range(_MAX_JUMP_BACK_PAGES):
            if not msgs:
                break
            oldest_id = str(msgs[0].get("id") or "")
            if not oldest_id:
                break
            oldest_int = _try_int(oldest_id)
            if target_int is not None and oldest_int is not None and oldest_int <= target_int:
                break
            older = self.client.fetch_messages(rid, before=oldest_id)
            fresh = [m for m in older if str(m.get("id")) not in seen_ids]
            if not fresh:
                break
            for m in fresh:
                seen_ids.add(str(m.get("id")))
            msgs = fresh + msgs
            if target in seen_ids:
                break

        page["messages"] = msgs
        return page

    def handle_command(self, msg, rt):
        """Handle Chorus UI commands when the Campfire backend is active."""
        cmd = msg.get("cmd")
        store = self.store

        if cmd == "open_channel":
            rid = str(msg.get("channel_id") or "")
            if not rid or self.client is None:
                return
            focus_mid = str(msg.get("focus_message_id") or "") or None
            store["channel_id"] = rid
            store["view"] = "feed"
            store["focused_message_id"] = None
            store["focused_reply_id"] = None
            if rid in store["channels"]:
                store["channels"][rid]["unread"] = False
            try:
                page = self._fetch_room_for_focus(rid, focus_mid)
                self._ingest_room(store, page)
                self._subscribe_active_room(rid)
                if focus_mid:
                    loaded = any(m.get("id") == focus_mid for m in store["messages"].get(rid, []))
                    if loaded:
                        store["focused_message_id"] = focus_mid
                        store["focus_seq"] = int(store.get("focus_seq", 0)) + 1
                        self._viewing_history_room = rid
                    else:
                        self._viewing_history_room = None
                        rt.set_toast("Could not find that message in room history", "muted")
                else:
                    self._viewing_history_room = None
            except CampfireError as exc:
                rt.set_toast(f"Campfire error: {exc}", "muted")
            return

        if cmd == "send_message":
            rid = store.get("channel_id")
            text = (msg.get("text") or "").strip()
            if not rid or not text or self.client is None:
                return
            client_mid = str(uuid.uuid4())
            try:
                if self._viewing_history_room == rid:
                    page = self.client.fetch_room(rid)
                    self._ingest_room(store, page)
                    self._viewing_history_room = None
                    store["focused_message_id"] = None
                echoed = self.client.send_message(rid, text, client_message_id=client_mid)
                if echoed:
                    self._upsert_message(rid, echoed)
                else:
                    page = self.client.fetch_room(rid)
                    self._ingest_room(store, page)
            except CampfireError as exc:
                rt.set_toast(f"Could not send message: {exc}", "muted")
            return

        if cmd == "edit_message":
            rid = str(msg.get("channel_id") or store.get("channel_id") or "")
            mid = str(msg.get("message_id") or "")
            text = (msg.get("text") or "").strip()
            if not rid or not mid or not text or self.client is None:
                return
            try:
                self.client.edit_message(rid, mid, text)
                target = self._find_message_any(mid)
                if target:
                    target["body"] = text
                    target["edited"] = True
            except CampfireError as exc:
                rt.set_toast(f"Could not edit message: {exc}", "muted")
            return

        if cmd == "delete_message":
            rid = str(msg.get("channel_id") or store.get("channel_id") or "")
            mid = str(msg.get("message_id") or "")
            if not rid or not mid or self.client is None:
                return
            try:
                self.client.delete_message(rid, mid)
                msgs = store["messages"].get(rid, [])
                msgs[:] = [m for m in msgs if m.get("id") != mid]
                rebuild_channel_files(store, rid)
            except CampfireError as exc:
                rt.set_toast(f"Could not delete message: {exc}", "muted")
            return

        if cmd == "toggle_reaction":
            mid = str(msg.get("message_id") or "")
            emoji = (msg.get("emoji") or "").strip()
            if not mid or not emoji or self.client is None:
                return
            target = self._find_message_any(mid)
            if target is None:
                return
            boosts = target.setdefault("_boosts", [])
            mine = next(
                (b for b in boosts if b.get("content") == emoji and str(b.get("booster_id")) == self.self_id),
                None,
            )
            try:
                if mine:
                    self.client.remove_boost(mid, mine["id"])
                    target["_boosts"] = [b for b in boosts if b["id"] != mine["id"]]
                else:
                    html = self.client.add_boost(mid, emoji)
                    parsed = parse_boost(html)
                    if parsed:
                        existing_ids = {b["id"] for b in boosts}
                        for b in parsed:
                            if b["id"] not in existing_ids:
                                boosts.append(b)
                    else:
                        boosts.append({"id": f"local-{int(time.time() * 1000)}", "booster_id": self.self_id, "content": emoji})
                target["reactions"] = aggregate_reactions(target["_boosts"], self.self_id, store["members"])
            except CampfireError as exc:
                rt.set_toast(f"Could not update boost: {exc}", "muted")
            return

        if cmd == "set_notifications":
            rid = str(msg.get("channel_id") or store.get("channel_id") or "")
            level = msg.get("level")
            inv = {"all": "everything", "mentions": "mentions", "none": "nothing"}.get(level)
            if rid and inv and self.client is not None:
                try:
                    self.client.set_involvement(rid, inv)
                    ch = store["channels"].get(rid)
                    if ch:
                        ch["notifications"] = level
                        ch["muted"] = (level == "none")
                except CampfireError as exc:
                    rt.set_toast(f"Could not update notifications: {exc}", "muted")
            return

        if cmd == "create_channel":
            name = (msg.get("name") or "").strip()
            private = bool(msg.get("private"))
            if not name or self.client is None:
                return
            try:
                new_id = self.client.create_room(name, private=private, user_ids=[self.self_id] if private else None)
                self._refresh_sidebar()
                if new_id:
                    page = self.client.fetch_room(new_id)
                    self._ingest_room(store, page)
                    store["channel_id"] = new_id
                    store["view"] = "feed"
                    self._viewing_history_room = None
                    self._subscribe_active_room(new_id)
                rt.set_toast(f"Created #{name} on Campfire")
            except CampfireError as exc:
                rt.set_toast(f"Could not create room: {exc}", "muted")
            return

        if cmd in ("confirm_picker", "quick_dm"):
            ids = [str(i) for i in (msg.get("member_ids") or []) if str(i) != self.self_id]
            if cmd == "quick_dm" and msg.get("member_id"):
                ids = [str(msg["member_id"])]
            store["picker_mode"] = None
            store["profile_id"] = None
            if not ids or self.client is None:
                return
            try:
                rid = self.client.create_direct(ids)
                self._refresh_sidebar()
                if rid:
                    page = self.client.fetch_room(rid)
                    self._ingest_room(store, page)
                    store["channel_id"] = rid
                    store["view"] = "feed"
                    self._viewing_history_room = None
                    self._subscribe_active_room(rid)
                    text = (msg.get("text") or "").strip()
                    if text:
                        echoed = self.client.send_message(rid, text)
                        if echoed:
                            self._upsert_message(rid, echoed)
            except CampfireError as exc:
                rt.set_toast(f"Could not start Ping: {exc}", "muted")
            return

        if cmd == "search_update":
            cfg = store.setdefault("search", {"query": "", "tokens": [], "sort": "newest"})
            query_changed = "query" in msg
            if query_changed:
                cfg["query"] = str(msg["query"])
                store["campfire_search_results"] = None
                store["campfire_search_query"] = ""
            if "sort" in msg:
                requested_sort = "relevant" if msg["sort"] == "relevance" else msg["sort"]
                if requested_sort in ("newest", "oldest", "relevant"):
                    cfg["sort"] = requested_sort
            if msg.get("clear"):
                cfg["query"] = ""
                cfg["tokens"] = []
                store["campfire_search_results"] = None
                store["campfire_search_query"] = ""
                return
            q = cfg["query"].strip()
            if not q:
                store["campfire_search_results"] = None
                store["campfire_search_query"] = ""
                return
            if self.client is not None and (query_changed or store.get("campfire_search_results") is None):
                try:
                    raw_hits = self.client.search(q)
                    store["campfire_search_results"] = [
                        format_search_hit(store, self.self_id, r, seq=idx, base_url=self.url)
                        for idx, r in enumerate(raw_hits)
                    ]
                    store["campfire_search_query"] = q
                except CampfireError as exc:
                    store["campfire_search_results"] = None
                    store["campfire_search_query"] = ""
                    rt.set_toast(f"Search failed: {exc}", "muted")
            return

        if cmd == "search_add_token":
            tok = msg.get("token")
            if isinstance(tok, dict) and tok.get("id"):
                cfg = store.setdefault("search", {"query": "", "tokens": [], "sort": "newest"})
                tokens = cfg.setdefault("tokens", [])
                if not any(t.get("id") == tok["id"] for t in tokens):
                    tokens.append(tok)
            return

        if cmd == "search_remove_token":
            tid = msg.get("id")
            cfg = store.setdefault("search", {"query": "", "tokens": [], "sort": "newest"})
            cfg["tokens"] = [t for t in cfg.get("tokens", []) if t.get("id") != tid]
            return

        if cmd == "search_jump":
            sid = str(msg.get("id") or "")
            if ":" in sid:
                rid, mid = sid.split(":", 1)
                self.handle_command({"cmd": "open_channel", "channel_id": rid, "focus_message_id": mid}, rt)
            return

        if cmd == "refresh_campfire":
            if self.client is None:
                return
            try:
                sidebar = self.client.fetch_sidebar()
                apply_sidebar(store, sidebar)
                self._last_sidebar_refresh = time.time()
                self._sidebar_refresh_due = 0.0
                rid = store.get("channel_id")
                if rid:
                    self._ingest_room(store, self.client.fetch_room(rid))
                    self._viewing_history_room = None
                rt.set_toast("Synced with ONCE Campfire")
            except CampfireError as exc:
                rt.set_toast(f"Refresh failed: {exc}", "muted")
            return

        if cmd == "set_view":
            view = msg.get("view", "feed")
            if view in ("feed", "activity", "browser", "search"):
                store["view"] = view
        elif cmd == "set_drawer":
            drawer = msg.get("drawer")
            if drawer in (None, "members", "details"):
                store["drawer"] = drawer
        elif cmd == "toggle_star":
            rid = str(msg.get("channel_id") or store.get("channel_id") or "")
            if rid in store["channels"]:
                store["channels"][rid]["starred"] = not store["channels"][rid].get("starred")
        elif cmd == "open_profile":
            mid = str(msg.get("member_id") or "")
            if mid in store["members"]:
                store["profile_id"] = mid
        elif cmd == "close_profile":
            store["profile_id"] = None
        elif cmd == "open_picker":
            store["picker_mode"] = msg.get("mode", "new-dm")
        elif cmd == "close_picker":
            store["picker_mode"] = None
        elif cmd == "dismiss_toast":
            store["toast"] = None
        elif cmd == "clear_focus":
            store["focused_message_id"] = None
            store["focused_reply_id"] = None
            rid = store.get("channel_id")
            if self._viewing_history_room == rid and rid and self.client is not None:
                try:
                    self._ingest_room(store, self.client.fetch_room(rid))
                except CampfireError:
                    pass
                self._viewing_history_room = None
