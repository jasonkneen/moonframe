"""The far-left rail and the Inbox across every connection Chorus has open.

The rail lists the Demo workspaces, then an IRC folder with a tile per
network and a Campfire folder; an Inbox tile on top merges direct messages
and mentions from all of them, each row tagged with its network.
"""

IRC_COLOR = "#0d9488"
CAMPFIRE_COLOR = "#ea580c"
OFFLINE_COLOR = "#9ca3af"
PLUGIN_COLOR = "#6366f1"
INBOX_LIMIT = 40
INBOX_ID = "inbox"
_MARKDOWN = str.maketrans("", "", "*`~")


def _initials(name):
    letters = "".join(ch for ch in (name or "") if ch.isalnum())
    return (letters[:2] or "??").upper()


def _counts(store):
    unread = False
    mentions = 0
    for ch in store.get("channels", {}).values():
        if ch.get("joined", True) is False:
            continue
        unread = unread or bool(ch.get("unread"))
        mentions += int(ch.get("mentions") or 0)
    return unread, mentions


def connections(rt):
    """Every open connection as (id, label, protocol, store), in rail order."""
    out = []
    if rt.demo_store.get("demo_mode", True):
        out.append(("demo", "Demo", "demo", rt.demo_store))
    for nid, be in rt.ircs.nets.items():
        out.append((nid, be.network, "irc", be.store))
    if rt.campfire.connected:
        out.append(("campfire", rt.campfire._server_name(), "campfire", rt.campfire.store))
    for pid, plugin in _plugins(rt):
        out.append((pid, plugin.title, pid, plugin.store))
    return out


def _plugins(rt):
    """Plugged-in backends that are signed in (only one at a time: plugins.py)."""
    return [(pid, be) for pid, be in rt.plugins.backends.items() if be.connected]


def active_connection_id(rt):
    if rt.active_backend == "irc":
        return rt.ircs.active_id
    return rt.active_backend


def build_rail(rt, inbox):
    items = []
    if rt.demo_store.get("demo_mode", True):
        items.extend(rt.demo_store.get("workspaces", []))
    irc_tiles = []
    for nid, be in rt.ircs.nets.items():
        unread, mentions = _counts(be.store)
        state = {"online": "online", "reconnecting": "reconnecting…"}.get(be.status, "connecting…")
        irc_tiles.append({
            "id": nid,
            "name": be.network,
            "initial": _initials(be.network),
            "color": IRC_COLOR,
            "unread": unread,
            "mentions": mentions,
            "tooltip": f"{be.network} · IRC · {state}",
        })
    for nid, saved in rt.ircs.offline():
        name = saved.get("network") or saved.get("host")
        how = "sign in to connect" if saved.get("account") else "click to connect"
        irc_tiles.append({
            "id": nid,
            "name": name,
            "initial": _initials(name),
            "color": OFFLINE_COLOR,
            "unread": False,
            "mentions": 0,
            "tooltip": f"{name} · IRC · offline, {how} (right-click to forget)",
            "context": {"cmd": "forget_irc", "network": nid},
        })
    if irc_tiles:
        items.append({"id": "folder-irc", "name": "IRC", "color": IRC_COLOR, "collapsed": "folder-irc" in rt.collapsed, "items": irc_tiles})
    if rt.campfire.connected:
        unread, mentions = _counts(rt.campfire.store)
        name = rt.campfire._server_name()
        items.append({
            "id": "folder-campfire",
            "name": "Campfire",
            "color": CAMPFIRE_COLOR,
            "collapsed": "folder-campfire" in rt.collapsed,
            "items": [{
                "id": "campfire",
                "name": name,
                "initial": _initials(name),
                "color": CAMPFIRE_COLOR,
                "unread": unread,
                "mentions": mentions,
                "tooltip": f"{name} · ONCE Campfire",
            }],
        })
    for pid, plugin in _plugins(rt):
        unread, mentions = _counts(plugin.store)
        name = plugin._server_name()
        items.append({
            "id": f"folder-{pid}",
            "name": plugin.title,
            "color": PLUGIN_COLOR,
            "collapsed": f"folder-{pid}" in rt.collapsed,
            "items": [{
                "id": pid,
                "name": name,
                "initial": _initials(name),
                "color": PLUGIN_COLOR,
                "unread": unread,
                "mentions": mentions,
                "tooltip": f"{name} · {plugin.title}",
            }],
        })
    live = bool(rt.ircs.nets) or rt.campfire.connected or bool(_plugins(rt))
    in_inbox = rt.sidebar_mode == INBOX_ID
    if rt.active_backend == "demo":
        selected = rt.demo_store.get("workspace_id")
    else:
        selected = active_connection_id(rt)
    return {
        "items": items,
        "folders": rt.demo_store.get("folders", []) if rt.demo_store.get("demo_mode", True) else [],
        "selected": None if in_inbox else selected,
        "inbox": {"count": inbox["unread"], "selected": in_inbox} if live else None,
    }


def _last_message(store, cid):
    for entry in reversed(store.get("messages", {}).get(cid, [])):
        if entry.get("entry") == "message":
            return entry
    return None


def _member(store, mid):
    return store.get("members", {}).get(mid) or {}


def build_inbox(rt):
    """Direct messages and channels that mention you, newest first, unread on top."""
    rows = []
    active = active_connection_id(rt)
    for conn_id, label, protocol, store in connections(rt):
        for cid, ch in store.get("channels", {}).items():
            mentions = int(ch.get("mentions") or 0)
            if not ch.get("is_dm") and not mentions:
                continue
            last = _last_message(store, cid)
            author = _member(store, last.get("author_id")) if last else {}
            body = (last or {}).get("body") or ""
            preview = body if ch.get("is_dm") or not author else f"{author.get('name', '')}: {body}"
            peer = _member(store, ch.get("member_id"))
            unread = bool(ch.get("unread")) or mentions > 0
            rows.append({
                "id": f"{conn_id}|{cid}",
                "connection": conn_id,
                "channel_id": cid,
                "name": ch.get("name", cid) if ch.get("is_dm") else f"#{ch.get('name', cid)}",
                "network": label,
                "protocol": protocol,
                "preview": " ".join(preview.translate(_MARKDOWN).split())[:120],
                "time": (last or {}).get("time") or "",
                "unread": unread,
                "mentions": mentions,
                "presence": peer.get("status"),
                "color": peer.get("avatar_color") or ch.get("color"),
                "selected": conn_id == active and cid == store.get("channel_id"),
                "_ts": int((last or {}).get("ts") or 0),
            })
    rows.sort(key=lambda r: (not r["unread"], -r["_ts"]))
    unread = sum(1 for r in rows if r["unread"])  # before trimming: the badge counts everything waiting
    rows = rows[:INBOX_LIMIT]
    for row in rows:
        row.pop("_ts")
    return {"rows": rows, "unread": unread}
