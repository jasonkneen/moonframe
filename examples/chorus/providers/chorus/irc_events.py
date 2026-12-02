"""Apply lines from an IRC server to the Chorus store (see `irc_backend.py`)."""

import time

from irc_protocol import casefold, irc_to_markdown, mentions_nick, parse_ctcp, split_names_entry, strip_formatting
from irc_state import (
    CHANNEL_LIMIT,
    MEMBER_LIMIT,
    SERVER_BUFFER,
    add_mention,
    add_message,
    add_system,
    channel_display,
    dm_id,
    ensure_channel,
    ensure_dm,
    ensure_member,
    mark_activity,
    rename_dm,
    tracked_channel_count,
    workspace,
)

LIST_LIMIT = 200
TYPING_SECONDS = 6.0
TYPING_LIMIT = 256
REACTION_LIMIT = 50

# Replies shown in the open buffer (WHOIS and friends); other numerics go to the server log.
_WHOIS = {"301", "311", "312", "313", "317", "319", "320", "330", "338", "378", "379", "671", "276", "307"}
_JOIN_ERRORS = {"403", "405", "471", "473", "474", "475", "476", "477", "489"}
_TOAST_ERRORS = _JOIN_ERRORS | {"401", "404", "406", "411", "412", "421", "432", "433", "442", "443", "461", "481", "482"}
_QUIET = {"318", "329", "333", "366", "315", "352", "354", "376", "265", "266", "250", "323"}


def handle_event(be, kind, payload, rt):
    if kind == "status":
        add_system(be.store, SERVER_BUFFER, "info", [{"text": payload, "muted": True}])
    elif kind == "registered":
        be.on_registered(payload, rt)
    elif kind in ("failed", "disconnected"):
        be.on_lost(payload, rt)
    elif kind == "message":
        handle_message(be, payload, rt)


def _server_line(be, text, mono=False, tags=None):
    if text:
        add_system(be.store, SERVER_BUFFER, "info", [{"text": text, "mono": mono}], tags)


def _channel_members(be, cid):
    ch = be.store["channels"].get(cid)
    return ch.setdefault("_members", {}) if ch is not None else {}


def _who(be, msg):
    """Member id for a message's sender, creating the member on first sight."""
    return ensure_member(be.store, msg.nick, be.mapping, msg.user, msg.host)["id"]


def _self_id(be):
    return be.store.get("self_id") or casefold(be.nick, be.mapping)


def _is_self(be, nick):
    return bool(nick) and casefold(nick, be.mapping) == casefold(be.nick, be.mapping)


def _strip_statusmsg(be, target):
    symbols = be.isupport.get("PREFIX", ("ov", "@+"))[1]
    while target and target[0] in symbols and len(target) > 1 and be.is_channel(target[1:]):
        target = target[1:]
    return target


def handle_message(be, msg, rt):
    cmd = msg.command
    handler = _HANDLERS.get(cmd)
    if handler is not None:
        handler(be, msg, rt)
        return
    if cmd.isdigit():
        _numeric(be, msg, rt)
        return
    if cmd == "ERROR":
        _server_line(be, msg.trailing)


# --- channel membership -------------------------------------------------------------------------


def _join(be, msg, rt):
    name = msg.param(0)
    cid = casefold(name, be.mapping)
    existing = be.store["channels"].get(cid)
    if existing is None or existing.get("_listed"):
        if not _is_self(be, msg.nick):
            return
        if tracked_channel_count(be.store) >= CHANNEL_LIMIT:
            return
    ch = ensure_channel(be.store, name, be.mapping)
    cid = ch["id"]
    if _is_self(be, msg.nick):
        ch["joined"] = True
        ch.pop("_listed", None)
        ch["_members"] = {}
        ch["_target"] = name
        ch["name"] = channel_display(name)
        add_system(be.store, cid, "join", [{"text": "You joined", "muted": True}, {"tag": name, "tone": "accent"}], msg.tags)
        if be.pending_focus == cid or be.store.get("channel_id") == SERVER_BUFFER:
            _focus(be, cid)
        be.remember_channel(name)
        be.request_save()
        return
    if not ch.get("joined"):
        return
    member = _who(be, msg)
    members = _channel_members(be, cid)
    if member in members or len(members) < MEMBER_LIMIT:
        members[member] = {"prefix": ""}
        ch["member_count"] = len(members)
    if len(msg.params) >= 3:
        be.store["members"][member]["bio"] = msg.params[2]
    add_system(be.store, cid, "join", [{"text": msg.nick, "strong": True}, {"text": "joined", "muted": True}], msg.tags)


def _focus(be, cid):
    be.pending_focus = None
    be.store["channel_id"] = cid
    be.store["view"] = "feed"
    ch = be.store["channels"].get(cid)
    if ch:
        ch["unread"] = False
        ch["mentions"] = 0


