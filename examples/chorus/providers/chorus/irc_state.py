"""Chorus store helpers for the IRC backend: buffers, members, and feed entries.

Buffer ids stay free of ':' because search hits join `channel:message` ids:
channels use their folded name (`#moonframe`), private queries `@nick`, and
the server log `*server`.
"""

from datetime import datetime
import hashlib
import time

from irc_protocol import casefold, highest_prefix

SERVER_BUFFER = "*server"
HISTORY_LIMIT = 500
MAX_BODY_CHARS = 2048
ACTIVITY_LIMIT = 50
CHANNEL_LIMIT = 100
DM_LIMIT = 100
MEMBER_LIMIT = 5000

IRC_CAPABILITIES = {
    "threads": False,
    "voice": False,
    "polls": False,
    "pins": False,
    "bookmarks": False,
    "create_channel": True,
    "edit": False,
    "live_ws": True,
}

_PALETTE = ["#7c3aed", "#0d9488", "#db2777", "#2563eb", "#d97706", "#16a34a", "#ea580c", "#4f46e5"]
_GROUPS = (("Operators", "~&@"), ("Voiced", "%+"))


def color_for(key):
    digest = hashlib.sha256(str(key or "").encode("utf-8")).digest()
    return _PALETTE[digest[0] % len(_PALETTE)]


