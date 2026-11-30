"""Pure store helpers and formatters for Chorus's ONCE Campfire backend."""

from datetime import datetime
import hashlib
import re
from urllib.parse import urljoin, urlparse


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


def color_for(key):
    digest = hashlib.sha256(str(key or "").encode("utf-8")).digest()
    return AVATAR_PALETTE[digest[0] % len(AVATAR_PALETTE)]


def handle_for(name):
    slug = re.sub(r"[^a-z0-9]+", "-", (name or "user").lower()).strip("-")
    return slug or "user"


def fmt_time(ts_ms):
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


def aggregate_reactions(boosts, self_id, members):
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


def empty_store():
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
        "campfire_search_query": "",
        "campfire_search_results": None,
        "toast": None,
        "focused_message_id": None,
        "focused_reply_id": None,
        "focus_seq": 0,
        "events_triggered": 0,
        "next_id": 100,
    }


def make_member(uid, name, is_self=False, self_email=None):
    return {
        "id": str(uid),
        "name": name,
        "handle": handle_for(name),
        "title": "Campfire Member",
        "status": "online" if is_self else "offline",
        "avatar_color": color_for(uid),
        "color": color_for(uid),
        "group": "Online" if is_self else "Members",
        "email": self_email if is_self else None,
    }


def ensure_member(store, uid, name=None):
    uid = str(uid or "unknown")
    if uid not in store["members"]:
        store["members"][uid] = make_member(uid, name or f"User {uid}")
    elif name and store["members"][uid]["name"].startswith("User "):
        store["members"][uid]["name"] = name
        store["members"][uid]["handle"] = handle_for(name)
    return store["members"][uid]


def apply_sidebar(store, sidebar):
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
            "color": color_for(entry["name"]),
            "files": existing.get("files", []),
        }
    for rid in list(channels.keys()):
        if rid not in seen and rid != store.get("channel_id"):
            channels.pop(rid, None)


def resolve_attachment_url(raw_url, base_url=""):
    raw = (raw_url or "").strip()
    if not raw:
        return ""
    resolved = urljoin(base_url.rstrip("/") + "/", raw) if base_url else raw
    parsed = urlparse(resolved)
    if parsed.scheme not in ("http", "https") or not parsed.netloc:
        return ""
    return resolved


def convert_attachments(raw_attachments, base_url=""):
    out = []
    for att in raw_attachments or []:
        url = resolve_attachment_url(att.get("url") or "", base_url)
        kind = "image" if att.get("kind") == "image" else "doc"
        if url:
            detail = "Image · Click to open" if kind == "image" else "Document · Click to open"
        else:
            detail = "Campfire attachment"
        entry = {
            "name": att.get("name", "attachment"),
            "detail": detail,
            "kind": kind,
        }
        if url:
            entry["url"] = url
            if kind == "image":
                entry["src"] = url
        out.append(entry)
    return out


def rebuild_channel_files(store, rid):
    ch = store["channels"].get(str(rid))
    if ch is None:
        return
    files = []
    for msg in store["messages"].get(str(rid), []):
        mid = msg.get("id", "")
        for idx, att in enumerate(msg.get("attachments") or []):
            kind = "image" if att.get("kind") == "image" else "document"
            entry = {
                "id": f"{mid}:att:{idx}",
                "name": att["name"],
                "detail": att.get("detail", ""),
                "kind": kind,
            }
            if att.get("url"):
                entry["url"] = att["url"]
            if att.get("src"):
                entry["src"] = att["src"]
            files.append(entry)
    ch["files"] = files


def convert_message(store, self_id, raw, base_url=""):
    aid = str(raw.get("author_id") or "unknown")
    ensure_member(store, aid, raw.get("author_name"))
    date_label, time_label, ts_sec = fmt_time(raw.get("ts_ms"))
    boosts = raw.get("boosts") or []
    atts = convert_attachments(raw.get("attachments") or [], base_url=base_url)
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
        "reactions": aggregate_reactions(boosts, self_id, store["members"]),
    }


def ingest_room_page(store, self_id, room_streams, page, base_url=""):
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
    ch["notifications"] = {
        "everything": "all",
        "mentions": "mentions",
        "nothing": "none",
        "invisible": "none",
    }.get(inv, "mentions")
    ch["muted"] = inv in ("nothing", "invisible")
    ch["unread"] = False

    if page.get("signed_stream_name"):
        room_streams[rid] = page["signed_stream_name"]

    converted = [convert_message(store, self_id, m, base_url=base_url) for m in page.get("messages", [])]
    store["messages"][rid] = converted
    rebuild_channel_files(store, rid)


def format_search_hit(store, self_id, raw, seq=0, base_url=""):
    rid = str(raw.get("room_id") or store.get("channel_id") or "")
    mid = str(raw.get("id") or "")
    ch = store["channels"].get(rid)
    ch_name = raw.get("room_name") or (ch["name"] if ch else f"Room {rid}")
    label = ch_name if (ch and ch.get("is_dm")) else f"#{ch_name}"
    author = ensure_member(store, raw.get("author_id"), raw.get("author_name"))
    date_label, time_label, ts_sec = fmt_time(raw.get("ts_ms"))
    q = (store.get("search") or {}).get("query") or ""
    atts = convert_attachments(raw.get("attachments") or [], base_url=base_url)
    reactions = aggregate_reactions(raw.get("boosts") or [], self_id, store["members"])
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
        "_ts": ts_sec,
        "_seq": seq,
        "_room_name": ch_name,
        "_author_handle": author.get("handle") or "",
    }
