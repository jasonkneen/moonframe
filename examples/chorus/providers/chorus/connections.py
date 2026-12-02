"""Commands that move between Chorus's open connections (Demo, IRC networks,
Campfire): the rail, the Inbox, and adding or dropping a connection. Every
connection stays open while another is on screen.
"""

from workspaces import INBOX_ID


def _show_demo(rt):
    rt.active_backend = "demo"
    rt.demo_store["demo_mode"] = True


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
        if wid == "campfire" and rt.campfire.connected:
            rt.active_backend = "campfire"
            return True
        if wid in rt.ircs.nets:
            rt.active_backend = "irc"
            rt.ircs.active_id = wid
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
            rt.active_backend = "campfire"
        elif conn in rt.ircs.nets:
            rt.active_backend = "irc"
            rt.ircs.active_id = conn
        elif conn == "demo":
            _show_demo(rt)
        else:
            return True
        rt.ircs.fresh = False
        rt.handle_message({"cmd": "open_channel", "channel_id": cid})
        return True

    if cmd == "disconnect_irc":
        nid = str(msg.get("network") or rt.ircs.active_id or "")
        label = rt.ircs.nets[nid].network if nid in rt.ircs.nets else "IRC"
        rt.ircs.remove(nid, forget=bool(msg.get("forget")))
        fall_back(rt)
        rt.set_toast(f"Disconnected from {label}", "muted")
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
                rt.active_backend = "irc"
                rt.ircs.active_id = rt.ircs.active_id or next(iter(rt.ircs.nets))
            elif rt.ircs.blank.saved.get("account"):
                rt.active_modal = "irc"  # passwords are never saved: ask for it again
            elif rt.ircs.blank.saved.get("host"):
                saved = rt.ircs.blank.saved
                rt.connect_irc({**saved, "server": f"{saved['host']}:{saved.get('port', 6697)}"})
            return True
        return False  # campfire: reconnecting a saved session lives in the runtime

    return False
