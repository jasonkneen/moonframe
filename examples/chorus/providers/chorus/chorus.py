#!/usr/bin/env python3
"""Chorus team chat process provider (`app.chorus`).

Reads JSON-line commands (`{"from": ..., "message": ...}`) from stdin and
publishes the full normalized workspace snapshot to stdout whenever state
changes. Ships with an instant scripted Demo Mode (`seed.py`), a live adapter
for stock `basecamp/once-campfire` servers (`campfire_backend.py`), and an IRC
client for any IRC network (`irc_backend.py`); other servers (Matrix,
Zulip...) plug in as `chorus-<id>` providers (`plugins.py`, ../../BACKENDS.md).
"""

import fcntl
import json
import os
import re
import select
import sys
import time

from campfire_backend import CampfireBackend
import connections
from commands import handle, next_id, now_label
from irc_backend import parse_server
from irc_networks import IrcNetworks
from plugins import Plugins
from seed import make_seed
from snapshot import find_message, member_of, out
from workspaces import build_inbox, build_rail

HOME = os.environ.get("HOME", "")
_xdg = os.environ.get("XDG_DATA_HOME", "")
_profile = re.sub(rb"[^A-Za-z0-9_-]", b"-", os.environb.get(b"MOONFRAME_PROFILE", b"chorus"))
DATA = (_xdg if _xdg.startswith("/") else HOME + "/.local/share") + "/moonframe/" + _profile.decode()
FILE = DATA + "/state.json"
CAMPFIRE_FILE = DATA + "/campfire.json"
IRC_FILE = DATA + "/irc.json"  # before several networks; moved into irc/ on load
RESUME_FILE = DATA + "/backend.json"

SCRIPTED_REPLIES = [
    ("maya", "Love that direction! Just updated the Figma frame to match."),
    ("kenji", "Checked the build graph — zero extra deps when `chat-ui` is off."),
    ("elena", "Added that to the launch checklist and pinned it for the team."),
    ("priya", "Looks super crisp in both light and dark themes!"),
    ("marcus", "CI is green across macOS, Linux, Windows, and Rune."),
]


def encode(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":"))


def read_json(path):
    try:
        with open(path, encoding="utf-8") as fh:
            return json.load(fh)
    except (OSError, ValueError):
        return None


def _make_wake_pipe():
    r_fd, w_fd = os.pipe()
    for fd in (r_fd, w_fd):
        flags = fcntl.fcntl(fd, fcntl.F_GETFL)
        fcntl.fcntl(fd, fcntl.F_SETFL, flags | os.O_NONBLOCK)
    return r_fd, w_fd