def empty_store(network="IRC"):
    return {
        "backend": "irc",
        "demo_mode": False,
        "self_id": "",
        "capabilities": dict(IRC_CAPABILITIES),
        "view": "feed",
        "drawer": None,
        "workspace_id": "irc",
        "workspaces": [workspace(network)],
        "folders": [],
        "channel_id": SERVER_BUFFER,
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


def workspace(network):
    name = network or "IRC"
    return {
        "id": "irc",
        "name": name,
        "initial": (name[:2] or "IR").upper(),
        "color": "#7c3aed",
        "unread": False,
        "mentions": 0,
    }


def next_id(store, prefix="i"):
    n = int(store.get("next_id", 100)) + 1
    store["next_id"] = n
    return f"{prefix}{n}"


def stamp(server_time=None):
    """Labels for a message, honouring IRCv3 `server-time` when present."""
    ts = time.time()
    if isinstance(server_time, str) and server_time:
        try:
            ts = datetime.fromisoformat(server_time.replace("Z", "+00:00")).timestamp()
        except ValueError:
            pass
    dt = datetime.fromtimestamp(ts)
    date_label = "Today" if dt.date() == datetime.now().date() else dt.strftime("%b %-d, %Y")
    return date_label, dt.strftime("%-I:%M %p"), int(ts)


# --- members ------------------------------------------------------------------------------------


def _prune_members(store):
    members = store["members"]
    if len(members) < MEMBER_LIMIT:
        return
    keep = {store.get("self_id")}
    for ch in store["channels"].values():
        if ch.get("member_id"):
            keep.add(ch["member_id"])
        if ch.get("joined"):
            keep.update(ch.get("_members") or ())
    for mid in [k for k in members if k not in keep]:
        members.pop(mid, None)
        if len(members) < MEMBER_LIMIT:
            return
    self_id = store.get("self_id")
    for mid in list(members):
        if mid != self_id:
            members.pop(mid, None)
            if len(members) < MEMBER_LIMIT:
                return


def tracked_channel_count(store):
    return sum(
        1
        for cid, ch in store["channels"].items()
        if cid != SERVER_BUFFER and not ch.get("is_dm") and not ch.get("_listed")
    )


def ensure_member(store, nick, mapping, user="", host="", is_self=False):
    mid = casefold(nick, mapping)
    member = store["members"].get(mid)
    if member is None:
        _prune_members(store)
        member = {
            "id": mid,
            "name": nick,
            "handle": nick,
            "title": "IRC user",
            "status": "online",
            "avatar_color": color_for(mid),
            "color": color_for(mid),
            "group": "Members",
        }
        store["members"][mid] = member
    member["name"] = nick
    member["handle"] = nick
    if user and host:
        member["location"] = f"{user}@{host}"
    if is_self:
        member["title"] = "You"
    return member


# --- buffers ------------------------------------------------------------------------------------


def ensure_server_buffer(store, host):
    ch = store["channels"].get(SERVER_BUFFER)
    if ch is None:
        ch = {
            "id": SERVER_BUFFER,
            "workspace_id": "irc",
            "name": host or "server",
            "kind": "announcement",
            "topic": "Server messages, notices, and the message of the day",
            "description": "",
            "joined": True,
            "is_dm": False,
            "unread": False,
            "muted": False,
            "mentions": 0,
            "member_count": 0,
            "tags": ["irc"],
            "files": [],
            "_target": None,
            "_members": {},
        }
        store["channels"][SERVER_BUFFER] = ch
        store["messages"].setdefault(SERVER_BUFFER, [])
    return ch


def channel_display(name):
    return name[1:] if name.startswith("#") and len(name) > 1 else name


def ensure_channel(store, name, mapping, joined=True):
    cid = casefold(name, mapping)
    ch = store["channels"].get(cid)
    if ch is None:
        ch = {
            "id": cid,
            "workspace_id": "irc",
            "name": channel_display(name),
            "kind": "public",
            "topic": "",
            "description": "",
            "joined": bool(joined),
            "is_dm": False,
            "starred": False,
            "unread": False,
            "muted": False,
            "mentions": 0,
            "notifications": "mentions",
            "member_count": 0,
            "tags": ["irc"],
            "activity": "Live",
            "files": [],
            "_target": name,
            "_members": {},
        }
        store["channels"][cid] = ch
        store["messages"].setdefault(cid, [])
    return ch


def dm_id(nick, mapping):
    return "@" + casefold(nick, mapping)


def ensure_dm(store, nick, mapping):
    cid = dm_id(nick, mapping)
    ch = store["channels"].get(cid)
    member = ensure_member(store, nick, mapping)
    if ch is None:
        dms = [k for k, c in store["channels"].items() if c.get("is_dm")]
        active = store.get("channel_id")
        while len(dms) >= DM_LIMIT:
            evict = next((k for k in dms if k != active), dms[0])
            dms.remove(evict)
            store["channels"].pop(evict, None)
            store["messages"].pop(evict, None)
        ch = {
            "id": cid,
            "workspace_id": "irc",
            "name": nick,
            "kind": "dm",
            "is_dm": True,
            "member_id": member["id"],
            "topic": f"Private conversation with {nick}",
            "joined": True,
            "unread": False,
            "muted": False,
            "mentions": 0,
            "files": [],
            "_target": nick,
            "_members": {},
        }
        store["channels"][cid] = ch
        store["messages"].setdefault(cid, [])
    return ch


def _entry_order(entry):
    eid = str(entry.get("id") or "")
    seq = int(eid[1:]) if len(eid) > 1 and eid[1:].isdigit() else 0
    return (int(entry.get("ts") or 0), seq)


def rename_dm(store, old_nick, new_nick, mapping):
    old_id, new_id = dm_id(old_nick, mapping), dm_id(new_nick, mapping)
    ch = store["channels"].get(old_id)
    if ch is None or old_id == new_id:
        if ch is not None:
            ch["name"] = ch["_target"] = new_nick
        return
    store["channels"].pop(old_id)
    old_msgs = store["messages"].pop(old_id, [])
    existing = store["channels"].get(new_id)
    if existing is not None:
        existing["name"] = existing["_target"] = new_nick
        existing["member_id"] = casefold(new_nick, mapping)
        existing["topic"] = f"Private conversation with {new_nick}"
        existing["unread"] = bool(existing.get("unread") or ch.get("unread"))
        existing["mentions"] = int(existing.get("mentions", 0)) + int(ch.get("mentions", 0))
        existing["starred"] = bool(existing.get("starred") or ch.get("starred"))
        merged = sorted(store["messages"].get(new_id, []) + old_msgs, key=_entry_order)
        if len(merged) > HISTORY_LIMIT:
            del merged[: len(merged) - HISTORY_LIMIT]
        store["messages"][new_id] = merged
    else:
        ch.update({"id": new_id, "name": new_nick, "_target": new_nick, "member_id": casefold(new_nick, mapping)})
        ch["topic"] = f"Private conversation with {new_nick}"
        store["channels"][new_id] = ch
        store["messages"][new_id] = old_msgs
    for item in store.get("activity") or []:
        if item.get("channel_id") == old_id:
            item["channel_id"] = new_id
    if store.get("channel_id") == old_id:
        store["channel_id"] = new_id
    if store.get("channel_id") == new_id:
        store["channels"][new_id]["unread"] = False
        store["channels"][new_id]["mentions"] = 0


def target_of(store, cid):
    ch = store["channels"].get(cid)
    return ch.get("_target") if ch else None


# --- feed entries -------------------------------------------------------------------------------


def _append(store, cid, entry):
    msgs = store["messages"].setdefault(cid, [])
    msgs.append(entry)
    if len(msgs) > HISTORY_LIMIT:
        del msgs[: len(msgs) - HISTORY_LIMIT]
    return entry


def add_message(store, cid, author_id, body, tags=None, mentioned=False, notice=False):
    date_label, time_label, ts = stamp((tags or {}).get("time"))
    entry = {
        "id": next_id(store),
        "entry": "message",
        "author_id": author_id,
        "ts": ts,
        "date": date_label,
        "time": time_label,
        "short_time": time_label,
        "body": str(body or "")[:MAX_BODY_CHARS],
        "reactions": [],
        "mentioned": bool(mentioned),
    }
    msgid = (tags or {}).get("msgid")
    if isinstance(msgid, str) and msgid:
        entry["_msgid"] = msgid
    if notice:
        entry["badge"] = "notice"
    return _append(store, cid, entry)


def add_system(store, cid, kind, parts, tags=None):
    _date, time_label, ts = stamp((tags or {}).get("time"))
    return _append(store, cid, {"id": next_id(store, "s"), "entry": "system", "kind": kind, "ts": ts, "time": time_label, "parts": parts})


def mark_activity(store, cid, active):
    ch = store["channels"].get(cid)
    if ch is None or cid == active:
        return
    ch["unread"] = True


def add_mention(store, cid, actor_id, entry, label):
    ch = store["channels"].get(cid)
    if ch is not None and cid != store.get("channel_id"):
        ch["mentions"] = int(ch.get("mentions", 0)) + 1
    activity = store.setdefault("activity", [])
    activity.insert(0, {
        "id": next_id(store, "a"),
        "kind": "mention",
        "actor_id": actor_id,
        "channel_id": cid,
        "workspace_id": "irc",
        "channel": label,
        "action": "mentioned you",
        "snippet": entry["body"][:200],
        "time": entry["time"],
        "unread": True,
        "message_id": entry["id"],
    })
    del activity[ACTIVITY_LIMIT:]


# --- snapshot -----------------------------------------------------------------------------------


def _public(record):
    return {k: v for k, v in record.items() if not k.startswith("_")}


def decorate_snapshot(snap, store, prefix_symbols):
    """Drop private buffer fields (member maps can hold thousands of nicks) and
    scope the member list and groups to the open channel, ranked by IRC prefix."""
    for key in ("channels", "dms"):
        snap[key] = [_public(c) for c in snap.get(key) or []]
    if isinstance(snap.get("channel"), dict):
        snap["channel"] = _public(snap["channel"])
    ch = store["channels"].get(snap.get("channel_id") or "")
    if ch is None:
        return snap
    if ch.get("is_dm"):
        ids = [store.get("self_id"), ch.get("member_id")]
        entries = {i: "" for i in ids if i}
    else:
        entries = {mid: info.get("prefix", "") for mid, info in (ch.get("_members") or {}).items()}
    order = {sym: i for i, sym in enumerate(prefix_symbols)}
    rows = []
    for mid, prefixes in entries.items():
        member = store["members"].get(mid)
        if member is None:
            continue
        top = highest_prefix(prefixes, prefix_symbols)
        row = dict(member)
        row["badge"] = top or None
        row["group"] = next((title for title, syms in _GROUPS if top and top in syms), "Members")
        rows.append((order.get(top, len(order)), member["name"].lower(), row))
    rows.sort(key=lambda r: (r[0], r[1]))
    members = [r[2] for r in rows]
    groups = []
    for title in ("Operators", "Voiced", "Members"):
        items = [m for m in members if m["group"] == title]
        if items:
            groups.append({"id": title.lower(), "title": title, "members": items})
    snap["members"] = members
    snap["member_groups"] = groups
    return snap
