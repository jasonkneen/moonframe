#!/usr/bin/env python3
"""Relay 1-to-1 private messaging process provider (`app.relay`).

Prints one JSON line whenever state changes; reads messages of the form
`{"from": ..., "message": ...}` from stdin. Demo state persists to
`$XDG_DATA_HOME/moonframe/<profile>/state.json`.
"""

import json
import os
import re
import select
import signal
import sys
import time

from seed import SAMPLE_PEAKS_A, SIM_REPLIES, initial_state

signal.signal(signal.SIGPIPE, signal.SIG_DFL)

HOME = os.environ.get("HOME", "")
_xdg = os.environ.get("XDG_DATA_HOME", "")
_profile = re.sub(rb"[^A-Za-z0-9_-]", b"-", os.environb.get(b"MOONFRAME_PROFILE", b"relay"))
DATA_DIR = (_xdg if _xdg.startswith("/") else HOME + "/.local/share") + "/moonframe/" + _profile.decode()
STATE_FILE = DATA_DIR + "/state.json"


def now_hhmm():
    return time.strftime("%H:%M")


def load_state():
    try:
        with open(STATE_FILE, encoding="utf-8") as fh:
            data = json.load(fh)
        if isinstance(data, dict) and isinstance(data.get("conversations"), list):
            return data
    except (OSError, ValueError):
        pass
    state = initial_state()
    save_state(state)
    return state


def save_state(state):
    try:
        os.makedirs(DATA_DIR, exist_ok=True)
        tmp = STATE_FILE + ".tmp"
        with open(tmp, "w", encoding="utf-8") as fh:
            json.dump(state, fh, indent=2, ensure_ascii=False)
        os.rename(tmp, STATE_FILE)
    except OSError:
        pass


def preview_for(conv):
    msgs = conv.get("messages") or []
    if not msgs:
        return ("", "", False)
    last = msgs[-1]
    t = last.get("time", "")
    mine = bool(last.get("mine"))
    if last.get("deleted"):
        return ("Message deleted", t, mine)
    if last.get("audio"):
        dur = int(last["audio"].get("duration", 0))
        return (f"Voice message (0:{dur:02d})", t, mine)
    if last.get("media"):
        return ("Photo", t, mine)
    if last.get("location"):
        return ("Location shared", t, mine)
    if last.get("call_event"):
        return ("Video call" if last["call_event"].get("kind") == "video" else "Voice call", t, mine)
    if last.get("poll"):
        return ("Poll: " + last["poll"].get("question", ""), t, mine)
    return (last.get("text", ""), t, mine)


def find_conv(state, cid):
    for conv in state["conversations"]:
        if conv["id"] == cid:
            return conv
    return None


def find_msg(conv, mid):
    if not conv:
        return None
    for msg in conv.get("messages", []):
        if msg["id"] == mid:
            return msg
    return None


def next_id(state, prefix):
    state["next_id"] = int(state.get("next_id", 100)) + 1
    return f"{prefix}-{state['next_id']}"


def build_snapshot(state):
    typing = state.get("typing")
    summaries = []
    unread_total = 0
    request_count = 0
    archived_count = 0

    for conv in state["conversations"]:
        preview, t, mine = preview_for(conv)
        if typing and typing.get("chat_id") == conv["id"]:
            preview = f"{conv['name'].split()[0]} is typing..."
            mine = False
        unread = int(conv.get("unread", 0))
        if not conv.get("archived"):
            unread_total += unread
        else:
            archived_count += 1
        if conv.get("is_request"):
            request_count += 1
        summaries.append({
            "id": conv["id"],
            "name": conv["name"],
            "color": conv.get("color"),
            "online": bool(conv.get("online")),
            "verified": bool(conv.get("verified")),
            "pinned": bool(conv.get("pinned")),
            "muted": bool(conv.get("muted")),
            "archived": bool(conv.get("archived")),
            "is_group": bool(conv.get("is_group")),
            "is_request": bool(conv.get("is_request")),
            "unread": unread,
            "preview": preview,
            "time": t,
            "mine": mine,
        })

    active = find_conv(state, state.get("selected"))
    if not active and state["conversations"]:
        active = state["conversations"][0]
        state["selected"] = active["id"]

    pinned_msg = None
    if active and active.get("pinned_message_id"):
        pm = find_msg(active, active["pinned_message_id"])
        if pm and not pm.get("deleted"):
            pinned_msg = {"id": pm["id"], "text": pm.get("text", ""), "sender": pm.get("sender", "You")}

    typing_people = []
    if typing and active and typing.get("chat_id") == active["id"]:
        typing_people = [active["name"].split()[0]]

    return {
        "self": state["self"],
        "selected": active["id"] if active else None,
        "filter": state.get("filter", "all"),
        "search": state.get("search", ""),
        "layout": state.get("layout", "signal"),
        "drawer_open": bool(state.get("drawer_open", True)),
        "modal": state.get("modal"),
        "archived_open": bool(state.get("archived_open", False)),
        "unread_total": unread_total,
        "request_count": request_count,
        "archived_count": archived_count,
        "conversations": summaries,
        "active": active,
        "pinned_message": pinned_msg,
        "typing_people": typing_people,
        "invite": state.get("invite"),
        "call": state.get("call"),
        "recording": state.get("recording"),
    }