def _leave_channel(be, cid):
    ch = be.store["channels"].get(cid)
    if ch is None:
        return
    ch["joined"] = False
    ch["_members"] = {}
    ch["member_count"] = 0
    if be.store.get("channel_id") == cid:
        fallback = next((c["id"] for c in be.store["channels"].values() if c.get("joined") and c["id"] != cid), SERVER_BUFFER)
        be.store["channel_id"] = fallback
    be.forget_channel(cid)
    be.request_save()


def _part(be, msg, rt):
    cid = casefold(msg.param(0), be.mapping)
    reason = msg.param(1)
    if _is_self(be, msg.nick):
        _leave_channel(be, cid)
        return
    _channel_members(be, cid).pop(casefold(msg.nick, be.mapping), None)
    ch = be.store["channels"].get(cid)
    if ch is not None:
        ch["member_count"] = len(ch["_members"])
        parts = [{"text": msg.nick, "strong": True}, {"text": "left", "muted": True}]
        if reason:
            parts.append({"text": f"({strip_formatting(reason)})", "muted": True})
        add_system(be.store, cid, "leave", parts, msg.tags)


def _kick(be, msg, rt):
    cid = casefold(msg.param(0), be.mapping)
    victim = msg.param(1)
    reason = strip_formatting(msg.param(2))
    ch = be.store["channels"].get(cid)
    if ch is None:
        return
    parts = [{"text": victim, "strong": True}, {"text": f"was kicked by {msg.nick}", "muted": True}]
    if reason:
        parts.append({"text": f"({reason})", "muted": True})
    add_system(be.store, cid, "leave", parts, msg.tags)
    if _is_self(be, victim):
        rt.set_toast(f"Kicked from {ch['_target']} by {msg.nick}: {reason or 'no reason'}", "muted")
        _leave_channel(be, cid)
        return
    _channel_members(be, cid).pop(casefold(victim, be.mapping), None)
    ch["member_count"] = len(ch["_members"])


def _quit(be, msg, rt):
    mid = casefold(msg.nick, be.mapping)
    reason = strip_formatting(msg.param(0))
    parts = [{"text": msg.nick, "strong": True}, {"text": "quit", "muted": True}]
    if reason:
        parts.append({"text": f"({reason})", "muted": True})
    for cid, ch in be.store["channels"].items():
        members = ch.get("_members") or {}
        if mid in members:
            members.pop(mid)
            ch["member_count"] = len(members)
            add_system(be.store, cid, "leave", parts, msg.tags)
    member = be.store["members"].get(mid)
    if member is not None:
        member["status"] = "offline"
    dm = be.store["channels"].get(dm_id(msg.nick, be.mapping))
    if dm is not None:
        add_system(be.store, dm["id"], "leave", parts, msg.tags)


def _nick(be, msg, rt):
    old, new = msg.nick, msg.param(0)
    old_id, new_id = casefold(old, be.mapping), casefold(new, be.mapping)
    member = ensure_member(be.store, new, be.mapping, msg.user, msg.host, is_self=_is_self(be, new))
    previous = be.store["members"].get(old_id)
    if previous is not None and old_id != new_id:
        for key in ("bio", "location", "status"):
            if key in previous:
                member[key] = previous[key]
        previous["status"] = "offline"
    parts = [{"text": old, "strong": True}, {"text": "is now known as", "muted": True}, {"text": new, "strong": True}]
    for cid, ch in be.store["channels"].items():
        members = ch.get("_members") or {}
        if old_id in members:
            members[new_id] = members.pop(old_id)
            add_system(be.store, cid, "info", parts, msg.tags)
    rename_dm(be.store, old, new, be.mapping)
    if be.store.get("self_id") == old_id or _is_self(be, new):
        be.store["self_id"] = new_id
        member["title"] = "You"
        rt.set_toast(f"You are now known as {new}")
        if be.config is not None:
            be.config.nick = new
            be.request_save()


# --- messages -----------------------------------------------------------------------------------


