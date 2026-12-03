"""Read-only snapshot projection and search indexing for Chorus (`app.chorus`)."""


def fmt_duration(seconds):
    total = max(0, int(seconds))
    mins, secs = divmod(total, 60)
    return f"{mins}:{secs:02d}"


def member_of(store, mid):
    return store["members"].get(mid) or {
        "id": mid or "unknown",
        "name": mid or "Unknown",
        "handle": mid or "unknown",
        "status": "offline",
        "avatar_color": "#5b8def",
    }


def workspace_of(store, wid):
    for ws in store.get("workspaces", []):
        if ws["id"] == wid:
            return ws
    for folder in store.get("folders", []):
        for ws in folder.get("items", []):
            if ws["id"] == wid:
                return ws
    return store["workspaces"][0] if store.get("workspaces") else {"id": "hq", "name": "Moonframe HQ", "initial": "MH"}


def find_message(store, channel_id, message_id):
    for item in store["messages"].get(channel_id, []):
        if item.get("id") == message_id:
            return item
    return None


DEFAULT_CAPABILITIES = {
    "threads": True,
    "voice": True,
    "polls": True,
    "pins": True,
    "bookmarks": True,
    "create_channel": False,
    "live_ws": False,
}


def active_channel_id(store):
    cid = store.get("channel_id")
    if cid in store["channels"]:
        return cid
    wid = store.get("workspace_id", "hq")
    for ch in store["channels"].values():
        if ch.get("workspace_id") == wid and ch.get("joined") and not ch.get("is_dm"):
            store["channel_id"] = ch["id"]
            return ch["id"]
    if store["channels"]:
        first = next(iter(store["channels"]))
        store["channel_id"] = first
        return first
    return None


def enrich_message(store, raw):
    if raw.get("entry") != "message":
        return raw
    author = member_of(store, raw.get("author_id"))
    enriched = {k: v for k, v in raw.items() if not k.startswith("_")}
    enriched["author"] = author["name"]
    enriched["avatar_color"] = author.get("avatar_color")
    enriched["color"] = author.get("color")
    enriched["badge"] = author.get("badge")
    enriched["badge_tone"] = author.get("badge_tone")
    thread = raw.get("thread")
    if isinstance(thread, dict):
        replies = thread.get("replies", [])
        seen = []
        participants = []
        for rep in replies:
            aid = rep.get("author_id")
            if aid and aid not in seen:
                seen.append(aid)
                m = member_of(store, aid)
                participants.append({"name": m["name"], "color": m.get("avatar_color")})
        enriched["thread_summary"] = {
            "count": len(replies),
            "last_reply": thread.get("last_reply", "just now"),
            "unread": bool(thread.get("unread")),
            "participants": participants,
        }
    return enriched


def _message_attachments(raw):
    attachments = []
    for att in raw.get("attachments") or []:
        if isinstance(att, dict) and att.get("name"):
            attachments.append({"name": att["name"], "detail": att.get("detail"), "kind": att.get("kind", "doc")})
    if raw.get("media"):
        attachments.append({"name": f"{len(raw['media'])} media items", "kind": "image"})
    if raw.get("embed") and not raw["embed"].get("dismissed"):
        attachments.append({"name": raw["embed"].get("title", "Embed"), "kind": "link"})
    if raw.get("audio"):
        attachments.append({"name": raw["audio"].get("label", "Voice clip"), "kind": "audio"})
    return attachments


def _parse_search_tokens(tokens):
    in_chan = None
    from_user = None
    has_file = False
    for tok in tokens or []:
        k = (tok.get("key") or "").lower()
        v = (tok.get("value") or "").lstrip("#@").lower()
        if k == "in":
            in_chan = v
        elif k == "from":
            from_user = v
        elif k == "has" and v in ("file", "attachment", "media", "embed"):
            has_file = True
    return in_chan, from_user, has_file


