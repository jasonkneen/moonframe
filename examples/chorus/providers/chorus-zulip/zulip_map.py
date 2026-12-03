"""Zulip's streams, direct messages and messages, in the shapes Chorus's
backend protocol publishes (../../BACKENDS.md). Pure functions.

Rooms: a stream is `s:<stream id>`; a direct conversation is `d:<user ids>`
(the others, sorted, comma-separated). Messages in a stream's general chat
show in the channel; each other topic shows as a thread, its first loaded
message as the root, titled with the topic.
"""

import json

# Unicode emoji Chorus offers, with the names Zulip knows them by.
EMOJI_NAMES = {
    "👍": "+1", "👎": "-1", "🎉": "tada", "🚀": "rocket", "❤️": "heart", "❤": "heart",
    "😄": "smile", "😀": "grinning", "😂": "joy", "👀": "eyes", "✅": "check", "🙌": "raised_hands",
    "🔥": "fire", "💯": "100", "🙏": "pray", "👏": "clap", "🤔": "thinking", "😍": "heart_eyes",
    "😢": "cry", "😮": "open_mouth", "⭐": "star", "✨": "sparkles", "💡": "light_bulb", "⚡": "zap",
    "🐛": "bug", "📌": "pin", "🎨": "art", "🔒": "lock", "👋": "wave", "🫡": "salute",
}


def stream_room(stream_id):
    return f"s:{int(stream_id)}"


def dm_room(user_ids, self_id):
    others = sorted({int(u) for u in user_ids if int(u) != int(self_id)})
    return "d:" + ",".join(str(u) for u in (others or [int(self_id)]))


def parse_room(room_id):
    """`("stream", 12)` or `("dm", [3, 7])`, or None."""
    kind, _, rest = str(room_id or "").partition(":")
    try:
        if kind == "s":
            return "stream", int(rest)
        if kind == "d":
            return "dm", [int(u) for u in rest.split(",") if u]
    except ValueError:
        return None
    return None


def room_of(message, self_id):
    if message.get("type") == "stream":
        return stream_room(message["stream_id"])
    recipients = message.get("display_recipient")
    ids = [r["id"] for r in recipients] if isinstance(recipients, list) else []
    return dm_room(ids, self_id)


def emoji_of(reaction):
    """The character for a reaction, or `:name:` for a custom emoji."""
    if reaction.get("reaction_type") == "unicode_emoji":
        try:
            return "".join(chr(int(part, 16)) for part in str(reaction.get("emoji_code")).split("-"))
        except ValueError:
            pass
    return f":{reaction.get('emoji_name')}:"


def emoji_request(emoji):
    """What Zulip wants to add `emoji`: its name and code point(s)."""
    bare = emoji.replace("️", "")
    code = "-".join(f"{ord(c):x}" for c in bare)
    name = EMOJI_NAMES.get(emoji) or EMOJI_NAMES.get(bare) or "".join(c for c in emoji if c.isalnum()) or code
    return name, code


def reactions_of(message, self_id):
    grouped = {}
    for r in message.get("reactions") or []:
        emoji = emoji_of(r)
        senders = grouped.setdefault(emoji, [])
        uid = str(r.get("user_id") or (r.get("user") or {}).get("id") or "")
        if uid and uid not in senders:
            senders.append(uid)
    return [
        {"emoji": e, "count": len(s), "mine": str(self_id) in s, "senders": s}
        for e, s in grouped.items()
    ]


def protocol_message(message, self_id, body=None):
    return {
        "id": str(message["id"]),
        "author_id": str(message.get("sender_id")),
        "ts_ms": int(message.get("timestamp") or 0) * 1000,
        "body": message.get("content", "") if body is None else body,
        "kind": "text",
        "edited": bool(message.get("last_edit_timestamp")),
        "locked": False,
        "attachments": [],
        "reactions": reactions_of(message, self_id),
        "replies": [],
    }


def topic_title(topic):
    return f"**#{topic}**\n"


def timeline(messages, self_id, flat_topics=("",)):
    """A room's messages for the protocol, oldest first: general chat in
    the channel, every other topic as one thread."""
    ordered = sorted(messages, key=lambda m: (m.get("timestamp") or 0, m["id"]))
    out = []
    roots = {}
    for m in ordered:
        topic = m.get("subject", "") if m.get("type") == "stream" else ""
        if topic in flat_topics:
            out.append(protocol_message(m, self_id))
            continue
        root = roots.get(topic)
        if root is None:
            root = protocol_message(m, self_id, body=topic_title(topic) + m.get("content", ""))
            root["topic"] = topic
            roots[topic] = root
            out.append(root)
        else:
            root["replies"].append(protocol_message(m, self_id))
    return out