def _privmsg(be, msg, rt):
    target = _strip_statusmsg(be, msg.param(0))
    text = msg.param(1)
    notice = msg.command == "NOTICE"
    from_server = not msg.user and not msg.host and "." in (msg.nick or msg.source or ".")
    if not msg.nick or from_server or target in ("*", "AUTH") and notice:
        _server_line(be, strip_formatting(text), tags=msg.tags)
        return
    ctcp = parse_ctcp(text)
    if ctcp and ctcp[0] != "ACTION":
        if notice:
            _server_line(be, f"CTCP {ctcp[0]} reply from {msg.nick}: {strip_formatting(ctcp[1])}")
        return
    body = irc_to_markdown(ctcp[1] if ctcp else text)
    if ctcp:
        body = f"_{body.strip()}_"
    from_self = _is_self(be, msg.nick)
    if be.is_channel(target):
        cid = casefold(target, be.mapping)
        ch = be.store["channels"].get(cid)
        if ch is None or ch.get("_listed") or (not ch.get("joined") and not from_self):
            return
        label = target
    else:
        peer = target if from_self else msg.nick
        if notice and dm_id(peer, be.mapping) not in be.store["channels"]:
            _server_line(be, f"-{msg.nick}- {strip_formatting(text)}", tags=msg.tags)
            return
        cid = ensure_dm(be.store, peer, be.mapping)["id"]
        label = peer
    author = _who(be, msg)
    mentioned = not from_self and (label == msg.nick or mentions_nick(text, be.nick))
    entry = add_message(be.store, cid, author, body, msg.tags, mentioned=mentioned, notice=notice)
    be.typing_expires.pop((cid, msg.nick), None)
    be.rebuild_typing()
    if from_self:
        return
    # Only the channel on screen counts as read: a network in the background has none.
    on_screen = be.store.get("channel_id") if be.visible else None
    mark_activity(be.store, cid, on_screen)
    if mentioned:
        add_mention(be.store, cid, author, entry, label, on_screen)


def _tagmsg(be, msg, rt):
    target = _strip_statusmsg(be, msg.param(0))
    if _is_self(be, msg.nick):
        return
    cid = casefold(target, be.mapping) if be.is_channel(target) else dm_id(msg.nick, be.mapping)
    typing = msg.tags.get("+typing") or msg.tags.get("+draft/typing")
    if typing == "active":
        key = (cid, msg.nick)
        if key in be.typing_expires or len(be.typing_expires) < TYPING_LIMIT:
            be.typing_expires[key] = time.time() + TYPING_SECONDS
            be.rebuild_typing()
    elif typing in ("paused", "done"):
        be.typing_expires.pop((cid, msg.nick), None)
        be.rebuild_typing()
    emoji = msg.tags.get("+draft/react") or msg.tags.get("+react")
    reply = msg.tags.get("+draft/reply") or msg.tags.get("+reply")
    if isinstance(emoji, str) and isinstance(reply, str):
        apply_reaction(be, cid, reply, emoji, msg.nick, mine=False)


def apply_reaction(be, cid, msgid, emoji, who, mine):
    for entry in be.store["messages"].get(cid, []):
        if entry.get("_msgid") != msgid:
            continue
        reactions = entry.setdefault("reactions", [])
        row = next((r for r in reactions if r["emoji"] == emoji), None)
        if row is None:
            if len(reactions) >= REACTION_LIMIT:
                return False
            row = {"emoji": emoji, "count": 0, "mine": False, "tooltip": ""}
            reactions.append(row)
        if mine and row.get("mine"):
            return False
        row["count"] += 1
        row["mine"] = row["mine"] or mine
        names = [n for n in row["tooltip"].split(", ") if n]
        names.append("You" if mine else who)
        row["tooltip"] = ", ".join(names[:6])
        return True
    return False


def _topic(be, msg, rt):
    cid = casefold(msg.param(0), be.mapping)
    ch = be.store["channels"].get(cid)
    if ch is None:
        return
    ch["topic"] = strip_formatting(msg.param(1))
    add_system(be.store, cid, "topic", [
        {"text": msg.nick, "strong": True},
        {"text": "changed the topic to", "muted": True},
        {"text": ch["topic"] or "(none)"},
    ], msg.tags)


def _mode(be, msg, rt):
    target = msg.param(0)
    if not be.is_channel(target):
        return
    cid = casefold(target, be.mapping)
    members = _channel_members(be, cid)
    prefix_modes, prefix_syms = be.isupport.get("PREFIX", ("ov", "@+"))
    chanmodes = str(be.isupport.get("CHANMODES") or "beI,k,l,imnpst").split(",")
    always = set(chanmodes[0] if chanmodes else "") | set(chanmodes[1] if len(chanmodes) > 1 else "")
    on_set = set(chanmodes[2] if len(chanmodes) > 2 else "")
    args = list(msg.params[2:])
    adding = True
    for ch in msg.param(1):
        if ch in "+-":
            adding = ch == "+"
            continue
        takes_arg = ch in prefix_modes or ch in always or (ch in on_set and adding)
        arg = args.pop(0) if takes_arg and args else None
        if ch in prefix_modes and arg:
            sym = prefix_syms[prefix_modes.index(ch)]
            info = members.setdefault(casefold(arg, be.mapping), {"prefix": ""})
            current = info.get("prefix", "")
            if adding and sym not in current:
                info["prefix"] = current + sym
            elif not adding:
                info["prefix"] = current.replace(sym, "")
    add_system(be.store, cid, "info", [
        {"text": msg.nick or msg.source, "strong": True},
        {"text": "set mode", "muted": True},
        {"text": " ".join(msg.params[1:]), "mono": True},
    ], msg.tags)