def _filter_sort_campfire_hits(raw_hits, query, tokens, sort):
    in_chan, from_user, has_file = _parse_search_tokens(tokens)
    q_low = query.lower()
    filtered = []
    for idx, hit in enumerate(raw_hits):
        room_name = str(hit.get("_room_name") or str(hit.get("channel") or "").lstrip("#")).lower()
        if in_chan and in_chan not in room_name:
            continue
        author_name = str(hit.get("author") or "").lower()
        author_handle = str(hit.get("_author_handle") or "").lower()
        if from_user and from_user not in author_name and from_user not in author_handle:
            continue
        attachments = hit.get("attachments") or []
        if has_file and not attachments:
            continue
        snippet = str(hit.get("snippet") or "")
        att_text = " ".join(str(a.get("name") or "") for a in attachments)
        score = (
            3 if q_low and q_low in snippet.lower() else (2 if q_low and q_low in att_text.lower() else 1)
        ) + len(attachments)
        ts = int(hit.get("_ts") or 0)
        seq = int(hit.get("_seq", idx))
        filtered.append((hit, ts, seq, score))

    if sort == "oldest":
        filtered.sort(key=lambda item: (item[1], item[2]))
    elif sort == "relevant":
        filtered.sort(key=lambda item: (-item[3], -item[1], item[2]))
    else:
        filtered.sort(key=lambda item: (-item[1], -item[2]))

    cleaned = []
    for hit, _ts, _seq, _score in filtered[:30]:
        cleaned.append({k: v for k, v in hit.items() if not k.startswith("_")})
    return {"query": query, "tokens": tokens, "sort": sort, "results": cleaned, "total": len(filtered)}


def build_search(store):
    cfg = store.get("search", {})
    query = (cfg.get("query") or "").strip()
    tokens = cfg.get("tokens") or []
    sort = cfg.get("sort") or "newest"
    q_low = query.lower()

    if store.get("backend") == "campfire":
        if query:
            if (
                store.get("campfire_search_results") is not None
                and store.get("campfire_search_query") == query
            ):
                return _filter_sort_campfire_hits(store["campfire_search_results"], query, tokens, sort)
            return {"query": query, "tokens": tokens, "sort": sort, "results": [], "total": 0}
        if store.get("campfire_search_results") is not None:
            return _filter_sort_campfire_hits(store["campfire_search_results"], query, tokens, sort)

    in_chan, from_user, has_file = _parse_search_tokens(tokens)

    results = []
    seq = 0

    def consider(cid, ch, rec, result_id, channel_label, attachments, replies_count):
        nonlocal seq
        seq += 1
        author = member_of(store, rec.get("author_id"))
        if from_user and from_user not in author["name"].lower() and from_user not in author.get("handle", "").lower():
            return
        if has_file and not attachments:
            return
        body = rec.get("body") or ""
        att_text = " ".join(a.get("name", "") for a in attachments)
        haystack = f"{body} {att_text} {author['name']} {ch['name']}".lower()
        if q_low and q_low not in haystack:
            return
        ts = int(rec.get("ts") or 0)
        score = (3 if q_low and q_low in body.lower() else (2 if q_low and q_low in att_text.lower() else 1)) + len(attachments)
        snippet = body if body else (", ".join(a.get("name", "Attachment") for a in attachments) or "Attachment")
        results.append({
            "id": result_id,
            "channel_id": cid,
            "workspace_id": ch.get("workspace_id", "hq"),
            "channel": channel_label,
            "channel_kind": ch.get("kind", "public"),
            "date": rec.get("date") or "Today",
            "author": author["name"],
            "color": author.get("avatar_color"),
            "time": rec.get("time", ""),
            "snippet": snippet,
            "highlight": query if query else None,
            "attachments": attachments,
            "reactions": [{"emoji": r["emoji"], "count": r.get("count", 1)} for r in rec.get("reactions", [])],
            "replies": replies_count,
            "_ts": ts,
            "_seq": seq,
            "_score": score,
        })

    for cid, ch in store["channels"].items():
        if in_chan and in_chan not in ch["name"].lower():
            continue
        base_label = ch["name"] if ch.get("is_dm") else f"#{ch['name']}"
        for raw in store["messages"].get(cid, []):
            if raw.get("entry") != "message":
                continue
            replies = (raw.get("thread") or {}).get("replies", [])
            consider(cid, ch, raw, f"{cid}:{raw['id']}", base_label, _message_attachments(raw), len(replies))
            for rep in replies:
                consider(cid, ch, rep, f"{cid}:{raw['id']}:{rep['id']}", f"{base_label} · thread", _message_attachments(rep), 0)

    if sort == "oldest":
        results.sort(key=lambda r: (r["_ts"], r["_seq"]))
    elif sort == "relevant":
        results.sort(key=lambda r: (-r["_score"], -r["_ts"], -r["_seq"]))
    else:
        results.sort(key=lambda r: (-r["_ts"], -r["_seq"]))

    for r in results:
        r.pop("_ts", None)
        r.pop("_seq", None)
        r.pop("_score", None)

    return {"query": query, "tokens": tokens, "sort": sort, "results": results[:30], "total": len(results)}