# What one timeline publish may hold: Moonframe refuses a line over 1 MiB or
# with over 10,000 values.
MAX_SHOWN = 150
MAX_REPLIES = 50
MAX_BYTES = 512 * 1024


def _active(m):
    """When a message last saw activity: its own time or its newest reply's."""
    return max([m.get("ts_ms", 0)] + [r.get("ts_ms", 0) for r in m.get("replies") or []])


def bounded(messages):
    """The most recently active messages that fit one publish, in their own
    order: at most MAX_SHOWN in all, replies included (the newest MAX_REPLIES
    of a thread), and MAX_BYTES of JSON. A thread counts as recent when a
    reply is, so a new reply to an old topic still shows."""
    trimmed = []
    for m in messages:
        replies = m.get("replies") or []
        trimmed.append(dict(m, replies=replies[-MAX_REPLIES:]) if len(replies) > MAX_REPLIES else m)
    kept = set()
    total, size = 0, 2
    # Most recent first; of equal times (Zulip's whole seconds), the later one.
    for i in sorted(range(len(trimmed)), key=lambda i: (_active(trimmed[i]), i), reverse=True):
        total += 1 + len(trimmed[i].get("replies") or [])
        # Each message's JSON, and the comma before it.
        size += len(json.dumps(trimmed[i], ensure_ascii=False).encode("utf-8")) + 1
        if kept and (total > MAX_SHOWN or size > MAX_BYTES):
            break
        kept.add(i)
    return [trimmed[i] for i in sorted(kept)]


def untitled(body, topic):
    """An edited root's text without the topic title Chorus showed above it."""
    title = topic_title(topic)
    return body[len(title):] if topic and body.startswith(title) else body


def rooms(subscriptions, unsubscribed, dms, unread, self_id, users):
    """The rooms list: subscribed streams, others to join, then direct chats."""
    out = []
    for s in subscriptions:
        rid = stream_room(s["stream_id"])
        out.append({
            "id": rid, "name": s.get("name", ""), "topic": s.get("description", ""),
            "is_dm": False, "dm_members": [], "member_count": len(s.get("subscribers") or []),
            "unread": unread.get(rid, 0), "mentions": 0, "encrypted": bool(s.get("invite_only")), "joined": True,
        })
    for s in unsubscribed:
        out.append({
            "id": stream_room(s["stream_id"]), "name": s.get("name", ""), "topic": s.get("description", ""),
            "is_dm": False, "dm_members": [], "member_count": len(s.get("subscribers") or []),
            "unread": 0, "mentions": 0, "encrypted": bool(s.get("invite_only")), "joined": False,
        })
    for rid in dms:
        _, ids = parse_room(rid)
        names = [users.get(str(u), {}).get("full_name") or f"User {u}" for u in ids]
        out.append({
            "id": rid, "name": ", ".join(names), "topic": "",
            "is_dm": True, "dm_members": [str(u) for u in ids if u != int(self_id)],
            "member_count": len(ids) + 1, "unread": unread.get(rid, 0), "mentions": 0,
            "encrypted": False, "joined": True,
        })
    return out


def unread_counts(unread_msgs, self_id):
    """Unread messages per room, from `register`'s `unread_msgs`."""
    counts = {}
    for entry in (unread_msgs or {}).get("streams", []):
        rid = stream_room(entry["stream_id"])
        counts[rid] = counts.get(rid, 0) + len(entry.get("unread_message_ids", []))
    for entry in (unread_msgs or {}).get("pms", []):
        other = entry.get("other_user_id", entry.get("sender_id"))
        rid = dm_room([other], self_id)
        counts[rid] = counts.get(rid, 0) + len(entry.get("unread_message_ids", []))
    for entry in (unread_msgs or {}).get("huddles", []):
        ids = [int(u) for u in str(entry.get("user_ids_string", "")).split(",") if u]
        rid = dm_room(ids, self_id)
        counts[rid] = counts.get(rid, 0) + len(entry.get("unread_message_ids", []))
    return counts
