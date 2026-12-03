"""Pure store helpers for plugged-in backends: the rooms, members and
messages a backend publishes (../../BACKENDS.md), turned into the store the
views read."""

import hashlib
from urllib.parse import urlparse

from campfire_state import color_for, fmt_time, handle_for

DEFAULT_CAPABILITIES = {
    "threads": True,
    "voice": False,
    "polls": False,
    "pins": False,
    "bookmarks": False,
    "create_channel": True,
    "live_ws": True,
}

LOCKED_BODY = "🔒 _Waiting for the keys to decrypt this message._"


class Ids:
    """Short ids for the views. A backend's ids (Matrix's `!room:server`,
    `$Event+id`, `@user:server`...) may hold characters element ids and keys
    refuse, so the store uses `r…`, `e…` and `u…` stand-ins, mapped back for
    the backend."""

    def __init__(self):
        self._raw = {}

    def ui(self, raw, kind):
        raw = str(raw or "")
        if not raw:
            return ""
        short = kind + hashlib.sha256(raw.encode("utf-8")).hexdigest()[:16]
        self._raw[short] = raw
        return short

    def room(self, raw):
        return self.ui(raw, "r")

    def event(self, raw):
        return self.ui(raw, "e")

    def user(self, raw):
        return self.ui(raw, "u")

    def raw(self, short):
        """The backend's id behind a short one; an unknown id passes through."""
        short = str(short or "")
        return self._raw.get(short, short)


def server_name(server):
    return urlparse(server).hostname or server if server else ""


def localpart(user_id):
    uid = str(user_id or "")
    if uid.startswith("@"):
        return uid[1:].split(":", 1)[0] or uid
    return uid or "someone"


def empty_store(backend):
    """A fresh store for `backend` (a PluginBackend), signed in or not."""
    name = backend._server_name()
    caps = dict(DEFAULT_CAPABILITIES)
    if isinstance(backend.info.get("capabilities"), dict):
        caps.update(backend.info["capabilities"])
    return {
        "backend": backend.id,
        "demo_mode": False,
        "self_id": backend.ids.user(backend.user_id) or "self",
        "capabilities": caps,
        "view": "feed",
        "drawer": None,
        "workspace_id": backend.id,
        "workspaces": [{
            "id": backend.id,
            "name": name,
            "initial": (name[:2] or backend.id[:2]).upper(),
            "color": backend.info.get("color") or "#0dbd8b",
            "unread": False,
            "mentions": 0,
        }],
        "folders": [],
        "channel_id": None,
        "channels": {},
        "voice_channels": [],
        "members": {},
        "messages": {},
        "typing": {},
        "activity": [],
        "search": {"query": "", "tokens": [], "sort": "newest"},
        "toast": None,
        "focused_message_id": None,
        "focused_reply_id": None,
        "focus_seq": 0,
        "events_triggered": 0,
        "next_id": 100,
    }


def _handle(mxid, name):
    """`@kenji:x` → `kenji`; an id that is only a number (Zulip's) takes
    the person's name instead."""
    base = localpart(mxid)
    return handle_for(name if name and base.isdigit() else base)


def ensure_member(store, ids, mxid, name=None):
    """The member for the backend's user `mxid`, made when first seen."""
    uid = ids.user(mxid) or "unknown"
    member = store["members"].get(uid)
    shown = name or localpart(mxid)
    if member is None:
        is_self = uid == store.get("self_id")
        member = {
            "id": uid,
            "name": shown,
            "handle": _handle(mxid, name),
            "title": str(mxid or ""),
            "status": "online" if is_self else "offline",
            "avatar_color": color_for(uid),
            "color": color_for(uid),
            "group": "Online" if is_self else "Members",
        }
        store["members"][uid] = member
    elif name and member["name"] != name:
        member["name"] = name
        member["handle"] = _handle(mxid, name)
    return member


def apply_members(store, ids, room_id, members, total=None):
    """Names the members; with a `room_id`, also counts that room's: `total`
    when the members came in batches, else these."""
    for m in members or []:
        if isinstance(m, dict) and m.get("id"):
            ensure_member(store, ids, m["id"], m.get("name"))
    ch = store["channels"].get(ids.room(room_id)) if room_id else None
    if ch is not None and members:
        ch["member_count"] = int(total) if isinstance(total, int) else len(members)