# The most members a snapshot lists: a server's whole organization can be
# thousands, past what one publish may carry (10,000 values, 1 MiB).
MAX_MEMBERS = 300


def shown_members(store):
    """You first, then the people picked in the picker (`member_keep`), then
    those matching what it or an @mention searches (`member_query`), then the
    others online, then the rest, at most MAX_MEMBERS: anyone can be found,
    and stays listed once picked, however large the server."""
    self_id = store.get("self_id")
    query = str(store.get("member_query") or "").strip().lower()
    keep = set(store.get("member_keep") or [])

    def matches(m):
        return bool(query) and (query in str(m.get("name", "")).lower() or query in str(m.get("handle", "")).lower())

    members = list(store["members"].values())
    members.sort(key=lambda m: (
        m.get("id") != self_id,
        m.get("id") not in keep,
        not matches(m),
        m.get("status") in ("offline", "invisible"),
    ))
    return members[:MAX_MEMBERS]


def build_member_groups(store, members=None):
    groups_map = {}
    order = ["Online", "Design", "Engineering", "Offline"]
    for m in store["members"].values() if members is None else members:
        g = m.get("group") or ("Offline" if m.get("status") in ("offline", "invisible") else "Online")
        groups_map.setdefault(g, []).append(m)
    groups = []
    for title in order:
        if title in groups_map:
            groups.append({"id": title.lower(), "title": title, "members": groups_map.pop(title)})
    for title, items in groups_map.items():
        groups.append({"id": title.lower(), "title": title, "members": items})
    return groups


def build_voice_channels(store, wid):
    huddle = store.get("huddle") or {}
    self_id = store.get("self_id", "alex")
    self_member = member_of(store, self_id)
    out_list = []
    for vc in store.get("voice_channels", []):
        if vc.get("workspace_id") != wid:
            continue
        participants = []
        for p in vc.get("participants", []):
            m = member_of(store, p["id"])
            is_self = p["id"] == self_id
            participants.append({
                "id": p["id"],
                "name": m["name"],
                "color": m.get("avatar_color"),
                "speaking": bool(p.get("speaking")) and not (self_member.get("muted") if is_self else p.get("muted")),
                "muted": bool(self_member.get("muted")) if is_self else bool(p.get("muted")),
                "deafened": bool(self_member.get("deafened")) if is_self else bool(p.get("deafened")),
                "streaming": bool(huddle.get("sharing")) if is_self else bool(p.get("streaming")),
                "video": bool(huddle.get("camera_on")) if is_self else bool(p.get("video")),
                "hand_raised": bool(huddle.get("hand_raised")) if is_self else bool(p.get("hand_raised")),
                "presenting": bool(huddle.get("sharing")) if is_self else bool(p.get("presenting")),
                "is_self": is_self,
            })
        out_list.append({
            "id": vc["id"],
            "name": vc["name"],
            "capacity": vc.get("capacity", 8),
            "locked": bool(vc.get("locked")),
            "connected": bool(huddle.get("connected")) and huddle.get("channel_id") == vc["id"],
            "participants": participants,
        })
    return out_list