def publish(state):
    line = json.dumps(build_snapshot(state), ensure_ascii=False, separators=(",", ":"))
    sys.stdout.write(line + "\n")
    sys.stdout.flush()


def handle_command(state, msg):
    if not isinstance(msg, dict):
        return False
    cmd = msg.get("cmd")
    if not cmd:
        return False

    active = find_conv(state, msg.get("chat_id") or state.get("selected"))

    if cmd == "select_chat":
        target = find_conv(state, msg.get("id"))
        if target:
            state["selected"] = target["id"]
            target["unread"] = 0
            return True

    elif cmd == "set_filter":
        state["filter"] = str(msg.get("filter", "all"))
        return True

    elif cmd == "set_search":
        state["search"] = str(msg.get("query", ""))
        return True

    elif cmd == "set_layout":
        layout = msg.get("layout")
        if layout in ("signal", "telegram"):
            state["layout"] = layout
            return True

    elif cmd == "toggle_drawer":
        state["drawer_open"] = not bool(state.get("drawer_open", True))
        return True

    elif cmd == "toggle_archived":
        state["archived_open"] = not bool(state.get("archived_open", False))
        return True

    elif cmd == "open_modal":
        state["modal"] = msg.get("modal")
        return True

    elif cmd == "close_modal":
        state["modal"] = None
        return True

    elif cmd == "send_message" and active:
        text = str(msg.get("text", "")).strip()
        if not text:
            return False
        new_msg = {
            "id": next_id(state, "m"),
            "day": "Today",
            "mine": True,
            "text": text,
            "time": now_hhmm(),
            "state": "delivered" if active.get("online") else "pending",
        }
        if isinstance(msg.get("reply"), dict):
            new_msg["reply"] = msg["reply"]
        if isinstance(msg.get("attachment"), dict):
            new_msg["file"] = msg["attachment"]
        active["messages"].append(new_msg)
        if active.get("use_core_thread") and (new_msg.get("file") is not None):
            active["use_core_thread"] = False
        # Schedule a short simulated reply when online and not a request
        if active.get("online") and not active.get("is_request"):
            state["typing"] = {"chat_id": active["id"], "until": time.time() + 2.2}
        return True

    elif cmd == "edit_message" and active:
        target = find_msg(active, msg.get("id"))
        text = str(msg.get("text", "")).strip()
        if target and text:
            target["text"] = text
            target["edited"] = True
            return True

    elif cmd == "delete_message" and active:
        target = find_msg(active, msg.get("id"))
        if target:
            target["deleted"] = True
            target["text"] = ""
            target.pop("media", None)
            target.pop("audio", None)
            target.pop("location", None)
            return True

    elif cmd == "retry_message" and active:
        target = find_msg(active, msg.get("id"))
        if target and target.get("state") == "failed":
            target["state"] = "delivered"
            return True

    elif cmd == "toggle_reaction" and active:
        target = find_msg(active, msg.get("id"))
        emoji = str(msg.get("emoji", "")).strip()
        if target and emoji:
            reactions = target.setdefault("reactions", [])
            for r in reactions:
                if r["emoji"] == emoji:
                    if r.get("mine"):
                        r["count"] = max(0, int(r.get("count", 1)) - 1)
                        r["mine"] = False
                    else:
                        r["count"] = int(r.get("count", 0)) + 1
                        r["mine"] = True
                    target["reactions"] = [x for x in reactions if x.get("count", 0) > 0]
                    return True
            reactions.append({"emoji": emoji, "count": 1, "mine": True})
            return True

    elif cmd == "pin_message" and active:
        mid = msg.get("id")
        if find_msg(active, mid):
            active["pinned_message_id"] = mid
            return True

    elif cmd == "unpin_message" and active:
        active["pinned_message_id"] = None
        return True

    elif cmd == "toggle_pin_chat" and active:
        active["pinned"] = not bool(active.get("pinned"))
        return True

    elif cmd == "toggle_mute_chat" and active:
        active["muted"] = not bool(active.get("muted"))
        return True

    elif cmd == "toggle_archive_chat" and active:
        active["archived"] = not bool(active.get("archived"))
        return True

    elif cmd == "set_disappearing" and active:
        val = str(msg.get("value", "off"))
        if val in ("off", "5m", "24h", "7d"):
            active["disappearing"] = val
            return True

    elif cmd == "toggle_read_receipts" and active:
        active["read_receipts"] = not bool(active.get("read_receipts", True))
        return True

    elif cmd == "verify_safety" and active:
        active["verified"] = True
        active["key_changed"] = False
        return True

    elif cmd == "unverify_safety" and active:
        active["verified"] = False
        return True

    elif cmd == "copy_invite":
        if state.get("invite"):
            state["invite"]["copied"] = True
            return True

    elif cmd == "renew_invite":
        code = f"{int(time.time()) % 9000 + 1000}-R9KP"
        state["invite"] = {
            "link": f"https://relay.example/invite/{code}",
            "seconds": 600,
            "total": 600,
            "copied": False,
        }
        return True

    elif cmd == "accept_request" and active:
        active["is_request"] = False
        active["detail"] = "Online · End-to-end encrypted"
        active["online"] = True
        active["read_receipts"] = True
        return True

    elif cmd == "block_contact" and active:
        cid = active["id"]
        state["conversations"] = [c for c in state["conversations"] if c["id"] != cid]
        if state["conversations"]:
            state["selected"] = state["conversations"][0]["id"]
        else:
            state["selected"] = None
        return True

    elif cmd == "audio_toggle" and active:
        target = find_msg(active, msg.get("id"))
        if target and target.get("audio"):
            audio = target["audio"]
            want_play = not bool(audio.get("playing"))
            for m in active["messages"]:
                if m.get("audio"):
                    m["audio"]["playing"] = False
            audio["playing"] = want_play
            if want_play and audio.get("progress", 0) >= 0.98:
                audio["progress"] = 0.0
                audio["elapsed"] = 0
            return True

    elif cmd == "audio_seek" and active:
        target = find_msg(active, msg.get("id"))
        val = msg.get("value")
        if target and target.get("audio") and isinstance(val, (int, float)):
            p = max(0.0, min(1.0, float(val)))
            target["audio"]["progress"] = p
            target["audio"]["elapsed"] = int(round(p * target["audio"].get("duration", 0)))
            return True

    elif cmd == "audio_speed" and active:
        target = find_msg(active, msg.get("id"))
        spd = msg.get("speed")
        if target and target.get("audio") and isinstance(spd, (int, float)):
            target["audio"]["speed"] = float(spd)
            return True

    elif cmd == "audio_transcript" and active:
        target = find_msg(active, msg.get("id"))
        if target and target.get("audio"):
            target["audio"]["transcript_open"] = not bool(target["audio"].get("transcript_open"))
            return True

    elif cmd == "vote_poll" and active:
        target = find_msg(active, msg.get("id"))
        opt_id = msg.get("option")
        if target and target.get("poll") and opt_id:
            for opt in target["poll"].get("options", []):
                if opt["id"] == opt_id:
                    if opt.get("mine"):
                        opt["mine"] = False
                        opt["votes"] = max(0, int(opt.get("votes", 1)) - 1)
                    else:
                        opt["mine"] = True
                        opt["votes"] = int(opt.get("votes", 0)) + 1
                elif not target["poll"].get("multiple") and opt.get("mine"):
                    opt["mine"] = False
                    opt["votes"] = max(0, int(opt.get("votes", 1)) - 1)
            return True

    elif cmd == "start_recording" and active:
        state["recording"] = {"chat_id": active["id"], "seconds": 1}
        return True

    elif cmd == "cancel_recording":
        state["recording"] = None
        return True

    elif cmd == "send_recording" and active:
        rec = state.get("recording")
        dur = max(3, int(rec.get("seconds", 5))) if isinstance(rec, dict) else 5
        state["recording"] = None
        active["use_core_thread"] = False
        active["messages"].append({
            "id": next_id(state, "m"),
            "day": "Today",
            "mine": True,
            "text": "",
            "time": now_hhmm(),
            "state": "delivered",
            "audio": {
                "duration": dur,
                "elapsed": 0,
                "progress": 0.0,
                "playing": False,
                "speed": 1.0,
                "peaks": SAMPLE_PEAKS_A,
                "transcript": "Recorded voice note (simulated in Demo Mode).",
                "transcript_open": False,
            },
        })
        return True

    elif cmd == "start_call" and active:
        kind = "video" if msg.get("kind") == "video" else "audio"
        state["call"] = {
            "chat_id": active["id"],
            "name": active["name"],
            "color": active.get("color"),
            "kind": kind,
            "seconds": 0,
            "muted": False,
            "camera": kind == "video",
        }
        return True

    elif cmd == "end_call":
        call = state.get("call")
        if call:
            target = find_conv(state, call["chat_id"])
            if target:
                mins, secs = divmod(int(call.get("seconds", 0)), 60)
                target["use_core_thread"] = False
                target["messages"].append({
                    "id": next_id(state, "m"),
                    "day": "Today",
                    "mine": True,
                    "text": "",
                    "time": now_hhmm(),
                    "call_event": {
                        "kind": call.get("kind", "audio"),
                        "direction": "outgoing",
                        "missed": False,
                        "duration": f"{mins}m {secs:02d}s",
                    },
                })
        state["call"] = None
        return True

    elif cmd == "toggle_call_mute":
        if state.get("call"):
            state["call"]["muted"] = not bool(state["call"].get("muted"))
            return True

    elif cmd == "toggle_call_cam":
        if state.get("call"):
            state["call"]["camera"] = not bool(state["call"].get("camera"))
            return True

    elif cmd == "sim_reply" and active:
        state["typing"] = {"chat_id": active["id"], "until": time.time() + 1.8}
        return True

    elif cmd == "sim_key_change" and active:
        active["key_changed"] = True
        active["verified"] = False
        return True

    elif cmd == "sim_call" and active:
        state["call"] = {
            "chat_id": active["id"],
            "name": active["name"],
            "color": active.get("color"),
            "kind": "video",
            "seconds": 0,
            "muted": False,
            "camera": True,
        }
        return True

    elif cmd == "reset_demo":
        fresh = initial_state()
        state.clear()
        state.update(fresh)
        return True

    return False


