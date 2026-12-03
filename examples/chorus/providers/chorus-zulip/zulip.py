#!/usr/bin/env python3
"""Chorus's Zulip backend: the `chorus-zulip` provider, speaking Chorus's
backend protocol (../../BACKENDS.md) to any Zulip server over its REST API
and a long-polled event queue. Standard library only.

Streams show as channels, each topic as a thread (general chat stays in the
channel), and direct messages as DMs. The server, email and API key are
kept in ~/.local/share/moonframe/chorus/zulip/account.json (mode 0600);
the password is only used to fetch the API key.
"""

import json
import os
import re
import sys
import threading
import time

import zulip_map as zm
from zulip_api import Zulip, ZulipError, normalize_server

RELAY = "backends"
# The most messages kept per room, and the most members in one publish.
CACHED = 150
MEMBER_BATCH = 1000
_data = os.environ.get("XDG_DATA_HOME", "")
_profile = re.sub(r"[^A-Za-z0-9_-]", "-", os.environ.get("MOONFRAME_PROFILE", "chorus"))
DATA = (_data if _data.startswith("/") else os.path.expanduser("~/.local/share")) + f"/moonframe/{_profile}/zulip"

HELLO = {
    "protocol": 1,
    "id": "zulip",
    "title": "Zulip",
    "icon": "messages-square",
    "color": "#6492fe",
    "description": "Any Zulip server or Zulip Cloud: streams, topics as threads, DMs.",
    "fields": [
        {"id": "server", "label": "Server", "placeholder": "chat.zulip.org or https://zulip.example.com"},
        {"id": "email", "label": "Email", "placeholder": "you@example.com"},
        {"id": "password", "label": "Password", "placeholder": "Or leave empty and give an API key", "secret": True,
         "optional": True},
        {"id": "api_key", "label": "API key (optional)", "placeholder": "Zulip: Personal settings › Account & privacy",
         "secret": True, "optional": True},
    ],
    "note": "Chorus keeps the server, email and API key on this machine (mode 0600); the password is only used to "
            "fetch the API key. Signing out forgets the key here; revoke it in Zulip to end it everywhere.",
    "actions": [],
    "capabilities": {"threads": True, "create_channel": True, "voice": False, "polls": False, "pins": False,
                     "bookmarks": False, "live_ws": True},
}


class Out:
    def __init__(self):
        self.lock = threading.Lock()

    def __call__(self, ev, **fields):
        fields["ev"] = ev
        line = json.dumps(fields, ensure_ascii=False)
        with self.lock:
            sys.stdout.write(line + "\n")
            sys.stdout.flush()