def build_huddle(store):
    h = store.get("huddle")
    if not isinstance(h, dict) or not h.get("connected"):
        return {"connected": False}
    self_id = store.get("self_id", "alex")
    self_member = member_of(store, self_id)
    vc = next((v for v in store.get("voice_channels", []) if v["id"] == h.get("channel_id")), None)
    participants = []
    if vc:
        for p in vc.get("participants", []):
            m = member_of(store, p["id"])
            is_self = p["id"] == self_id
            participants.append({
                "id": p["id"],
                "name": m["name"],
                "color": m.get("avatar_color"),
                "subtitle": m.get("title"),
                "speaking": bool(p.get("speaking")) and not (self_member.get("muted") if is_self else p.get("muted")),
                "muted": bool(self_member.get("muted")) if is_self else bool(p.get("muted")),
                "hand_raised": bool(h.get("hand_raised")) if is_self else bool(p.get("hand_raised")),
                "presenting": bool(h.get("sharing")) if is_self else bool(p.get("presenting")),
                "is_self": is_self,
            })
    chat = []
    for msg in h.get("chat", []):
        m = member_of(store, msg.get("author_id"))
        chat.append({
            "id": msg["id"],
            "author": m["name"],
            "author_id": msg.get("author_id"),
            "color": m.get("avatar_color"),
            "time": msg.get("time", ""),
            "body": msg.get("body", ""),
        })
    return {
        "connected": True,
        "channel_id": h.get("channel_id"),
        "channel_name": h.get("channel_name", "Design Lounge"),
        "status": h.get("status", "connected"),
        "quality": h.get("quality", "good"),
        "latency": h.get("latency", 24),
        "duration": fmt_duration(h.get("elapsed_seconds", 0)),
        "layout": h.get("layout", "spotlight"),
        "pinned": h.get("pinned"),
        "muted": bool(self_member.get("muted")),
        "deafened": bool(self_member.get("deafened")),
        "camera_on": bool(h.get("camera_on")),
        "sharing": bool(h.get("sharing")),
        "hand_raised": bool(h.get("hand_raised")),
        "participants": participants,
        "chat": chat,
        "chat_unread": int(h.get("chat_unread", 0)),
    }


