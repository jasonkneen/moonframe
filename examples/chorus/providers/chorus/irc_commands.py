"""Chorus UI commands and composer slash commands for the IRC backend."""

import time

import commands as shared
from irc_events import apply_reaction
from irc_protocol import body_budget, casefold, ctcp, split_text
from irc_state import SERVER_BUFFER, add_message, add_system, ensure_channel, ensure_dm, target_of

LIST_REFRESH_SECONDS = 300

# UI-only commands whose demo handlers work on any store shape.
_SHARED = {
    # keep-sorted start
    "activity_dismiss",
    "activity_jump",
    "activity_read",
    "activity_read_all",
    "clear_focus",
    "close_picker",
    "close_profile",
    "dismiss_toast",
    "jump_message",
    "open_picker",
    "open_profile",
    "search_add_token",
    "search_jump",
    "search_remove_token",
    "search_update",
    "set_drawer",
    "set_notifications",
    "toggle_star",
    # keep-sorted end
}

SLASH_HELP = (
    "/join #channel · /part · /me action · /msg nick text · /query nick · /nick name · "
    "/topic text · /whois nick · /away text · /list · /quote RAW LINE"
)


def handle_command(be, msg, rt):
    cmd = msg.get("cmd")
    store = be.store
    handler = _COMMANDS.get(cmd)
    if handler is not None:
        handler(be, msg, rt)
    elif cmd in _SHARED:
        shared.handle(store, msg, rt)


def _require_online(be, rt):
    if be.conn is None or be.status != "online":
        rt.set_toast(f"Not connected to {be.network} yet", "muted")
        return False
    return True


def _open_channel(be, msg, rt):
    cid = str(msg.get("channel_id") or "")
    if cid in be.store["channels"]:
        shared.open_channel(be.store, cid, focus_msg=msg.get("focus_message_id"))


def _set_view(be, msg, rt):
    view = msg.get("view", "feed")
    if view not in ("feed", "activity", "browser", "search"):
        return
    be.store["view"] = view
    if view == "browser" and be.conn is not None and be.status == "online":
        stale = time.time() - be.list_fetched_at > LIST_REFRESH_SECONDS
        if stale and not be.listing:
            be.listing = True
            be.conn.send("LIST")
            rt.set_toast(f"Fetching the channel list from {be.network}…")


def _join(be, name, rt, key=None, focus=True):
    if not name:
        return
    if not be.is_channel(name):
        name = "#" + name
    if focus:
        be.pending_focus = casefold(name, be.mapping)
        ch = be.store["channels"].get(be.pending_focus)
        if ch is not None and ch.get("joined"):
            shared.open_channel(be.store, ch["id"])
            be.pending_focus = None
            return
    if _require_online(be, rt):
        be.conn.send("JOIN", name, *([key] if key else []))


def _join_channel(be, msg, rt):
    cid = str(msg.get("channel_id") or "")
    target = target_of(be.store, cid) or cid
    _join(be, target, rt)


def _create_channel(be, msg, rt):
    name = str(msg.get("name") or "").strip().replace(" ", "-")
    _join(be, name, rt)


def _leave_channel(be, msg, rt):
    cid = str(msg.get("channel_id") or be.store.get("channel_id") or "")
    target = target_of(be.store, cid)
    if target and be.is_channel(target) and _require_online(be, rt):
        be.conn.send("PART", target, "Leaving")


def _close_dm(be, msg, rt):
    cid = str(msg.get("channel_id") or "")
    ch = be.store["channels"].get(cid)
    if ch is None or not ch.get("is_dm"):
        return
    be.store["channels"].pop(cid, None)
    be.store["messages"].pop(cid, None)
    if be.store.get("channel_id") == cid:
        be.store["channel_id"] = SERVER_BUFFER


def _open_dm(be, nick, rt, text=""):
    nick = (nick or "").strip()
    if not nick:
        return None
    ch = ensure_dm(be.store, nick, be.mapping)
    shared.open_channel(be.store, ch["id"])
    if text:
        send_text(be, ch["id"], text, rt)
    return ch


def _picker(be, msg, rt):
    be.store["picker_mode"] = None
    be.store["profile_id"] = None
    if msg.get("cmd") == "quick_dm":
        ids = [str(msg.get("member_id") or "")]
    else:
        ids = [str(i) for i in (msg.get("member_ids") or [])]
    for mid in ids:
        member = be.store["members"].get(mid)
        if member is not None and mid != be.store.get("self_id"):
            _open_dm(be, member["name"], rt, (msg.get("text") or "").strip())


def _update_topic(be, msg, rt):
    cid = str(msg.get("channel_id") or be.store.get("channel_id") or "")
    target = target_of(be.store, cid)
    if target and be.is_channel(target) and _require_online(be, rt):
        be.conn.send("TOPIC", target, str(msg.get("topic") or "").strip())


def _toggle_reaction(be, msg, rt):
    cid = str(msg.get("channel_id") or be.store.get("channel_id") or "")
    mid = str(msg.get("message_id") or "")
    emoji = str(msg.get("emoji") or "").strip()
    entry = next((m for m in be.store["messages"].get(cid, []) if m.get("id") == mid), None)
    target = target_of(be.store, cid)
    if entry is None or not emoji or not target:
        return
    if not (be.conn and "message-tags" in be.conn.caps and entry.get("_msgid")):
        rt.set_toast(f"{be.network} does not support reactions", "muted")
        return
    if apply_reaction(be, cid, entry["_msgid"], emoji, be.nick, mine=True):
        be.conn.send("TAGMSG", target, tags={"+draft/react": emoji, "+draft/reply": entry["_msgid"]})


