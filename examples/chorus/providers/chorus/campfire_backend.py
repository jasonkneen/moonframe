"""Campfire backend adapter translating `basecamp/once-campfire` into Chorus state."""

from datetime import datetime
import hashlib
import json
import os
import re
import time
from urllib.parse import urlparse
import uuid

from campfire_client import CampfireClient, CampfireError, USER_AGENT
from campfire_parse import (
    parse_boost,
    parse_messages,
    parse_presentation_fragment,
    parse_turbo_streams,
)
from campfire_ws import ActionCableClient


AVATAR_PALETTE = [
    "#ea580c",
    "#4f46e5",
    "#0d9488",
    "#d97706",
    "#db2777",
    "#2563eb",
    "#7c3aed",
    "#16a34a",
]

CAMPFIRE_CAPABILITIES = {
    "threads": False,
    "voice": False,
    "polls": False,
    "pins": False,
    "bookmarks": False,
    "create_channel": True,
    "live_ws": True,
}

_PRES_TARGET_RE = re.compile(r"^presentation_message_(\d+)$")
_MSG_TARGET_RE = re.compile(r"^message_(\d+)$")
_BOOSTS_TARGET_RE = re.compile(r"^boosts_message_(\d+)$")
_BOOST_TARGET_RE = re.compile(r"^boost_(\d+)$")
_ROOM_MSGS_TARGET_RE = re.compile(r"^room_(\d+)_messages$")


def _color_for(key):
    digest = hashlib.sha256(str(key or "").encode("utf-8")).digest()
    return AVATAR_PALETTE[digest[0] % len(AVATAR_PALETTE)]


def _handle_for(name):
    slug = re.sub(r"[^a-z0-9]+", "-", (name or "user").lower()).strip("-")
    return slug or "user"


def _fmt_time(ts_ms):
    if not ts_ms:
        dt = datetime.now()
    else:
        dt = datetime.fromtimestamp(ts_ms / 1000.0)
    today = datetime.now().date()
    if dt.date() == today:
        date_label = "Today"
    else:
        date_label = dt.strftime("%b %-d, %Y")
    time_label = dt.strftime("%-I:%M %p")
    return date_label, time_label, int(dt.timestamp())