def _away(be, msg, rt):
    member = be.store["members"].get(casefold(msg.nick, be.mapping))
    if member is not None:
        member["status"] = "away" if msg.params else "online"
        member["status_text"] = msg.param(0) or None


def _chghost(be, msg, rt):
    ensure_member(be.store, msg.nick, be.mapping, msg.param(0), msg.param(1))


def _invite(be, msg, rt):
    channel = msg.param(1)
    rt.set_toast(f"{msg.nick} invited you to {channel} — /join {channel}")
    _server_line(be, f"{msg.nick} invited you to {channel}")


# --- numerics -----------------------------------------------------------------------------------


def _numeric(be, msg, rt):
    code = msg.command
    args = msg.params[1:]
    if code == "005":
        net = be.isupport.get("NETWORK")
        if net:
            be.store["workspaces"] = [workspace(net)]
        return
    if code == "332" and len(args) >= 2:
        ch = be.store["channels"].get(casefold(args[0], be.mapping))
        if ch is not None:
            ch["topic"] = strip_formatting(args[1])
        return
    if code == "353" and len(args) >= 3:
        cid = casefold(args[1], be.mapping)
        ch = be.store["channels"].get(cid)
        if ch is None or not ch.get("joined"):
            return
        pending = be.names_pending.setdefault(cid, {})
        symbols = be.isupport.get("PREFIX", ("ov", "@+"))[1]
        for entry in args[2].split():
            if len(pending) >= MEMBER_LIMIT:
                break
            prefixes, nick = split_names_entry(entry, symbols)
            if nick:
                pending[ensure_member(be.store, nick, be.mapping)["id"]] = {"prefix": prefixes}
        return
    if code == "366" and args:
        cid = casefold(args[0], be.mapping)
        ch = be.store["channels"].get(cid)
        names = be.names_pending.pop(cid, {})
        if ch is not None:
            ch["_members"] = names
            ch["member_count"] = len(names)
        return
    if code == "321":
        _start_list(be)
        return
    if code == "322" and len(args) >= 2:
        _list_entry(be, args)
        return
    if code == "323":
        be.listing = False
        be.list_fetched_at = time.time()
        return
    if code == "263" and be.listing:
        be.listing = False
    if code in ("372", "375"):
        _server_line(be, strip_formatting(msg.trailing), mono=True)
        return
    text = strip_formatting(" ".join(a for a in args if a))
    if code in _TOAST_ERRORS:
        rt.set_toast(text, "muted")
        if code in _JOIN_ERRORS and args:
            be.pending_focus = None
    if code in _WHOIS:
        cid = be.store.get("channel_id") or "*server"
        add_system(be.store, cid, "info", [{"text": text, "muted": True}], msg.tags)
        return
    if code in _QUIET:
        return
    _server_line(be, text, tags=msg.tags)


def _start_list(be):
    be.listing = True
    channels = be.store["channels"]
    for cid in [cid for cid, ch in channels.items() if ch.get("_listed") and not ch.get("joined")]:
        if not be.store["messages"].get(cid):
            channels.pop(cid, None)
            be.store["messages"].pop(cid, None)


def _list_entry(be, args):
    name, users = args[0], args[1]
    if not be.is_channel(name):
        return
    listed = [ch for ch in be.store["channels"].values() if ch.get("_listed")]
    try:
        count = int(users)
    except ValueError:
        count = 0
    if len(listed) >= LIST_LIMIT:
        smallest = min(listed, key=lambda c: c.get("member_count", 0))
        if smallest.get("member_count", 0) >= count:
            return
        be.store["channels"].pop(smallest["id"], None)
    cid = casefold(name, be.mapping)
    existing = be.store["channels"].get(cid)
    if existing is not None and existing.get("joined"):
        existing["member_count"] = max(existing.get("member_count", 0), count)
        return
    ch = ensure_channel(be.store, name, be.mapping)
    ch.update({"joined": False, "_listed": True, "member_count": count, "activity": f"{count} users"})
    ch["topic"] = strip_formatting(args[2] if len(args) > 2 else "")


_HANDLERS = {
    # keep-sorted start
    "AWAY": _away,
    "CHGHOST": _chghost,
    "INVITE": _invite,
    "JOIN": _join,
    "KICK": _kick,
    "MODE": _mode,
    "NICK": _nick,
    "NOTICE": _privmsg,
    "PART": _part,
    "PRIVMSG": _privmsg,
    "QUIT": _quit,
    "TAGMSG": _tagmsg,
    "TOPIC": _topic,
    # keep-sorted end
}