def _cannot_edit(be, msg, rt):
    rt.set_toast("IRC messages cannot be edited or deleted once sent", "muted")


def _refresh(be, msg, rt):
    be.list_fetched_at = 0.0
    _set_view(be, {"view": "browser"}, rt)


def _send_message(be, msg, rt):
    text = str(msg.get("text") or "")
    if not text.strip():
        return
    cid = be.store.get("channel_id") or SERVER_BUFFER
    if text.startswith("/") and not text.startswith("//"):
        run_slash(be, cid, text, rt)
        return
    if text.startswith("//"):
        text = text[1:]
    send_text(be, cid, text, rt)


def send_text(be, cid, text, rt, action=False, notice=False):
    target = target_of(be.store, cid)
    if not target:
        rt.set_toast("This is the server log — /join #channel or /msg nick to talk", "muted")
        return
    if not _require_online(be, rt):
        return
    command = "NOTICE" if notice else "PRIVMSG"
    source_len = len(f"{be.nick}!~{be.config.username}@") + 64
    budget = body_budget(command, target, source_len=source_len, wrap=9 if action else 0)
    echo = "echo-message" in be.conn.caps
    for chunk in split_text(text, budget):
        be.conn.send(command, target, ctcp("ACTION", chunk) if action else chunk)
        if not echo:
            body = f"_{chunk}_" if action else chunk
            add_message(be.store, cid, be.store.get("self_id"), body, notice=notice)


def run_slash(be, cid, text, rt):
    verb, _, rest = text[1:].partition(" ")
    verb = verb.lower()
    rest = rest.strip()
    args = rest.split()
    current = target_of(be.store, cid)
    if verb in ("join", "j"):
        for name in (args[0].split(",") if args else []):
            _join(be, name, rt, key=args[1] if len(args) > 1 else None)
    elif verb in ("part", "leave"):
        chan = args[0] if args and be.is_channel(args[0]) else current
        reason = rest[len(args[0]):].strip() if args and be.is_channel(args[0]) else rest
        if chan and be.is_channel(chan) and _require_online(be, rt):
            be.conn.send("PART", chan, reason or "Leaving")
    elif verb == "me":
        send_text(be, cid, rest, rt, action=True)
    elif verb in ("msg", "query", "q") and args:
        body = rest[len(args[0]):].strip()
        if be.is_channel(args[0]):
            if body:
                ch = ensure_channel(be.store, args[0], be.mapping, joined=False)
                send_text(be, ch["id"], body, rt)
        elif verb == "msg" and body:
            ch = ensure_dm(be.store, args[0], be.mapping)
            send_text(be, ch["id"], body, rt)
        else:
            _open_dm(be, args[0], rt, body)
    elif verb == "notice" and len(args) >= 2:
        if be.is_channel(args[0]):
            target_cid = ensure_channel(be.store, args[0], be.mapping, joined=False)["id"]
        else:
            target_cid = ensure_dm(be.store, args[0], be.mapping)["id"]
        send_text(be, target_cid, rest[len(args[0]):].strip(), rt, notice=True)
    elif verb == "nick" and args and _require_online(be, rt):
        be.conn.send("NICK", args[0])
    elif verb == "topic" and current and be.is_channel(current) and _require_online(be, rt):
        be.conn.send("TOPIC", current, *([rest] if rest else []))
    elif verb == "whois" and args and _require_online(be, rt):
        be.conn.send("WHOIS", args[0])
    elif verb == "away" and _require_online(be, rt):
        be.conn.send("AWAY", *([rest] if rest else []))
    elif verb == "list":
        be.list_fetched_at = 0.0
        _set_view(be, {"view": "browser"}, rt)
    elif verb in ("quote", "raw") and rest and _require_online(be, rt):
        be.conn.send_raw(rest)
    elif verb == "clear":
        be.store["messages"][cid] = []
    elif verb == "quit":
        rt.handle_message({"cmd": "disconnect_irc"})
    elif verb == "help":
        add_system(be.store, cid, "info", [{"text": SLASH_HELP, "muted": True}])
    elif verb == "close" and be.store["channels"].get(cid, {}).get("is_dm"):
        _close_dm(be, {"channel_id": cid}, rt)
    elif _require_online(be, rt):
        # Anything else goes to the server as typed, the way most IRC clients do it.
        be.conn.send_raw(f"{verb.upper()} {rest}".strip())


_COMMANDS = {
    # keep-sorted start
    "close_dm": _close_dm,
    "confirm_picker": _picker,
    "create_channel": _create_channel,
    "delete_message": _cannot_edit,
    "edit_message": _cannot_edit,
    "join_channel": _join_channel,
    "leave_channel": _leave_channel,
    "open_channel": _open_channel,
    "quick_dm": _picker,
    "refresh_irc": _refresh,
    "send_message": _send_message,
    "set_view": _set_view,
    "toggle_reaction": _toggle_reaction,
    "update_topic": _update_topic,
    # keep-sorted end
}