def _aggregate_reactions(boosts, self_id, members):
    grouped = {}
    order = []
    for b in boosts or []:
        emoji = (b.get("content") or "").strip()
        if not emoji:
            continue
        if emoji not in grouped:
            grouped[emoji] = {"emoji": emoji, "count": 0, "mine": False, "names": []}
            order.append(emoji)
        g = grouped[emoji]
        g["count"] += 1
        bid = str(b.get("booster_id") or "")
        if bid and bid == str(self_id):
            g["mine"] = True
            g["names"].append("You")
        else:
            m = members.get(bid)
            g["names"].append(m["name"] if m else "Teammate")
    out = []
    for emoji in order:
        g = grouped[emoji]
        out.append({
            "emoji": g["emoji"],
            "count": g["count"],
            "mine": g["mine"],
            "tooltip": ", ".join(g["names"][:6]),
        })
    return out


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
        self.self_id = ""
        self.cable_path = "/cable"
        self._room_streams = {}
        self._subscribed_room_id = None
        self._subscribed_room_stream = None
        self._typing_expires = {}
        self._last_presence_refresh = 0.0
        self._last_sidebar_refresh = 0.0
        self.store = self._empty_store()
        self._load_saved_config()

    def _empty_store(self):
        return {
            "backend": "campfire",
            "demo_mode": False,
            "self_id": "self",
            "capabilities": dict(CAMPFIRE_CAPABILITIES),
            "view": "feed",
            "drawer": None,
            "workspace_id": "campfire",
            "workspaces": [],
            "folders": [],
            "channel_id": None,
            "channels": {},
            "voice_channels": [],
            "members": {},
            "messages": {},
            "typing": {},
            "activity": [],
            "search": {"query": "", "tokens": [], "sort": "newest"},
            "campfire_search_results": None,
            "toast": None,
            "focused_message_id": None,
            "focused_reply_id": None,
            "focus_seq": 0,
            "events_triggered": 0,
            "next_id": 100,
        }

    def status_dict(self):
        return {
            "url": self.url,
            "email": self.email,
            "connected": self.connected,
            "live_ws": bool(self.cable and self.cable.connected),
            "error": self.error,
            "server_name": self._server_name(),
            "has_saved_session": bool(self._saved_cookie),
        }

    def _server_name(self):
        if not self.url:
            return "ONCE Campfire"
        host = urlparse(self.url).hostname or self.url
        return host

    def _load_saved_config(self):
        self._saved_cookie = None
        try:
            with open(self.config_path, encoding="utf-8") as fh:
                data = json.load(fh)
            if isinstance(data, dict):
                self.url = str(data.get("url") or "")
                self.email = str(data.get("email") or "")
                self._saved_cookie = data.get("session_token") or None
        except (OSError, ValueError):
            pass

    def _save_config(self, save_cookie=True):
        try:
            os.makedirs(os.path.dirname(self.config_path), exist_ok=True)
            payload = {
                "url": self.url,
                "email": self.email,
                "session_token": (self.client.get_session_cookie() if (save_cookie and self.client) else None),
            }
            tmp = self.config_path + ".tmp"
            fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
            with os.fdopen(fd, "w", encoding="utf-8") as fh:
                fh.write(json.dumps(payload, indent=2) + "\n")
            os.replace(tmp, self.config_path)
            self._saved_cookie = payload["session_token"]
        except OSError:
            pass

    def connect(self, url, email="", password="", cookie=None, save_session=True):
        """Authenticate against a Campfire instance and populate the initial store."""
        self.disconnect(clear_saved=False)
        self.error = None
        try:
            client = CampfireClient(url)
            self.url = client.base_url
            self.email = (email or "").strip()

            token = (cookie or "").strip() or (self._saved_cookie if (not password and self._saved_cookie) else "")
            if password:
                if not self.email:
                    raise CampfireError("Email address is required when signing in with a password")
                home = client.login(self.email, password)
            elif token:
                client.set_session_cookie(token)
                home = client.fetch_home()
            else:
                raise CampfireError("Enter your password or a Campfire session_token cookie")

            self.client = client
            self._bootstrap(home)
            self.connected = True
            self._save_config(save_cookie=save_session)
            self._start_cable(home.get("meta") or {})
            return True, None
        except CampfireError as exc:
            self.error = str(exc)
            self.connected = False
            self.client = None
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
        self._subscribed_room_id = None
        self._subscribed_room_stream = None
        self._typing_expires = {}
        if clear_saved:
            self._saved_cookie = None
            self._save_config(save_cookie=False)

    def _bootstrap(self, home):
        meta = home.get("meta") or {}
        self.self_id = str(meta.get("user_id") or "self")
        self_name = meta.get("user_name") or self.email or "Me"
        self.cable_path = meta.get("cable_url") or "/cable"

        store = self._empty_store()
        store["self_id"] = self.self_id
        server_name = self._server_name()
        initial = (server_name[:2] or "CF").upper()
        store["workspaces"] = [{
            "id": "campfire",
            "name": server_name,
            "initial": initial,
            "color": "#ea580c",
            "unread": False,
            "mentions": 0,
        }]

        # Load member directory from Campfire's native JSON endpoint
        members = {}
        try:
            for u in self.client.fetch_users():
                uid = str(u.get("value") or u.get("id") or "")
                name = str(u.get("name") or "User")
                if not uid:
                    continue
                members[uid] = self._make_member(uid, name, is_self=(uid == self.self_id))
        except CampfireError:
            pass

        if self.self_id not in members:
            members[self.self_id] = self._make_member(self.self_id, self_name, is_self=True)
        else:
            members[self.self_id]["status"] = "online"
            members[self.self_id]["email"] = self.email or members[self.self_id].get("email")

        store["members"] = members

        # Load sidebar rooms & DMs
        sidebar = self.client.fetch_sidebar()
        self._sidebar_streams = sidebar.get("streams") or []
        self._apply_sidebar(store, sidebar)

        # Populate the initial room returned by `home`
        rid = home.get("room_id")
        if rid:
            self._ingest_room_page(store, home)
            store["channel_id"] = rid
        elif store["channels"]:
            first_id = next(iter(store["channels"]))
            store["channel_id"] = first_id
            try:
                page = self.client.fetch_room(first_id)
                self._ingest_room_page(store, page)
            except CampfireError:
                pass

        self.store = store
        self._last_sidebar_refresh = time.time()

    def _make_member(self, uid, name, is_self=False):
        return {
            "id": str(uid),
            "name": name,
            "handle": _handle_for(name),
            "title": "Campfire Member",
            "status": "online" if is_self else "offline",
            "avatar_color": _color_for(uid),
            "color": _color_for(uid),
            "group": "Online" if is_self else "Members",
            "email": self.email if is_self else None,
        }

    def _ensure_member(self, store, uid, name=None):
        uid = str(uid or "unknown")
        if uid not in store["members"]:
            store["members"][uid] = self._make_member(uid, name or f"User {uid}")
        elif name and store["members"][uid]["name"].startswith("User "):
            store["members"][uid]["name"] = name
            store["members"][uid]["handle"] = _handle_for(name)
        return store["members"][uid]

    def _apply_sidebar(self, store, sidebar):
        channels = store["channels"]
        seen = set()
        for entry in sidebar.get("shared", []):
            rid = str(entry["id"])
            seen.add(rid)
            existing = channels.get(rid) or {}
            channels[rid] = {
                "id": rid,
                "workspace_id": "campfire",
                "name": entry["name"],
                "kind": existing.get("kind", "public"),
                "topic": existing.get("topic", "ONCE Campfire room"),
                "description": existing.get("description", ""),
                "starred": bool(existing.get("starred", False)),
                "unread": bool(entry.get("unread")),
                "muted": existing.get("muted", False),
                "mentions": 0,
                "notifications": existing.get("notifications", "mentions"),
                "joined": True,
                "is_dm": False,
                "member_count": max(1, len(store["members"])),
                "tags": ["campfire"],
                "activity": "Live",
                "files": existing.get("files", []),
            }
        for entry in sidebar.get("direct", []):
            rid = str(entry["id"])
            seen.add(rid)
            existing = channels.get(rid) or {}
            channels[rid] = {
                "id": rid,
                "workspace_id": "campfire",
                "name": entry["name"],
                "kind": "dm",
                "is_dm": True,
                "topic": f"Direct message with {entry['name']}",
                "unread": bool(entry.get("unread")),
                "muted": existing.get("muted", False),
                "mentions": 0,
                "joined": True,
                "color": _color_for(entry["name"]),
                "files": existing.get("files", []),
            }
        for rid in list(channels.keys()):
            if rid not in seen and rid != store.get("channel_id"):
                channels.pop(rid, None)

    def _convert_message(self, store, raw):
        aid = str(raw.get("author_id") or "unknown")
        self._ensure_member(store, aid, raw.get("author_name"))
        date_label, time_label, ts_sec = _fmt_time(raw.get("ts_ms"))
        boosts = raw.get("boosts") or []
        atts = []
        for att in raw.get("attachments") or []:
            atts.append({
                "name": att.get("name", "attachment"),
                "detail": att.get("url") or "Campfire attachment",
                "kind": att.get("kind", "doc"),
            })
        return {
            "id": str(raw["id"]),
            "entry": "message",
            "author_id": aid,
            "client_message_id": raw.get("client_message_id") or "",
            "ts": ts_sec,
            "date": date_label,
            "time": time_label,
            "short_time": time_label,
            "body": raw.get("body") or "",
            "edited": bool(raw.get("edited")),
            "attachments": atts,
            "_boosts": boosts,
            "reactions": _aggregate_reactions(boosts, self.self_id, store["members"]),
        }

    def _ingest_room_page(self, store, page):
        rid = str(page.get("room_id") or "")
        if not rid:
            return
        ch = store["channels"].get(rid)
        if ch is None:
            is_dm = page.get("kind") == "dm"
            ch = {
                "id": rid,
                "workspace_id": "campfire",
                "name": page.get("name") or f"Room {rid}",
                "kind": page.get("kind") or "public",
                "is_dm": is_dm,
                "topic": "ONCE Campfire room",
                "unread": False,
                "muted": False,
                "mentions": 0,
                "joined": True,
                "files": [],
            }
            store["channels"][rid] = ch
        else:
            if page.get("name"):
                ch["name"] = page["name"]
            if page.get("kind"):
                ch["kind"] = page["kind"]
                ch["is_dm"] = page["kind"] == "dm"

        inv = page.get("involvement") or "mentions"
        ch["notifications"] = {"everything": "all", "mentions": "mentions", "nothing": "none", "invisible": "none"}.get(inv, "mentions")
        ch["muted"] = inv in ("nothing", "invisible")
        ch["unread"] = False

        if page.get("signed_stream_name"):
            self._room_streams[rid] = page["signed_stream_name"]

        converted = [self._convert_message(store, m) for m in page.get("messages", [])]
        store["messages"][rid] = converted
        ch["files"] = [
            {"name": a["name"], "detail": a.get("detail", ""), "kind": a.get("kind", "doc")}
            for msg in converted
            for a in (msg.get("attachments") or [])
        ]

    def _start_cable(self, meta):
        if self.client is None:
            return
        ws_url = self.client.cable_ws_url(self.cable_path)
        self.cable = ActionCableClient(
            ws_url=ws_url,
            cookie_header=self.client.cookie_header(),
            origin=self.client.origin,
            user_agent=USER_AGENT,
            on_wake=self._on_wake,
        )
        self.cable.subscribe({"channel": "UnreadRoomsChannel"})
        self.cable.subscribe({"channel": "ReadRoomsChannel"})
        for s in getattr(self, "_sidebar_streams", []):
            self.cable.subscribe({"channel": s["channel"], "signed_stream_name": s["signed_stream_name"]})
        self.cable.start()
        active = self.store.get("channel_id")
        if active:
            self._subscribe_active_room(active)

    def _subscribe_active_room(self, rid):
        if self.cable is None or not rid:
            return
        prev = self._subscribed_room_id
        if prev and prev != rid:
            try:
                prev_int = int(prev)
                self.cable.unsubscribe({"channel": "TypingNotificationsChannel", "room_id": prev_int})
                self.cable.unsubscribe({"channel": "PresenceChannel", "room_id": prev_int})
            except ValueError:
                pass
            if self._subscribed_room_stream:
                self.cable.unsubscribe({
                    "channel": "RoomMessagesChannel",
                    "signed_stream_name": self._subscribed_room_stream,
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

    def step(self):
        """Process queued ActionCable events and expire typing/presence timers."""
        changed = False
        now = time.time()

        if self.cable is not None:
            for kind, ident, payload in self.cable.drain_events():
                if self._handle_cable_event(kind, ident, payload):
                    changed = True

            # Refresh PresenceChannel every 45s while connected (Campfire expects 50s)
            if self.cable.connected and self._subscribed_room_id and (now - self._last_presence_refresh >= 45.0):
                self._last_presence_refresh = now
                try:
                    self.cable.perform(
                        {"channel": "PresenceChannel", "room_id": int(self._subscribed_room_id)},
                        {"action": "refresh"},
                    )
                except ValueError:
                    pass

        # Expire stale typing indicators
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
        if kind in ("connected", "disconnected"):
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
            if self.client is not None and (time.time() - self._last_sidebar_refresh > 1.0):
                try:
                    self._apply_sidebar(self.store, self.client.fetch_sidebar())
                    self._last_sidebar_refresh = time.time()
                    return True
                except CampfireError:
                    pass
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
                mid = m_pres.group(1)
                _pid, body, _atts = parse_presentation_fragment(inner)
                msg = self._find_message_any(mid)
                if msg is not None:
                    msg["body"] = body
                    msg["edited"] = True
                    changed = True
                continue

            m_msg = _MSG_TARGET_RE.match(target)
            if action == "remove" and m_msg:
                mid = m_msg.group(1)
                for msgs in self.store["messages"].values():
                    before = len(msgs)
                    msgs[:] = [x for x in msgs if x.get("id") != mid]
                    if len(msgs) != before:
                        changed = True
                continue

            m_boosts = _BOOSTS_TARGET_RE.match(target)
            if action == "append" and m_boosts:
                mid = m_boosts.group(1)
                msg = self._find_message_any(mid)
                if msg is not None:
                    boosts = msg.setdefault("_boosts", [])
                    existing_ids = {b["id"] for b in boosts}
                    for b in parse_boost(inner):
                        if b["id"] not in existing_ids:
                            boosts.append(b)
                            existing_ids.add(b["id"])
                    msg["reactions"] = _aggregate_reactions(boosts, self.self_id, self.store["members"])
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
                            msg["reactions"] = _aggregate_reactions(
                                msg["_boosts"], self.self_id, self.store["members"]
                            )
                            changed = True
        return changed

    def _find_message_any(self, mid):
        for msgs in self.store["messages"].values():
            for m in msgs:
                if m.get("id") == str(mid):
                    return m
        return None

    def _upsert_message(self, rid, raw):
        converted = self._convert_message(self.store, raw)
        msgs = self.store["messages"].setdefault(str(rid), [])
        for idx, existing in enumerate(msgs):
            if existing.get("id") == converted["id"] or (
                converted["client_message_id"]
                and existing.get("client_message_id") == converted["client_message_id"]
            ):
                msgs[idx] = converted
                return
        msgs.append(converted)

    def handle_command(self, msg, rt):
        """Handle Chorus UI commands when the Campfire backend is active."""
        cmd = msg.get("cmd")
        store = self.store

        if cmd == "open_channel":
            rid = str(msg.get("channel_id") or "")
            if not rid or self.client is None:
                return
            store["channel_id"] = rid
            store["view"] = "feed"
            store["focused_message_id"] = msg.get("focus_message_id")
            if rid in store["channels"]:
                store["channels"][rid]["unread"] = False
            try:
                page = self.client.fetch_room(rid)
                self._ingest_room_page(store, page)
                self._subscribe_active_room(rid)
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
                echoed = self.client.send_message(rid, text, client_message_id=client_mid)
                if echoed:
                    self._upsert_message(rid, echoed)
                else:
                    page = self.client.fetch_room(rid)
                    self._ingest_room_page(store, page)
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
                target["reactions"] = _aggregate_reactions(target["_boosts"], self.self_id, store["members"])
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
                self._apply_sidebar(store, self.client.fetch_sidebar())
                if new_id:
                    page = self.client.fetch_room(new_id)
                    self._ingest_room_page(store, page)
                    store["channel_id"] = new_id
                    store["view"] = "feed"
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
                self._apply_sidebar(store, self.client.fetch_sidebar())
                if rid:
                    page = self.client.fetch_room(rid)
                    self._ingest_room_page(store, page)
                    store["channel_id"] = rid
                    store["view"] = "feed"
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
            if "query" in msg:
                cfg["query"] = str(msg["query"])
            if "sort" in msg and msg["sort"] in ("newest", "relevance"):
                cfg["sort"] = msg["sort"]
            if msg.get("clear"):
                cfg["query"] = ""
                cfg["tokens"] = []
                store["campfire_search_results"] = None
                return
            q = cfg["query"].strip()
            if q and self.client is not None:
                try:
                    raw_hits = self.client.search(q)
                    store["campfire_search_results"] = [self._format_search_hit(r) for r in raw_hits]
                except CampfireError as exc:
                    rt.set_toast(f"Search failed: {exc}", "muted")
            else:
                store["campfire_search_results"] = None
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
                self._apply_sidebar(store, self.client.fetch_sidebar())
                rid = store.get("channel_id")
                if rid:
                    self._ingest_room_page(store, self.client.fetch_room(rid))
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

    def _format_search_hit(self, raw):
        rid = str(raw.get("room_id") or self.store.get("channel_id") or "")
        mid = str(raw.get("id") or "")
        ch = self.store["channels"].get(rid)
        ch_name = raw.get("room_name") or (ch["name"] if ch else f"Room {rid}")
        label = ch_name if (ch and ch.get("is_dm")) else f"#{ch_name}"
        author = self._ensure_member(self.store, raw.get("author_id"), raw.get("author_name"))
        date_label, time_label, _ts = _fmt_time(raw.get("ts_ms"))
        q = (self.store.get("search") or {}).get("query") or ""
        atts = [
            {"name": a.get("name", "attachment"), "detail": a.get("url"), "kind": a.get("kind", "doc")}
            for a in (raw.get("attachments") or [])
        ]
        reactions = _aggregate_reactions(raw.get("boosts") or [], self.self_id, self.store["members"])
        return {
            "id": f"{rid}:{mid}",
            "channel_id": rid,
            "workspace_id": "campfire",
            "channel": label,
            "channel_kind": (ch.get("kind", "public") if ch else "public"),
            "date": date_label,
            "author": author["name"],
            "color": author.get("avatar_color"),
            "time": time_label,
            "snippet": raw.get("body") or "(attachment)",
            "highlight": q.strip() or None,
            "attachments": atts,
            "reactions": [{"emoji": r["emoji"], "count": r["count"]} for r in reactions],
            "replies": 0,
        }