class Backend:
    def __init__(self, data_dir, say):
        self.data_dir = data_dir
        self.say = say
        self.lock = threading.RLock()
        self.client = None
        self.generation = 0
        self._reset()

    def _reset(self):
        self.self_id = 0
        self.me = {}
        self.users = {}
        self.subs = []
        self.unsub = []
        self.dms = []
        self.unread = {}
        self.cache = {}
        self.active = None
        self.flat_topics = ("",)
        self.send_topic = ""
        self.typing = {}
        self._to_read = []
        # Rooms whose history is loading: for each load, what the queue
        # changes meanwhile.
        self._fetching = {}

    # ----- the account -------------------------------------------------

    @property
    def account_file(self):
        return os.path.join(self.data_dir, "account.json")

    def saved(self):
        return os.path.exists(self.account_file)

    def hello(self):
        self.say("hello", **dict(HELLO, has_saved_session=self.saved()))
        if self.client is not None:
            self.status("live")
        else:
            self.status("logged_out")

    def status(self, state, error=None):
        who = self.me.get("delivery_email") or self.me.get("email") or ""
        self.say("status", state=state, error=error, has_saved_session=self.saved(),
                 user_id=str(self.self_id) if self.self_id else "", account=who, server=self.client.server if self.client else "",
                 detail=f"Topics show as threads · {len(self.subs)} streams" if self.client else None)

    def login(self, fields):
        server = normalize_server(fields.get("server"))
        email = (fields.get("email") or "").strip()
        password = fields.get("password") or ""
        api_key = (fields.get("api_key") or "").strip()
        if not server or not email or not (password or api_key):
            self.status("error", "server, email and a password or API key are all needed")
            return
        self.status("connecting")
        try:
            client = Zulip(server)
            if not api_key:
                fetched = client.fetch_api_key(email, password)
                api_key, email = fetched["api_key"], fetched.get("email") or email
            client = Zulip(server, email, api_key)
            self._connect(client)
        except ZulipError as exc:
            self.status("error", f"sign-in refused: {exc}")
            return
        os.makedirs(self.data_dir, mode=0o700, exist_ok=True)
        tmp = self.account_file + ".tmp"
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            json.dump({"server": server, "email": email, "api_key": api_key}, fh)
        os.replace(tmp, self.account_file)
        self.status("live")

    def restore(self):
        if self.client is not None:
            self.status("live")
            return
        try:
            with open(self.account_file, encoding="utf-8") as fh:
                saved = json.load(fh)
        except (OSError, ValueError):
            self.status("logged_out")
            return
        self.status("connecting")
        try:
            self._connect(Zulip(saved["server"], saved["email"], saved["api_key"]))
        except ZulipError as exc:
            self.status("error", str(exc))
            return
        self.status("live")

    def logout(self, forget):
        with self.lock:
            self.generation += 1
            self.client = None
            self._reset()
        if forget and self.saved():
            os.remove(self.account_file)
        self.status("logged_out")

    # ----- the event queue --------------------------------------------

    def _connect(self, client, expected=None):
        """Registers an event queue for `client` and makes it the account.
        `expected` is the generation of a poller replacing its expired queue:
        when the account changed meanwhile (signed out, or another signed
        in), it gives up instead of bringing the old account back. A
        replacement queue reopens the room that was open."""
        state = client.register()
        me = client.me()
        with self.lock:
            if expected is not None and expected != self.generation:
                return
            reopen = self.active if expected is not None else None
            self.generation += 1
            generation = self.generation
            self._reset()
            self.client = client
            self.self_id = int(me["user_id"])
            self.me = me
            self._absorb_register(state)
            people = [{"id": uid, "name": u.get("full_name", "")} for uid, u in self.users.items()]
        # A publish holds at most 10,000 values: name everyone in batches.
        for start in range(0, len(people), MEMBER_BATCH):
            self.say("members", members=people[start:start + MEMBER_BATCH])
        self.emit_rooms()
        threading.Thread(target=self._poll, args=(generation, state["queue_id"], state["last_event_id"]),
                         daemon=True).start()
        if reopen:
            try:
                self.open(reopen)
            except ZulipError as exc:
                self.say("notice", text=f"Zulip: {exc}", tone="danger")

    def _absorb_register(self, state):
        people = state.get("realm_users", []) + state.get("cross_realm_bots", [])
        self.users = {str(u["user_id"]): u for u in people}
        self.subs = state.get("subscriptions", [])
        self.unsub = state.get("unsubscribed", []) + state.get("never_subscribed", [])
        self.dms = [zm.dm_room(c.get("user_ids", []), self.self_id)
                    for c in sorted(state.get("recent_private_conversations", []),
                                    key=lambda c: -c.get("max_message_id", 0))]
        self.unread = zm.unread_counts(state.get("unread_msgs"), self.self_id)
        # Zulip 10 (feature level 334) has topic-less "general chat".
        level = int(state.get("zulip_feature_level") or 0)
        shown = state.get("realm_empty_topic_display_name") or "general chat"
        self.flat_topics = ("", shown) if level >= 334 else ("", "chat")
        self.send_topic = "" if level >= 334 else "chat"

    def _poll(self, generation, queue_id, last_event_id):
        pause = 1
        failing = False
        while True:
            with self.lock:
                if generation != self.generation:
                    return
                client = self.client
            try:
                events = client.events(queue_id, last_event_id)["events"]
                pause = 1
                if failing and generation == self.generation:
                    failing = False
                    self.status("live")
            except ZulipError as exc:
                if exc.code == "BAD_EVENT_QUEUE_ID":
                    # The server dropped the queue (idle too long): register
                    # a new one, unless the account changed meanwhile.
                    if generation != self.generation:
                        return
                    try:
                        self._connect(client, expected=generation)
                    except ZulipError:
                        time.sleep(pause)
                        pause = min(pause * 2, 30)
                        continue
                    return
                if generation == self.generation:
                    failing = True
                    self.status("error", str(exc))
                time.sleep(pause)
                pause = min(pause * 2, 30)
                continue
            for event in events:
                last_event_id = max(last_event_id, event.get("id", last_event_id))
                with self.lock:
                    if generation != self.generation:
                        return
                    try:
                        self._event(event)
                    except (KeyError, TypeError, ValueError) as exc:
                        print(f"chorus-zulip: skipped an event: {exc!r}", file=sys.stderr)
            with self.lock:
                to_read, self._to_read = self._to_read, []
            if to_read:
                try:
                    client.mark_read(to_read)
                except ZulipError as exc:
                    print(f"chorus-zulip: could not mark read: {exc}", file=sys.stderr)

    def _event(self, e):
        kind = e.get("type")
        if kind == "message":
            m = e["message"]
            rid = zm.room_of(m, self.self_id)
            if rid.startswith("d:") and rid not in self.dms:
                self.dms.insert(0, rid)
            if rid in self.cache:
                self._cache_message(rid, m)
                self.emit_timeline(rid)
            self._touch(rid, m["id"])
            if rid == self.active:
                # Arriving in the room on show: read, here and on the server.
                self._to_read.append(m["id"])
            elif int(m.get("sender_id", 0)) != self.self_id:
                self.unread[rid] = self.unread.get(rid, 0) + 1
            self.emit_rooms()
        elif kind == "reaction":
            m = self._find(e.get("message_id"))
            if m is not None:
                entry = {k: e.get(k) for k in ("emoji_name", "emoji_code", "reaction_type", "user_id")}
                self._set_reaction(m, entry, e.get("op") == "add")
                self.emit_timeline(zm.room_of(m, self.self_id))
                self._touch(zm.room_of(m, self.self_id), m["id"])
        elif kind == "update_message":
            for mid in e.get("message_ids") or [e.get("message_id")]:
                m = self._find(mid)
                if m is None:
                    continue
                if "content" in e and mid == e.get("message_id"):
                    m["content"] = e["content"]
                    m["last_edit_timestamp"] = e.get("edit_timestamp") or time.time()
                if "subject" in e:
                    m["subject"] = e["subject"]
                self.emit_timeline(zm.room_of(m, self.self_id))
                self._touch(zm.room_of(m, self.self_id), m["id"])
        elif kind == "delete_message":
            for mid in e.get("message_ids") or [e.get("message_id")]:
                for loads in self._fetching.values():
                    for during in loads:
                        during["deleted"].add(mid)
                for rid, msgs in self.cache.items():
                    if msgs.pop(mid, None) is not None:
                        self.emit_timeline(rid)
        elif kind == "typing":
            sender = str((e.get("sender") or {}).get("user_id", ""))
            if e.get("message_type") == "stream":
                rid = zm.stream_room(e["stream_id"])
            else:
                rid = zm.dm_room([r["user_id"] for r in e.get("recipients", [])], self.self_id)
            names = self.typing.setdefault(rid, [])
            if e.get("op") == "start" and sender not in names and sender != str(self.self_id):
                names.append(sender)
            elif e.get("op") == "stop" and sender in names:
                names.remove(sender)
            self.say("typing", room_id=rid, user_ids=list(names))
        elif kind in ("subscription", "stream"):
            self._refresh_streams()
        elif kind == "realm_user" and e.get("op") in ("add", "update"):
            person = e.get("person") or {}
            uid = str(person.get("user_id", ""))
            if uid:
                self.users.setdefault(uid, {}).update(person)
                name = self.users[uid].get("full_name", "")
                self.say("members", members=[{"id": uid, "name": name}])

    def _refresh_streams(self):
        state = self.client.call("GET", "users/me/subscriptions", {"include_subscribers": True})
        self.subs = state.get("subscriptions", [])
        joined = {s["stream_id"] for s in self.subs}
        everything = self.client.call("GET", "streams").get("streams", [])
        self.unsub = [s for s in everything if s["stream_id"] not in joined]
        self.emit_rooms()

    @staticmethod
    def _set_reaction(m, entry, add):
        """Adds or takes back one reaction; doing it twice changes nothing,
        so the server's event after a local change is harmless."""
        same = lambda r: str(r.get("user_id")) == str(entry["user_id"]) and r.get("emoji_code") == entry["emoji_code"]
        reactions = [r for r in m.get("reactions") or [] if not same(r)]
        if add:
            reactions.append(entry)
        m["reactions"] = reactions

    def _cache_message(self, rid, m):
        """Keeps the newest CACHED messages of a room, so a busy one stays
        within what a publish may carry and memory stays bounded."""
        msgs = self.cache.setdefault(rid, {})
        msgs[m["id"]] = m
        for old in sorted(msgs)[:-CACHED]:
            del msgs[old]

    def _touch(self, rid, mid):
        """Notes a change to a message of a room whose history is loading."""
        for during in self._fetching.get(rid, []):
            during["touched"].add(mid)

    def _forget_load(self, rid, during):
        # By identity: two loads' records are equal while both are empty.
        loads = [d for d in self._fetching.get(rid, []) if d is not during]
        if loads:
            self._fetching[rid] = loads
        else:
            self._fetching.pop(rid, None)

    def _find(self, message_id):
        for msgs in self.cache.values():
            if message_id in msgs:
                return msgs[message_id]
        return None

    # ----- publishing --------------------------------------------------

    def emit_rooms(self):
        self.say("rooms", rooms=zm.rooms(self.subs, self.unsub, self.dms, self.unread, self.self_id, self.users))

    def emit_timeline(self, rid):
        msgs = list(self.cache.get(rid, {}).values())
        shown = zm.bounded(zm.timeline(msgs, self.self_id, self.flat_topics))
        self.say("timeline", room_id=rid, messages=shown, more=False)

    # ----- commands ----------------------------------------------------

    def _client(self):
        if self.client is None:
            raise ZulipError("not signed in to Zulip")
        return self.client

    def open(self, rid):
        parsed = zm.parse_room(rid)
        if parsed is None:
            raise ZulipError(f"no room {rid}")
        kind, target = parsed
        narrow = [{"operator": "stream", "operand": target}] if kind == "stream" else [{"operator": "dm", "operand": target}]
        with self.lock:
            # Cache the room before fetching, so what arrives meanwhile is
            # kept, and note what the queue changes during the fetch.
            self.active = rid
            self.cache.setdefault(rid, {})
            # This load's own record: a second load of the room at once (a
            # queue recovery) keeps its own.
            during = {"touched": set(), "deleted": set()}
            self._fetching.setdefault(rid, []).append(during)
        try:
            messages = self._client().messages(narrow)
        except BaseException:
            with self.lock:
                self._forget_load(rid, during)
            raise
        with self.lock:
            # Dropped under the same lock that merges, so no change slips by.
            self._forget_load(rid, during)
            # The server's history, with only what changed during the fetch
            # (new messages, edits, reactions, deletions) taken over it.
            current = self.cache.get(rid, {})
            fetched = {m["id"]: m for m in messages}
            for mid in during["touched"]:
                if mid in current:
                    fetched[mid] = current[mid]
            for mid in during["deleted"]:
                fetched.pop(mid, None)
            self.cache[rid] = {}
            for m in sorted(fetched.values(), key=lambda m: m["id"]):
                self._cache_message(rid, m)
            self.unread[rid] = 0
            self.emit_timeline(rid)
            self.emit_rooms()
        unread = [m["id"] for m in messages if "read" not in (m.get("flags") or [])]
        self._client().mark_read(unread)

    def _topic_of(self, rid, message_id):
        m = self.cache.get(rid, {}).get(int(message_id))
        return m.get("subject", "") if m else None

    def send(self, rid, text, thread_root=None):
        kind, target = zm.parse_room(rid) or (None, None)
        if kind == "stream":
            topic = self._topic_of(rid, thread_root) if thread_root else None
            self._client().send_stream(target, self.send_topic if topic is None else topic, text)
        elif kind == "dm":
            self._client().send_direct(target, text)
        else:
            raise ZulipError(f"no room {rid}")

    def edit(self, rid, message_id, text):
        topic = self._topic_of(rid, message_id) or ""
        self._client().edit(message_id, zm.untitled(text, topic))

    def react(self, rid, message_id, emoji):
        m = self.cache.get(rid, {}).get(int(message_id))
        name, code = zm.emoji_request(emoji)
        mine = m is not None and any(
            str(r.get("user_id")) == str(self.self_id) and zm.emoji_of(r) == emoji for r in m.get("reactions") or [])
        self._client().react(message_id, name, code, add=not mine)
        if m is not None:
            # Show it now: a second click before the server's event arrives
            # must take it back, not add it again.
            entry = {"emoji_name": name, "emoji_code": code, "reaction_type": "unicode_emoji", "user_id": self.self_id}
            with self.lock:
                self._set_reaction(m, entry, not mine)
                self.emit_timeline(rid)

    def create_room(self, name, private):
        self._client().subscribe(name, private)
        with self.lock:
            self._refresh_streams()
            created = next((s for s in self.subs if s.get("name") == name), None)
        if created:
            self.say("opened", room_id=zm.stream_room(created["stream_id"]))
        self.say("notice", text=f"Created #{name}", tone="accent")

    def create_dm(self, user_ids, request=None):
        rid = zm.dm_room([int(u) for u in user_ids], self.self_id)
        with self.lock:
            if rid not in self.dms:
                self.dms.insert(0, rid)
            self.emit_rooms()
        self.say("opened", room_id=rid, request=request)

    def join(self, rid):
        kind, target = zm.parse_room(rid) or (None, None)
        stream = next((s for s in self.unsub if s["stream_id"] == target), None)
        if kind != "stream" or stream is None:
            raise ZulipError("that stream can't be joined")
        self._client().subscribe(stream["name"], bool(stream.get("invite_only")))
        with self.lock:
            self._refresh_streams()
        self.say("opened", room_id=rid)

    def leave(self, rid):
        kind, target = zm.parse_room(rid) or (None, None)
        stream = next((s for s in self.subs if s["stream_id"] == target), None)
        if kind == "stream" and stream is not None:
            self._client().unsubscribe(stream["name"])
            with self.lock:
                self._refresh_streams()

    def handle(self, cmd):
        op = cmd.get("op")
        rid = cmd.get("room_id")
        if op == "hello":
            self.hello()
        elif op == "login":
            self.login(cmd.get("fields") or {})
        elif op == "restore":
            self.restore()
        elif op == "logout":
            self.logout(bool(cmd.get("forget")))
        elif op == "open":
            self.open(rid)
        elif op == "send":
            self.send(rid, cmd.get("text", ""), cmd.get("thread_root"))
        elif op == "edit":
            self.edit(rid, cmd["event_id"], cmd.get("text", ""))
        elif op == "redact":
            self._client().delete(cmd["event_id"])
        elif op == "react":
            self.react(rid, cmd["event_id"], cmd.get("key", ""))
        elif op == "typing":
            kind, target = zm.parse_room(rid) or (None, None)
            if kind == "stream":
                self._client().typing(target, self.send_topic, bool(cmd.get("typing")))
        elif op == "create_room":
            self.create_room(cmd.get("name", ""), bool(cmd.get("private")))
        elif op == "create_dm":
            self.create_dm(cmd.get("user_ids") or [], cmd.get("request"))
        elif op == "join":
            self.join(rid)
        elif op == "leave":
            self.leave(rid)
        elif op == "set_topic":
            kind, target = zm.parse_room(rid) or (None, None)
            if kind == "stream":
                self._client().set_description(target, cmd.get("topic", ""))
        elif op != "older":
            raise ZulipError(f"Zulip has no command {op}")


def command_of(line):
    """The command in a line Moonframe passes on, only from the relay mod."""
    try:
        value = json.loads(line)
    except ValueError:
        return None
    if not isinstance(value, dict) or value.get("from") != RELAY:
        return None
    message = value.get("message")
    return message if isinstance(message, dict) and message.get("op") else None


def main():
    say = Out()
    backend = Backend(DATA, say)
    backend.hello()
    for line in sys.stdin:
        cmd = command_of(line)
        if cmd is None:
            continue
        try:
            backend.handle(cmd)
        except (ZulipError, KeyError, ValueError, TypeError) as exc:
            say("notice", text=f"Zulip: {exc}", tone="danger")


if __name__ == "__main__":
    main()