def out(store, typing_phase, campfire_status=None, backends=None, outbox=None):
    wid = store.get("workspace_id", "hq")
    cid = active_channel_id(store)
    ch = store["channels"].get(cid) if cid else {
        "id": "empty",
        "workspace_id": wid,
        "name": "general",
        "kind": "public",
        "topic": "",
        "files": [],
    }
    msgs = [enrich_message(store, m) for m in store["messages"].get(cid, [])] if cid else []

    pinned = [
        {"id": m["id"], "author": m["author"], "color": m.get("avatar_color"), "time": m.get("time", ""), "body": m.get("body", "")}
        for m in msgs
        if m.get("entry") == "message" and m.get("pinned")
    ]

    channels_list = []
    dms_list = []
    browser_list = []
    for item in store["channels"].values():
        if item.get("workspace_id") != wid:
            continue
        if item.get("is_dm"):
            dm = dict(item)
            if item.get("member_id"):
                m = member_of(store, item["member_id"])
                dm["presence"] = m.get("status", "offline")
                dm["status_emoji"] = m.get("emoji")
                dm["status_text"] = m.get("status_text")
                dm["color"] = m.get("avatar_color")
            elif item.get("dm_members"):
                dm["members"] = [
                    {"name": member_of(store, mid)["name"], "color": member_of(store, mid).get("avatar_color")}
                    for mid in item["dm_members"]
                ]
            dms_list.append(dm)
        else:
            browser_list.append({
                "id": item["id"],
                "name": item["name"],
                "kind": item.get("kind", "public"),
                "topic": item.get("topic", ""),
                "members": item.get("member_count", 12),
                "joined": bool(item.get("joined")),
                "activity": item.get("activity", "Active"),
                "tags": item.get("tags", []),
            })
            if item.get("joined"):
                channels_list.append(item)

    active_ch = dict(ch)
    if active_ch.get("is_dm") and active_ch.get("member_id"):
        m = member_of(store, active_ch["member_id"])
        active_ch["presence"] = m.get("status", "offline")
        active_ch["status_emoji"] = m.get("emoji")
        active_ch["color"] = m.get("avatar_color")

    thread_data = None
    tid = store.get("thread_id")
    if tid:
        parent = find_message(store, cid, tid)
        if parent:
            ep = enrich_message(store, parent)
            replies = []
            for rep in (parent.get("thread") or {}).get("replies", []):
                rm = member_of(store, rep.get("author_id"))
                replies.append({
                    "id": rep["id"],
                    "author_id": rep.get("author_id"),
                    "author": rm["name"],
                    "avatar_color": rm.get("avatar_color"),
                    "color": rm.get("color"),
                    "badge": rm.get("badge"),
                    "badge_tone": rm.get("badge_tone"),
                    "time": rep.get("time", ""),
                    "body": rep.get("body", ""),
                    "reactions": rep.get("reactions", []),
                })
            thread_data = {
                "id": tid,
                "channel": active_ch["name"],
                "parent": ep,
                "replies": replies,
                "also_send": bool(store.get("also_send")),
            }

    act_out = []
    act_unread = 0
    for a in store.get("activity", []):
        actor = member_of(store, a.get("actor_id"))
        if a.get("unread"):
            act_unread += 1
        row = dict(a)
        row["actor"] = actor["name"]
        row["color"] = actor.get("avatar_color")
        act_out.append(row)

    self_id = store.get("self_id", "alex")
    backend = store.get("backend", "demo")
    caps = dict(DEFAULT_CAPABILITIES)
    if isinstance(store.get("capabilities"), dict):
        caps.update(store["capabilities"])

    return {
        "available": True,
        "backend": backend,
        "capabilities": caps,
        "campfire": campfire_status or {"connected": False, "url": "", "email": "", "error": None, "live_ws": False},
        # Plugged-in backends (../../BACKENDS.md), and the commands waiting for
        # the `backends` mod to relay to them.
        "backends": backends or [],
        "outbox": outbox or {"epoch": "", "items": []},
        "demo_mode": bool(store.get("demo_mode", True)),
        "view": store.get("view", "feed"),
        "drawer": store.get("drawer"),
        "workspace_id": wid,
        "workspace": workspace_of(store, wid),
        "workspaces": store.get("workspaces", []),
        "folders": store.get("folders", []),
        "channel_id": cid,
        "channel": active_ch,
        "channels": channels_list,
        "voice_channels": build_voice_channels(store, wid),
        "dms": dms_list,
        "messages": msgs,
        "focused_message_id": store.get("focused_message_id"),
        "focused_reply_id": store.get("focused_reply_id"),
        "focus_seq": int(store.get("focus_seq", 0)),
        "typing": store.get("typing", {}).get(cid, []) if cid else [],
        "typing_phase": typing_phase,
        "thread": thread_data,
        "pinned": pinned,
        "files": active_ch.get("files", []),
        "members": shown_members(store),
        "member_groups": build_member_groups(store, shown_members(store)),
        "profile_id": store.get("profile_id"),
        "profile": member_of(store, store["profile_id"]) if store.get("profile_id") else None,
        "picker_mode": store.get("picker_mode"),
        "self": member_of(store, self_id),
        "huddle": build_huddle(store),
        "activity": act_out,
        "activity_unread": act_unread,
        "browser_channels": browser_list,
        "search": build_search(store),
        "toast": store.get("toast"),
        "events_triggered": int(store.get("events_triggered", 0)),
    }