def tick(state, dt):
    changed = False

    # Typing -> simulated incoming reply
    typing = state.get("typing")
    if typing and time.time() >= float(typing.get("until", 0)):
        conv = find_conv(state, typing.get("chat_id"))
        state["typing"] = None
        if conv:
            reply_idx = int(state.get("next_id", 0)) % len(SIM_REPLIES)
            conv["messages"].append({
                "id": next_id(state, "m"),
                "day": "Today",
                "mine": False,
                "sender": conv["name"],
                "text": SIM_REPLIES[reply_idx],
                "time": now_hhmm(),
            })
            if state.get("selected") != conv["id"]:
                conv["unread"] = int(conv.get("unread", 0)) + 1
        changed = True

    # Live audio playback simulation
    for conv in state.get("conversations", []):
        for m in conv.get("messages", []):
            audio = m.get("audio")
            if audio and audio.get("playing"):
                dur = max(1.0, float(audio.get("duration", 10)))
                step = dt * float(audio.get("speed", 1.0)) / dur
                nxt = float(audio.get("progress", 0.0)) + step
                if nxt >= 1.0:
                    audio["progress"] = 1.0
                    audio["elapsed"] = int(dur)
                    audio["playing"] = False
                else:
                    audio["progress"] = nxt
                    audio["elapsed"] = int(round(nxt * dur))
                changed = True

    # Voice recording timer
    if state.get("recording"):
        state["recording"]["seconds"] = float(state["recording"].get("seconds", 0)) + dt
        changed = True

    # Active call timer
    if state.get("call"):
        state["call"]["seconds"] = float(state["call"].get("seconds", 0)) + dt
        changed = True

    # Invite countdown while invite modal is open
    if state.get("modal") == "invite" and state.get("invite"):
        sec = float(state["invite"].get("seconds", 0))
        if sec > 0:
            state["invite"]["seconds"] = max(0.0, sec - dt)
            changed = True

    return changed


def main():
    state = load_state()
    publish(state)

    last_tick = time.monotonic()
    while True:
        ready, _, _ = select.select([sys.stdin], [], [], 0.5)
        dirty = False
        if ready:
            line = sys.stdin.readline()
            if not line:
                break
            try:
                envelope = json.loads(line)
                payload = envelope.get("message") if isinstance(envelope, dict) else None
                if handle_command(state, payload):
                    dirty = True
            except ValueError:
                pass

        now = time.monotonic()
        dt = now - last_tick
        if dt >= 0.45:
            last_tick = now
            if tick(state, dt):
                dirty = True

        if dirty:
            save_state(state)
            publish(state)


if __name__ == "__main__":
    main()