def apply_rooms(store, ids, rooms):
    """Replaces the channel list with the sidecar's rooms, keeping what the
    user set on each (a star, its files)."""
    channels = store["channels"]
    seen = set()
    self_mxid = ids.raw(store.get("self_id"))
    for room in rooms or []:
        rid = ids.room(room.get("id"))
        if not rid:
            continue
        seen.add(rid)
        old = channels.get(rid) or {}
        name = str(room.get("name") or rid).lstrip("#")
        unread = int(room.get("unread") or 0)
        entry = {
            "id": rid,
            "workspace_id": store["workspace_id"],
            "name": name,
            "topic": room.get("topic") or ("End-to-end encrypted" if room.get("encrypted") else ""),
            "description": old.get("description", ""),
            "starred": bool(old.get("starred", False)),
            "unread": unread > 0 and rid != store.get("channel_id"),
            "mentions": int(room.get("mentions") or 0),
            "muted": old.get("muted", False),
            "notifications": old.get("notifications", "all"),
            "joined": bool(room.get("joined", True)),
            "member_count": int(room.get("member_count") or 0),
            "files": old.get("files", []),
            "encrypted": bool(room.get("encrypted")),
        }
        if room.get("is_dm"):
            others = [ensure_member(store, ids, u)["id"] for u in room.get("dm_members") or [] if u != self_mxid]
            entry.update({"kind": "dm", "is_dm": True, "topic": f"Direct message · {name}", "color": color_for(rid)})
            if len(others) == 1:
                entry["member_id"] = others[0]
            elif others:
                entry["dm_members"] = others
        else:
            entry.update({
                "kind": "private" if room.get("encrypted") else "public",
                "is_dm": False,
                "tags": [store["backend"]] + (["encrypted"] if room.get("encrypted") else []),
                "activity": "Live" if room.get("joined", True) else "Invited",
            })
        channels[rid] = entry
    for rid in list(channels.keys()):
        if rid not in seen and rid != store.get("channel_id"):
            channels.pop(rid, None)


def _reactions(store, ids, raw):
    out = []
    for r in raw or []:
        names = []
        for mxid in r.get("senders") or []:
            member = ensure_member(store, ids, mxid)
            names.append("You" if member["id"] == store.get("self_id") else member["name"])
        out.append({
            "emoji": r.get("emoji", ""),
            "count": int(r.get("count") or len(names)),
            "mine": bool(r.get("mine")),
            "tooltip": ", ".join(names[:6]),
        })
    return out


def _attachments(raw):
    out = []
    for att in raw or []:
        kind = att.get("kind") or "doc"
        out.append({
            "name": att.get("name") or "attachment",
            "detail": "Image" if kind == "image" else "File",
            "kind": "image" if kind == "image" else "doc",
        })
    return out


def _convert(store, ids, raw):
    aid = ensure_member(store, ids, raw.get("author_id"))["id"]
    date_label, time_label, ts_sec = fmt_time(raw.get("ts_ms"))
    body = LOCKED_BODY if raw.get("locked") else (raw.get("body") or "")
    if raw.get("kind") == "emote":
        body = f"_{store['members'][aid]['name']} {body}_"
    return {
        "id": ids.event(raw.get("id")),
        "entry": "message",
        "author_id": aid,
        "ts": ts_sec,
        "date": date_label,
        "time": time_label,
        "short_time": time_label,
        "body": body,
        "edited": bool(raw.get("edited")),
        "attachments": _attachments(raw.get("attachments")),
        "reactions": _reactions(store, ids, raw.get("reactions")),
    }


def convert_messages(store, ids, room_id, messages):
    room_id = ids.room(room_id)
    converted = []
    for raw in messages or []:
        msg = _convert(store, ids, raw)
        replies = [_convert(store, ids, r) for r in raw.get("replies") or []]
        if replies:
            msg["thread"] = {
                "unread": False,
                "last_reply": replies[-1]["time"],
                "replies": replies,
            }
        converted.append(msg)
    store["messages"][room_id] = converted
    ch = store["channels"].get(room_id)
    if ch is not None:
        files = []
        for m in converted:
            for idx, att in enumerate(m["attachments"]):
                files.append({
                    "id": f"{m['id']}:att:{idx}",
                    "name": att["name"],
                    "detail": att["detail"],
                    "kind": "image" if att["kind"] == "image" else "document",
                })
        ch["files"] = files
    return converted


def typing_names(store, ids, user_ids):
    return [ensure_member(store, ids, uid)["name"] for uid in user_ids or []]
