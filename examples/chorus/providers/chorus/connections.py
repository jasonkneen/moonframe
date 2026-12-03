"""Commands that move between Chorus's open connections (Demo, IRC networks,
Campfire): the rail, the Inbox, and adding or dropping a connection. Every
connection stays open while another is on screen.
"""

from workspaces import INBOX_ID


def _show_demo(rt):
    leave_plugin(rt)
    rt.active_backend = "demo"
    rt.demo_store["demo_mode"] = True


def leave_plugin(rt):
    """Plug-ins run one at a time and only while on screen (plugins.py): moving
    the screen to another connection stops the plug-in shown, keeping its session."""
    if rt.plugins.known(rt.active_backend) is not None:
        rt.plugins.leave(rt)


def mark_shown_read(rt):
    """The conversation a connection shows when brought back on screen is now read."""
    store = rt.store
    ch = store.get("channels", {}).get(store.get("channel_id") or "")
    if ch is not None:
        ch["unread"] = False
        ch["mentions"] = 0


def _open_saved(rt, settings):
    """A saved network that is not open: connect, or ask for the password it needs."""
    if settings.get("account"):
        rt.ircs.ask_again(settings)
        rt.active_modal = "irc"
        return
    rt.connect_irc({**settings, "server": f"{settings['host']}:{settings.get('port', 6697)}"})


def fall_back(rt):
    """After the open connection goes away: another IRC network, Campfire, or Demo."""
    if rt.ircs.nets:
        rt.active_backend = "irc"
        if rt.ircs.active_id not in rt.ircs.nets:
            rt.ircs.active_id = next(iter(rt.ircs.nets))
    elif rt.campfire.connected:
        rt.active_backend = "campfire"
    else:
        _show_demo(rt)


def handle(rt, msg):
    """Handle a connection-level command; returns True when it was one."""
    cmd = msg.get("cmd")

    if cmd == "select_workspace":
        wid = str(msg.get("workspace_id") or "")
        rt.sidebar_mode = "workspace"
        rt.ircs.fresh = False
        if rt.plugins.known(wid) is not None:
            rt.plugins.handle(rt, {"cmd": "switch_backend", "backend": wid})
            return True
        if wid == "campfire" and rt.campfire.connected:
            leave_plugin(rt)
            rt.active_backend = "campfire"
            mark_shown_read(rt)
            return True
        if wid in rt.ircs.nets:
            leave_plugin(rt)
            rt.active_backend = "irc"
            rt.ircs.active_id = wid
            mark_shown_read(rt)
            return True
        offline = dict(rt.ircs.offline())
        if wid in offline:
            _open_saved(rt, offline[wid])
            return True
        _show_demo(rt)
        return False  # the demo handler switches between its own workspaces

    if cmd == "toggle_folder" and str(msg.get("folder_id") or "").startswith("folder-"):
        rt.collapsed ^= {msg["folder_id"]}
        return True

    if cmd == "open_inbox":
        rt.sidebar_mode = INBOX_ID if rt.sidebar_mode != INBOX_ID else "workspace"
        return True

    if cmd == "inbox_open":
        conn = str(msg.get("connection") or "")
        cid = msg.get("channel_id")
        if conn == "campfire" and rt.campfire.connected:
            leave_plugin(rt)
            rt.active_backend = "campfire"
        elif conn in rt.ircs.nets:
            leave_plugin(rt)
            rt.active_backend = "irc"
            rt.ircs.active_id = conn
        elif conn == "demo":
            _show_demo(rt)
        elif rt.plugins.known(conn) is not None and rt.plugins.known(conn).connected:
            rt.active_backend = conn  # the signed-in plug-in: already the one on screen
        else:
            return True
        rt.ircs.fresh = False
        rt.handle_message({"cmd": "open_channel", "channel_id": cid})
        return True

    if cmd in ("disconnect_irc", "forget_irc"):
        nid = str(msg.get("network") or rt.ircs.active_id or "")
        label = rt.ircs.nets[nid].network if nid in rt.ircs.nets else "IRC"
        forget = cmd == "forget_irc" or bool(msg.get("forget"))
        if forget and not rt.ircs.forget(nid):
            return True  # not a network Chorus knows: never touch the disk for it
        if not forget:
            rt.ircs.remove(nid)
        if rt.active_backend == "irc":
            fall_back(rt)
        rt.set_toast(f"{'Forgot' if forget else 'Disconnected from'} {label}", "muted")
        return True

    if cmd == "switch_backend":
        target = msg.get("backend")
        rt.sidebar_mode = "workspace"
        if target == "demo":
            _show_demo(rt)
            rt.set_toast("Switched to Demo Mode")
            return True
        if target == "irc":
            if rt.ircs.nets:
                leave_plugin(rt)
                rt.active_backend = "irc"
                rt.ircs.active_id = rt.ircs.active_id or next(iter(rt.ircs.nets))
                mark_shown_read(rt)
            elif rt.ircs.blank.saved.get("host"):
                _open_saved(rt, rt.ircs.blank.saved)
            return True
        return False  # campfire: reconnecting a saved session lives in the runtime

    return False