class Runtime:
    def __init__(self, state_file=FILE, campfire_file=CAMPFIRE_FILE, irc_file=IRC_FILE, resume_file=RESUME_FILE):
        self.state_file = state_file
        self.campfire_file = campfire_file
        self.wake_r, self.wake_w = _make_wake_pipe()
        self.demo_store = {}
        self.active_backend = "demo"
        self.active_modal = None
        self.campfire = CampfireBackend(campfire_file, on_wake=self.wake)
        self.ircs = IrcNetworks(os.path.join(os.path.dirname(irc_file), "irc"), legacy_file=irc_file, on_wake=self.wake)
        self.sidebar_mode = "workspace"
        self.collapsed = set()
        self.plugins = Plugins(resume_file)
        self.pending_replies = []
        self.toast_until = 0.0
        self.last_tick = time.time()
        self.typing_phase = 1
        self.reply_cursor = 0
        self.sim_cursor = 0

    @property
    def irc(self):
        """The IRC network on screen (a blank stand-in while none is)."""
        return self.ircs.active

    @property
    def store(self):
        if self.active_backend == "campfire":
            return self.campfire.store
        if self.active_backend == "irc":
            return self.irc.store
        plugin = self.plugins.known(self.active_backend)
        if plugin is not None:
            return plugin.store
        return self.demo_store

    def wake(self):
        try:
            os.write(self.wake_w, b"x")
        except OSError:
            pass

    def drain_wake(self):
        try:
            while os.read(self.wake_r, 1024):
                pass
        except OSError:
            pass

    def close(self):
        self.campfire.disconnect(clear_saved=False)
        self.ircs.close()
        for fd in (self.wake_r, self.wake_w):
            try:
                os.close(fd)
            except OSError:
                pass

    def next_sim_index(self):
        idx = self.sim_cursor
        self.sim_cursor += 1
        return idx

    def load(self):
        loaded = read_json(self.state_file)
        if isinstance(loaded, dict) and isinstance(loaded.get("channels"), dict) and isinstance(loaded.get("members"), dict):
            self.demo_store = loaded
            # Clear ephemeral fields whose timers do not survive restarts.
            self.demo_store["typing"] = {}
            self.demo_store["toast"] = None
            self.demo_store["focused_message_id"] = None
            self.demo_store["focused_reply_id"] = None
            self.demo_store.setdefault("focus_seq", 0)
        else:
            self.demo_store = make_seed()
            self.save()

        env_url = os.environ.get("CHORUS_CAMPFIRE_URL", "").strip()
        if env_url:
            ok, err = self.campfire.connect(
                url=env_url,
                email=os.environ.get("CHORUS_CAMPFIRE_EMAIL", "").strip(),
                password=os.environ.get("CHORUS_CAMPFIRE_PASSWORD", ""),
                cookie=os.environ.get("CHORUS_CAMPFIRE_COOKIE", "").strip() or None,
                save_session=True,
            )
            if ok:
                self.active_backend = "campfire"
                self.set_toast(f"Connected to ONCE Campfire ({self.campfire._server_name()})")
            elif err:
                self.set_toast(f"Campfire auto-connect failed: {err}", "muted")

        # Networks used last time come back on their own beside Campfire, except those
        # that sign in: their password is never saved, so they wait for the dialog.
        # One takes the screen only when nothing else would show (Demo paused, no Campfire).
        idle = self.active_backend == "demo" and not self.demo_store.get("demo_mode", True)
        for saved in self.ircs.saved_networks():
            if saved.get("account"):
                continue
            server = f"{saved['host']}:{saved.get('port', 6697)}"
            self.connect_irc({**saved, "server": server}, quiet=True, show=idle)

        irc_server = os.environ.get("CHORUS_IRC_SERVER", "").strip()
        if irc_server:
            # The configured server always opens, whatever was restored; it takes the
            # screen unless Campfire was configured too.
            self.connect_irc({
                "server": irc_server,
                "port": os.environ.get("CHORUS_IRC_PORT", "").strip() or None,
                "tls": os.environ.get("CHORUS_IRC_TLS", "1").strip().lower() not in ("0", "false", "no"),
                "nick": os.environ.get("CHORUS_IRC_NICK", "").strip() or os.environ.get("USER", "chorus"),
                "realname": os.environ.get("CHORUS_IRC_REALNAME", "").strip(),
                "account": os.environ.get("CHORUS_IRC_ACCOUNT", "").strip(),
                "password": os.environ.get("CHORUS_IRC_PASSWORD", ""),
                "channels": os.environ.get("CHORUS_IRC_CHANNELS", ""),
            }, show=self.active_backend != "campfire")

    def connect_irc(self, msg, quiet=False, show=True):
        """Open an IRC network beside the other connections. Fields the form left
        untouched (absent or null) come from the saved network or the last one used."""
        saved = self.ircs.form_defaults()

        def pick(key, fallback):
            value = msg.get(key)
            return fallback if value is None else value

        saved_server = f"{saved['host']}:{saved.get('port', 6697)}" if saved.get("host") else ""
        use_account = msg.get("use_account")
        account = "" if use_account is False else pick("account", saved.get("account", ""))
        password = "" if use_account is False else (msg.get("password") or "")
        previous = (self.active_backend, self.ircs.active_id)
        attempt = {
            "server": pick("server", saved_server),
            "port": msg.get("port") or None,
            "tls": pick("tls", saved.get("tls", True)) is not False,
            "nick": pick("nick", saved.get("nick", "")),
            "realname": pick("realname", saved.get("realname", "")),
            "account": account,
            "password": password,
            "channels": pick("channels", saved.get("channels", [])),
        }
        ok, err, be = self.ircs.connect(attempt)
        if not ok:
            if not quiet:
                host, port, tls = parse_server(attempt["server"], tls=attempt["tls"], port=attempt["port"])
                kept = {k: v for k, v in attempt.items() if k not in ("server", "password")}
                self.ircs.ask_again({**kept, "host": host, "port": port, "tls": tls}, err)
                self.set_toast(f"IRC: {err}", "muted")
            return
        be.quiet = quiet
        self.active_modal = None if not quiet else self.active_modal
        if show:
            self.plugins.leave(self)  # one plug-in at a time, and only while on screen
            self.active_backend = "irc"
            self.sidebar_mode = "workspace"
            self.set_toast(f"Connecting to {be.config.host}…")
        else:
            self.active_backend, self.ircs.active_id = previous[0], previous[1] or be.net_id

    def _step_irc(self):
        changed, failures = self.ircs.step(self)
        for _nid, reason, be in failures:
            # Never got in: back to whatever is still open, and the form again
            # unless this was a network restored quietly at launch.
            if self.active_backend == "irc":
                connections.fall_back(self)
            if not getattr(be, "quiet", False):
                # Reopen the form on the attempt that failed, not on whatever is on screen.
                self.ircs.ask_again(be.settings() if be.config else {}, reason)
                self.active_modal = "irc"
            self.set_toast(f"IRC: {reason}", "muted")
        return changed

    def save(self):
        if self.active_backend != "demo":
            return
        try:
            os.makedirs(os.path.dirname(self.state_file), exist_ok=True)
            persisted = dict(self.demo_store)
            persisted["typing"] = {}
            persisted["toast"] = None
            with open(self.state_file + ".tmp", "w", encoding="utf-8") as fh:
                fh.write(json.dumps(persisted, sort_keys=True, ensure_ascii=False, indent=2) + "\n")
            os.rename(self.state_file + ".tmp", self.state_file)
        except OSError:
            pass

    def set_toast(self, text, tone="accent", seconds=4.0):
        self.store["toast"] = {"id": next_id(self.store, "toast"), "text": text, "tone": tone}
        self.toast_until = time.time() + seconds

    def _sync_typing(self):
        typing = {}
        for item in self.pending_replies:
            cid = item["channel_id"]
            name = member_of(self.demo_store, item["author_id"])["name"]
            names = typing.setdefault(cid, [])
            if name not in names:
                names.append(name)
        self.demo_store["typing"] = typing

    def clear_pending_replies(self):
        self.pending_replies = []
        self.demo_store["typing"] = {}

    def schedule_reply(self, channel_id, thread_id=None, author_id=None, body=None):
        if self.active_backend != "demo" or not self.demo_store.get("demo_mode"):
            return
        if author_id is None or body is None:
            author_id, body = SCRIPTED_REPLIES[self.reply_cursor % len(SCRIPTED_REPLIES)]
            self.reply_cursor += 1
        self.pending_replies.append({
            "channel_id": channel_id,
            "thread_id": thread_id,
            "author_id": author_id,
            "body": body,
            "due": time.time() + 1.4,
        })
        self._sync_typing()

    def any_audio_playing(self):
        if self.active_backend != "demo":
            return False
        for msgs in self.demo_store.get("messages", {}).values():
            for m in msgs:
                a = m.get("audio")
                if isinstance(a, dict) and a.get("playing"):
                    return True
        return False

    def has_typing(self):
        return any(bool(v) for v in (self.store.get("typing") or {}).values())

    def has_active_timer(self):
        if self.pending_replies or self.store.get("toast") or self.any_audio_playing() or self.has_typing():
            return True
        if self.campfire.connected or self.campfire.has_pending_work():
            return True
        if self.ircs.live():
            return True
        if self.plugins.pending() or self.plugins.known(self.active_backend) is not None:
            return True
        h = self.demo_store.get("huddle")
        return isinstance(h, dict) and bool(h.get("connected")) and bool(self.demo_store.get("demo_mode"))

    def step(self):
        now = time.time()
        changed = False

        if self.store.get("toast") and self.toast_until and now >= self.toast_until:
            self.store["toast"] = None
            self.toast_until = 0.0
            changed = True

        self.campfire.visible = self.active_backend == "campfire"
        if self.campfire.connected:
            if self.campfire.step():
                changed = True

        if self.ircs.nets:
            if self._step_irc():
                changed = True

        if self.plugins.step(self):
            changed = True

        if self.active_backend != "demo":
            if self.has_typing():
                self.typing_phase = (self.typing_phase % 3) + 1
                changed = True
            return changed

        if self.pending_replies:
            self.typing_phase = (self.typing_phase % 3) + 1
            changed = True
            due_now = [r for r in self.pending_replies if now >= r["due"]]
            if due_now:
                self.pending_replies = [r for r in self.pending_replies if now < r["due"]]
                for item in due_now:
                    cid = item["channel_id"]
                    tid = item.get("thread_id")
                    aid = item["author_id"]
                    body = item["body"]
                    now_ts = int(now)
                    if tid:
                        parent = find_message(self.demo_store, cid, tid)
                        if parent:
                            thread = parent.setdefault("thread", {"unread": False, "last_reply": "just now", "replies": []})
                            thread["replies"].append({
                                "id": next_id(self.demo_store, "t"),
                                "author_id": aid,
                                "ts": now_ts,
                                "date": "Today",
                                "time": now_label(),
                                "body": body,
                                "reactions": [],
                            })
                            thread["last_reply"] = "just now"
                    else:
                        self.demo_store["messages"].setdefault(cid, []).append({
                            "id": next_id(self.demo_store, "m"),
                            "entry": "message",
                            "author_id": aid,
                            "ts": now_ts,
                            "date": "Today",
                            "time": now_label(),
                            "short_time": now_label(),
                            "body": body,
                            "reactions": [{"emoji": "👍", "count": 1, "mine": False}],
                        })
                self._sync_typing()
                self.save()

        dt = now - self.last_tick
        tick_interval = 1.0 if (self.demo_store.get("view") == "stage" or self.any_audio_playing()) else 5.0
        if dt >= tick_interval:
            self.last_tick = now
            for msgs in self.demo_store.get("messages", {}).values():
                for m in msgs:
                    a = m.get("audio")
                    if isinstance(a, dict) and a.get("playing"):
                        dur = max(1.0, float(a.get("duration", 42)))
                        spd = float(a.get("speed", 1.0))
                        el = float(a.get("elapsed", 0)) + dt * spd
                        if el >= dur:
                            a["elapsed"] = dur
                            a["progress"] = 1.0
                            a["playing"] = False
                        else:
                            a["elapsed"] = round(el, 1)
                            a["progress"] = round(el / dur, 3)
                        changed = True

            h = self.demo_store.get("huddle")
            if isinstance(h, dict) and h.get("connected") and self.demo_store.get("demo_mode"):
                h["elapsed_seconds"] = int(h.get("elapsed_seconds", 0)) + max(1, int(round(dt)))
                vc = next((v for v in self.demo_store.get("voice_channels", []) if v["id"] == h.get("channel_id")), None)
                if vc:
                    eligible = [p for p in vc.get("participants", []) if not p.get("muted") and p["id"] != "alex"]
                    if eligible:
                        idx = (h["elapsed_seconds"] // 5) % len(eligible)
                        for i, p in enumerate(eligible):
                            p["speaking"] = (i == idx)
                changed = True

        return changed

    def handle_message(self, msg, sender=""):
        """`sender` is the mod that sent it, as Moonframe names it."""
        if not isinstance(msg, dict):
            return
        cmd = msg.get("cmd")

        if cmd == "open_modal":
            target_modal = msg.get("modal")
            if target_modal in ("campfire", "new-room", "irc"):
                self.active_modal = target_modal
                if target_modal == "campfire":
                    self.campfire.error = None
                if target_modal == "irc":
                    self.ircs.close_form()
                    self.ircs.fresh = bool(msg.get("fresh"))
                    self.ircs.form_backend().error = None
            return

        if self.plugins.handle(self, msg, sender):
            return

        if cmd == "member_query":
            # What the people picker or an @mention searches, and the people
            # picked so far: listed first, before the snapshot's member cap.
            self.store["member_query"] = str(msg.get("query") or "")[:64]
            if "keep" in msg:
                keep = msg.get("keep") if isinstance(msg.get("keep"), list) else []
                self.store["member_keep"] = [str(k) for k in keep[:50]]
            return

        if cmd in ("close_picker", "confirm_picker"):
            self.store["member_query"] = ""
            self.store["member_keep"] = []

        if cmd == "close_modal":
            self.active_modal = None
            self.ircs.close_form()
            return

        if connections.handle(self, msg):
            return

        if cmd == "connect_campfire":
            ok, err = self.campfire.connect(
                url=msg.get("url", ""),
                email=msg.get("email", ""),
                password=msg.get("password", ""),
                cookie=msg.get("cookie") or None,
                save_session=msg.get("save_session", True),
                allow_saved_session=False,
            )
            if ok:
                self.clear_pending_replies()
                self.plugins.leave(self)
                self.active_backend = "campfire"
                self.sidebar_mode = "workspace"
                self.active_modal = None
                self.set_toast(f"Connected to ONCE Campfire ({self.campfire._server_name()})")
            else:
                self.set_toast(f"Campfire: {err}", "muted")
            return

        if cmd == "disconnect_campfire":
            forget = bool(msg.get("forget"))
            self.campfire.disconnect(clear_saved=forget)
            if self.active_backend == "campfire":
                connections.fall_back(self)
            if not (self.ircs.nets or msg.get("resume_demo", True)):
                self.demo_store["demo_mode"] = False
            self.set_toast("Disconnected from ONCE Campfire", "muted")
            return

        if cmd == "connect_irc":
            self.connect_irc(msg)
            return

        if cmd == "switch_backend":
            target = msg.get("backend")
            if target == "campfire":
                self.plugins.leave(self)
                if self.campfire.connected:
                    self.active_backend = "campfire"
                    connections.mark_shown_read(self)
                    self.set_toast(f"Switched to ONCE Campfire ({self.campfire._server_name()})")
                elif self.campfire.status_dict().get("has_saved_session"):
                    ok, err = self.campfire.reconnect_saved()
                    if ok:
                        self.active_backend = "campfire"
                        self.set_toast(f"Reconnected to ONCE Campfire ({self.campfire._server_name()})")
                    else:
                        self.set_toast(f"Reconnect failed: {err}", "muted")
                return

        if cmd == "set_demo_mode" and msg.get("enabled"):
            self.plugins.leave(self)
            self.active_backend = "demo"
            self.sidebar_mode = "workspace"

        if cmd == "create_channel" and self.active_backend in ("campfire", "irc"):
            self.active_modal = None

        if self.active_backend == "campfire":
            self.campfire.handle_command(msg, self)
        elif self.active_backend == "irc":
            self.irc.handle_command(msg, self)
        elif self.plugins.known(self.active_backend) is not None:
            if cmd == "create_channel":
                self.active_modal = None
            self.plugins.known(self.active_backend).handle_command(msg, self)
        else:
            handle(self.demo_store, msg, self)

    def receive(self, line):
        try:
            value = json.loads(line.decode("utf-8"))
            encode(value).encode("utf-8")
        except ValueError:
            return
        msg = value.get("message") if isinstance(value, dict) else None
        if isinstance(msg, dict):
            try:
                self.handle_message(msg, str(value.get("from") or ""))
            except Exception as exc:  # one bad command must never close every connection
                print(f"chorus: {msg.get('cmd')!r} failed: {type(exc).__name__}: {exc}", file=sys.stderr)
                self.set_toast("Chorus could not do that", "muted")

    def snapshot(self):
        snap = out(
            self.store,
            self.typing_phase,
            campfire_status=self.campfire.status_dict(),
            backends=self.plugins.statuses(),
            outbox=self.plugins.outbox(),
        )
        snap["modal"] = self.active_modal
        form = self.ircs.form_backend()
        if form is self.ircs.blank:
            form.saved = self.ircs.form_defaults()
        snap["irc"] = self.irc.status_dict()
        snap["irc_form"] = form.status_dict()
        if self.active_backend == "irc":
            self.irc.snapshot_extras(snap)
        inbox = build_inbox(self)
        snap["inbox"] = inbox["rows"]
        snap["rail"] = build_rail(self, inbox)
        snap["sidebar_mode"] = self.sidebar_mode
        return snap


def main():
    rt = Runtime()
    rt.load()
    last = ""
    buf = b""
    stdin = sys.stdin.fileno()
    try:
        while True:
            rt.step()
            line = encode(rt.snapshot())
            if line != last:
                try:
                    sys.stdout.buffer.write(line.encode("utf-8") + b"\n")
                    sys.stdout.buffer.flush()
                except BrokenPipeError:
                    sys.exit(0)
                last = line
            wait = (
                0.25
                if (
                    rt.pending_replies
                    or rt.has_typing()
                    or rt.campfire.has_pending_work()
                    or rt.ircs.has_pending_work()
                    or rt.plugins.pending()
                )
                else (1.0 if rt.has_active_timer() else 30.0)
            )
            ready, _, _ = select.select([stdin, rt.wake_r], [], [], wait)
            if rt.wake_r in ready:
                rt.drain_wake()
            if stdin in ready:
                try:
                    got = os.read(stdin, 65536)
                except OSError:
                    got = b""
                if not got:
                    sys.exit(0)
                buf += got
                while b"\n" in buf:
                    raw, buf = buf.split(b"\n", 1)
                    rt.receive(raw)
    finally:
        rt.close()


if __name__ == "__main__":
    main()
