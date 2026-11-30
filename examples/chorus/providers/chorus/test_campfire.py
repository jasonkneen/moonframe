#!/usr/bin/env python3
"""Unit and mock-server integration tests for Chorus's ONCE Campfire adapter."""

import base64
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
import re
import struct
import sys
import tempfile
import threading
import time
import unittest
from urllib.parse import parse_qs, urlparse

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from campfire_parse import (
    html_to_markdown,
    parse_messages,
    parse_meta,
    parse_room_page,
    parse_sidebar,
    parse_turbo_streams,
)
from chorus import Runtime


_WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


def _ws_send_text(sock, text):
    payload = text.encode("utf-8")
    n = len(payload)
    if n < 126:
        header = bytes([0x81, n])
    elif n < 65536:
        header = bytes([0x81, 126]) + struct.pack("!H", n)
    else:
        header = bytes([0x81, 127]) + struct.pack("!Q", n)
    sock.sendall(header + payload)


def _ws_recv_text(sock):
    def read_exact(n):
        buf = bytearray()
        while len(buf) < n:
            chunk = sock.recv(n - len(buf))
            if not chunk:
                return None
            buf.extend(chunk)
        return bytes(buf)

    head = read_exact(2)
    if not head:
        return None
    opcode = head[0] & 0x0F
    masked = bool(head[1] & 0x80)
    length = head[1] & 0x7F
    if length == 126:
        length = struct.unpack("!H", read_exact(2))[0]
    elif length == 127:
        length = struct.unpack("!Q", read_exact(8))[0]
    mask = read_exact(4) if masked else None
    payload = read_exact(length) if length else b""
    if payload is None:
        return None
    if mask:
        payload = bytes(b ^ mask[i & 3] for i, b in enumerate(payload))
    if opcode == 0x8:
        return None
    if opcode == 0x9:
        sock.sendall(bytes([0x8A, len(payload)]) + payload)
        return _ws_recv_text(sock)
    return payload.decode("utf-8", errors="replace")


class MockCampfireState:
    """In-memory mock of a stock `basecamp/once-campfire` Rails server."""

    def __init__(self):
        self.lock = threading.Lock()
        self.valid_cookie = "signed-session-abc123"
        self.users = [
            {"id": 1, "name": "Fabien Penso", "email": "fabien@example.com", "password": "secret"},
            {"id": 2, "name": "Maya Lin", "email": "maya@example.com", "password": "secret"},
            {"id": 3, "name": "Kenji Sato", "email": "kenji@example.com", "password": "secret"},
        ]
        self.rooms = {
            1: {"id": 1, "name": "All Talk", "type": "opens", "unread": False, "involvement": "mentions"},
            2: {"id": 2, "name": "Core Eng", "type": "closeds", "unread": True, "involvement": "everything"},
            3: {"id": 3, "name": "Maya", "type": "directs", "unread": False, "involvement": "everything"},
        }
        self.messages = {
            1: [
                {
                    "id": 101,
                    "room_id": 1,
                    "user_id": 2,
                    "author": "Maya Lin",
                    "body": "<p>Welcome to <strong>Campfire</strong>! Check <code>/cable</code>.</p>",
                    "ts_ms": 1732900000000,
                    "updated_ms": 1732900000000,
                    "boosts": [{"id": 501, "booster_id": 3, "content": "🔥"}],
                }
            ],
            2: [
                {
                    "id": 201,
                    "room_id": 2,
                    "user_id": 3,
                    "author": "Kenji Sato",
                    "body": "<p>Shipping the release build today.</p>",
                    "ts_ms": 1732900100000,
                    "updated_ms": 1732900100000,
                    "boosts": [],
                }
            ],
            3: [],
        }
        self.next_room_id = 10
        self.next_msg_id = 300
        self.next_boost_id = 600
        self.ws_clients = []

    def render_boost(self, mid, b):
        return (
            f'<div id="boost_{b["id"]}" class="boost boost-item" '
            f'data-boost-delete-booster-id-value="{b["booster_id"]}">'
            f'<span data-boost-delete-target="content">{b["content"]}</span>'
            f"</div>"
        )

    def render_message(self, m):
        room = self.rooms[m["room_id"]]
        boosts_html = "".join(self.render_boost(m["id"], b) for b in m["boosts"])
        return (
            f'<div id="message_{m["id"]}" class="message" '
            f'data-user-id="{m["user_id"]}" data-message-id="{m["id"]}" '
            f'data-client-message-id="{m.get("client_message_id", "")}" '
            f'data-message-timestamp="{m["ts_ms"]}" data-message-updated-at="{m["updated_ms"]}">'
            f'<strong data-reply-target="author">{m["author"]}</strong>'
            f'<span class="message__room"><a href="/rooms/{m["room_id"]}/@{m["id"]}">{room["name"]}</a></span>'
            f'<div id="presentation_message_{m["id"]}">{m["body"]}</div>'
            f'<div id="boosts_message_{m["id"]}">{boosts_html}</div>'
            f"</div>"
        )

    def render_room_page(self, rid):
        room = self.rooms[rid]
        msgs_html = "".join(self.render_message(m) for m in self.messages.get(rid, []))
        return (
            f"<!DOCTYPE html><html><head>"
            f"<title>{room['name']}</title>"
            f'<meta name="current-user-id" content="1">'
            f'<meta name="current-user-name" content="Fabien Penso">'
            f'<meta name="current-room-id" content="{rid}">'
            f'<meta name="action-cable-url" content="/cable">'
            f"</head><body>"
            f'<h1 class="room__contents">{room["name"]}</h1>'
            f'<a href="/rooms/{room["type"]}/{rid}/edit">Settings</a>'
            f'<div data-involvement="{room["involvement"]}"></div>'
            f'<div id="room_{rid}_messages">{msgs_html}</div>'
            f'<turbo-cable-stream-source channel="RoomMessagesChannel" signed-stream-name="signed-room-{rid}"></turbo-cable-stream-source>'
            f"</body></html>"
        )

    def render_sidebar(self):
        shared = []
        direct = []
        for r in self.rooms.values():
            cls_unread = " unread" if r["unread"] else ""
            if r["type"] == "directs":
                direct.append(
                    f'<a id="list_room_{r["id"]}" href="/rooms/{r["id"]}" class="direct{cls_unread}">'
                    f'<span class="direct__author"><span class="for-screen-reader">Ping with</span> {r["name"]}</span></a>'
                )
            else:
                shared.append(
                    f'<a id="list_room_{r["id"]}" href="/rooms/{r["id"]}" '
                    f'class="room btn{cls_unread}" data-sorted-list-name="{r["name"]}">'
                    f"<span>{r['name']}</span></a>"
                )
        return (
            '<turbo-frame id="user_sidebar">'
            '<turbo-cable-stream-source channel="Turbo::StreamsChannel" signed-stream-name="signed-rooms"></turbo-cable-stream-source>'
            f'<div id="direct_rooms">{"".join(direct)}</div>'
            f'<div id="shared_rooms">{"".join(shared)}</div>'
            "</turbo-frame>"
        )

    def broadcast_cable(self, identifier, message):
        ident_str = json.dumps(identifier, sort_keys=True, separators=(",", ":"))
        frame = json.dumps({"identifier": ident_str, "message": message}, separators=(",", ":"))
        with self.lock:
            clients = list(self.ws_clients)
        for sock, subs in clients:
            if ident_str in subs:
                try:
                    _ws_send_text(sock, frame)
                except OSError:
                    pass


def _make_handler(state):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, fmt, *args):
            pass

        def _check_browser_ua(self):
            ua = self.headers.get("User-Agent", "")
            if "Chrome/" not in ua and "Safari/" not in ua and "Firefox/" not in ua:
                self.send_response(406)
                self.end_headers()
                self.wfile.write(b"Incompatible browser")
                return False
            return True

        def _is_authed(self):
            cookie = self.headers.get("Cookie", "")
            return f"session_token={state.valid_cookie}" in cookie

        def _check_origin(self):
            if not self.headers.get("Origin"):
                self.send_response(422)
                self.end_headers()
                return False
            return True

        def _read_form(self):
            length = int(self.headers.get("Content-Length", "0") or 0)
            raw = self.rfile.read(length).decode("utf-8") if length else ""
            return parse_qs(raw)

        def _send(self, code, body="", ctype="text/html; charset=utf-8", headers=None):
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            for k, v in (headers or {}).items():
                self.send_header(k, v)
            data = body.encode("utf-8") if isinstance(body, str) else body
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            if data:
                self.wfile.write(data)

        def do_GET(self):
            if not self._check_browser_ua():
                return
            parsed = urlparse(self.path)
            path = parsed.path

            if path == "/cable":
                if not self._is_authed():
                    self._send(401, "Unauthorized")
                    return
                key = self.headers.get("Sec-WebSocket-Key", "")
                accept = base64.b64encode(hashlib.sha1((key + _WS_GUID).encode("ascii")).digest()).decode("ascii")
                self.send_response(101, "Switching Protocols")
                self.send_header("Upgrade", "websocket")
                self.send_header("Connection", "Upgrade")
                self.send_header("Sec-WebSocket-Accept", accept)
                self.send_header("Sec-WebSocket-Protocol", "actioncable-v1-json")
                self.end_headers()
                subs = set()
                entry = (self.connection, subs)
                with state.lock:
                    state.ws_clients.append(entry)
                try:
                    _ws_send_text(self.connection, json.dumps({"type": "welcome"}))
                    while True:
                        raw = _ws_recv_text(self.connection)
                        if raw is None:
                            break
                        cmd = json.loads(raw)
                        ident = cmd.get("identifier")
                        if cmd.get("command") == "subscribe" and ident:
                            subs.add(ident)
                            _ws_send_text(self.connection, json.dumps({"type": "confirm_subscription", "identifier": ident}))
                        elif cmd.get("command") == "unsubscribe" and ident:
                            subs.discard(ident)
                except OSError:
                    pass
                finally:
                    with state.lock:
                        if entry in state.ws_clients:
                            state.ws_clients.remove(entry)
                return

            if not self._is_authed():
                self._send(302, "", headers={"Location": "/session/new"})
                return

            if path == "/":
                self._send(302, "", headers={"Location": "/rooms/1"})
            elif path == "/users/me/sidebar":
                self._send(200, state.render_sidebar())
            elif path == "/autocompletable/users.json":
                payload = [
                    {"name": u["name"], "value": u["id"], "avatar_url": f"/users/{u['id']}/avatar", "sgid": f"sgid-{u['id']}"}
                    for u in state.users
                ]
                self._send(200, json.dumps(payload), ctype="application/json")
            elif path == "/searches":
                q = (parse_qs(parsed.query).get("q") or [""])[0].lower()
                hits = []
                for msgs in state.messages.values():
                    for m in msgs:
                        if q in m["body"].lower():
                            hits.append(state.render_message(m))
                self._send(200, f"<html><body><div id='messages'>{''.join(hits)}</div></body></html>")
            else:
                m = re.match(r"^/rooms/(\d+)$", path)
                if m and int(m.group(1)) in state.rooms:
                    self._send(200, state.render_room_page(int(m.group(1))))
                else:
                    self._send(404, "Not found")

        def do_POST(self):
            if not self._check_browser_ua() or not self._check_origin():
                return
            form = self._read_form()
            path = urlparse(self.path).path

            if path == "/session":
                email = (form.get("email_address") or [""])[0]
                pw = (form.get("password") or [""])[0]
                if email == "fabien@example.com" and pw == "secret":
                    self._send(
                        302,
                        "",
                        headers={
                            "Location": "/",
                            "Set-Cookie": f"session_token={state.valid_cookie}; Path=/; HttpOnly",
                        },
                    )
                else:
                    self._send(401, "Unauthorized")
                return

            if not self._is_authed():
                self._send(401, "Unauthorized")
                return

            m_msg = re.match(r"^/rooms/(\d+)/messages$", path)
            if m_msg:
                rid = int(m_msg.group(1))
                body = (form.get("message[body]") or [""])[0]
                cid = (form.get("message[client_message_id]") or [""])[0]
                with state.lock:
                    mid = state.next_msg_id
                    state.next_msg_id += 1
                    rec = {
                        "id": mid,
                        "room_id": rid,
                        "user_id": 1,
                        "author": "Fabien Penso",
                        "body": f"<p>{body}</p>",
                        "client_message_id": cid,
                        "ts_ms": int(time.time() * 1000),
                        "updated_ms": int(time.time() * 1000),
                        "boosts": [],
                    }
                    state.messages.setdefault(rid, []).append(rec)
                html = state.render_message(rec)
                turbo = f'<turbo-stream action="append" target="room_{rid}_messages"><template>{html}</template></turbo-stream>'
                self._send(200, turbo, ctype="text/vnd.turbo-stream.html")
                return

            m_boost = re.match(r"^/messages/(\d+)/boosts$", path)
            if m_boost:
                mid = int(m_boost.group(1))
                emoji = (form.get("boost[content]") or [""])[0]
                with state.lock:
                    bid = state.next_boost_id
                    state.next_boost_id += 1
                    b = {"id": bid, "booster_id": 1, "content": emoji}
                    for msgs in state.messages.values():
                        for rec in msgs:
                            if rec["id"] == mid:
                                rec["boosts"].append(b)
                self._send(200, state.render_boost(mid, b))
                return

            if path in ("/rooms/opens", "/rooms/closeds"):
                name = (form.get("room[name]") or ["New Room"])[0]
                rtype = "closeds" if path.endswith("closeds") else "opens"
                with state.lock:
                    rid = state.next_room_id
                    state.next_room_id += 1
                    state.rooms[rid] = {"id": rid, "name": name, "type": rtype, "unread": False, "involvement": "mentions"}
                    state.messages[rid] = []
                self._send(302, "", headers={"Location": f"/rooms/{rid}"})
                return

            if path == "/rooms/directs":
                uids = [int(x) for x in form.get("user_ids[]", [])]
                names = [u["name"].split()[0] for u in state.users if u["id"] in uids]
                with state.lock:
                    rid = state.next_room_id
                    state.next_room_id += 1
                    state.rooms[rid] = {"id": rid, "name": " + ".join(names) or "DM", "type": "directs", "unread": False, "involvement": "everything"}
                    state.messages[rid] = []
                self._send(302, "", headers={"Location": f"/rooms/{rid}"})
                return

            self._send(404, "Not found")

        def do_PATCH(self):
            if not self._check_browser_ua() or not self._check_origin() or not self._is_authed():
                return
            form = self._read_form()
            path = urlparse(self.path).path
            m = re.match(r"^/rooms/(\d+)/messages/(\d+)$", path)
            if m:
                rid, mid = int(m.group(1)), int(m.group(2))
                body = (form.get("message[body]") or [""])[0]
                with state.lock:
                    for rec in state.messages.get(rid, []):
                        if rec["id"] == mid:
                            rec["body"] = f"<p>{body}</p>"
                            rec["updated_ms"] = rec["ts_ms"] + 5000
                self._send(200, "ok")
                return
            m_inv = re.match(r"^/rooms/(\d+)/involvement$", path)
            if m_inv:
                rid = int(m_inv.group(1))
                inv = (form.get("involvement") or ["mentions"])[0]
                if rid in state.rooms:
                    state.rooms[rid]["involvement"] = inv
                self._send(200, "ok")
                return
            self._send(404, "Not found")

        def do_DELETE(self):
            if not self._check_browser_ua() or not self._check_origin() or not self._is_authed():
                return
            path = urlparse(self.path).path
            if path == "/session":
                self._send(302, "", headers={"Location": "/session/new"})
                return
            m = re.match(r"^/rooms/(\d+)/messages/(\d+)$", path)
            if m:
                rid, mid = int(m.group(1)), int(m.group(2))
                with state.lock:
                    state.messages[rid] = [r for r in state.messages.get(rid, []) if r["id"] != mid]
                self._send(200, "")
                return
            m_b = re.match(r"^/messages/(\d+)/boosts/(\d+)$", path)
            if m_b:
                mid, bid = int(m_b.group(1)), int(m_b.group(2))
                with state.lock:
                    for msgs in state.messages.values():
                        for rec in msgs:
                            if rec["id"] == mid:
                                rec["boosts"] = [b for b in rec["boosts"] if b["id"] != bid]
                self._send(200, "")
                return
            self._send(404, "Not found")

    return Handler


class TestCampfireParse(unittest.TestCase):
    def test_html_to_markdown(self):
        md, atts = html_to_markdown(
            '<p>Hello <strong>team</strong>, see <a href="https://example.com">docs</a> and <code>code()</code></p>'
            '<action-text-attachment filename="spec.pdf" content-type="application/pdf" url="/rails/active_storage/spec.pdf"></action-text-attachment>'
        )
        self.assertIn("**team**", md)
        self.assertIn("[docs](https://example.com)", md)
        self.assertIn("`code()`", md)
        self.assertEqual(len(atts), 1)
        self.assertEqual(atts[0]["name"], "spec.pdf")

    def test_parse_sidebar_and_streams(self):
        state = MockCampfireState()
        sb = parse_sidebar(state.render_sidebar())
        self.assertEqual([r["name"] for r in sb["shared"]], ["All Talk", "Core Eng"])
        self.assertFalse(sb["shared"][0]["unread"])
        self.assertTrue(sb["shared"][1]["unread"])
        self.assertEqual([r["name"] for r in sb["direct"]], ["Maya"])
        self.assertEqual(len(sb["streams"]), 1)

    def test_parse_room_messages_and_turbo_streams(self):
        state = MockCampfireState()
        page = parse_room_page(state.render_room_page(1))
        self.assertEqual(page["room_id"], "1")
        self.assertEqual(page["kind"], "public")
        self.assertEqual(page["signed_stream_name"], "signed-room-1")
        self.assertEqual(len(page["messages"]), 1)
        m0 = page["messages"][0]
        self.assertEqual(m0["author_name"], "Maya Lin")
        self.assertIn("**Campfire**", m0["body"])
        self.assertEqual(m0["boosts"][0]["content"], "🔥")

        frames = parse_turbo_streams(
            '<turbo-stream action="remove" target="message_101"><template></template></turbo-stream>'
        )
        self.assertEqual(frames[0]["action"], "remove")
        self.assertEqual(frames[0]["target"], "message_101")


class TestCampfireEndToEnd(unittest.TestCase):
    def setUp(self):
        self.tmpdir = tempfile.TemporaryDirectory()
        self.state = MockCampfireState()
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), _make_handler(self.state))
        self.port = self.server.server_address[1]
        self.base_url = f"http://127.0.0.1:{self.port}"
        self.server_thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.server_thread.start()
        self.rt = Runtime(
            state_file=os.path.join(self.tmpdir.name, "state.json"),
            campfire_file=os.path.join(self.tmpdir.name, "campfire.json"),
        )
        self.rt.load()

    def tearDown(self):
        self.rt.close()
        self.server.shutdown()
        self.server.server_close()
        self.tmpdir.cleanup()

    def _wait_for(self, predicate, timeout=3.0):
        deadline = time.time() + timeout
        while time.time() < deadline:
            self.rt.step()
            if predicate():
                return True
            time.sleep(0.03)
        return False

    def test_full_campfire_lifecycle_and_live_actioncable(self):
        # 1. Invalid password shows error and keeps Demo Mode
        self.rt.handle_message({
            "cmd": "connect_campfire",
            "url": self.base_url,
            "email": "fabien@example.com",
            "password": "wrong",
        })
        snap = self.rt.snapshot()
        self.assertEqual(snap["backend"], "demo")
        self.assertIn("Invalid", snap["campfire"]["error"])

        # 2. Valid login connects, populates rooms, DMs, members, messages, and saves 0600 cookie
        self.rt.handle_message({
            "cmd": "connect_campfire",
            "url": self.base_url,
            "email": "fabien@example.com",
            "password": "secret",
        })
        snap = self.rt.snapshot()
        self.assertEqual(snap["backend"], "campfire")
        self.assertTrue(snap["campfire"]["connected"])
        self.assertEqual(snap["self"]["id"], "1")
        self.assertEqual(snap["channel"]["name"], "All Talk")
        self.assertEqual(len(snap["channels"]), 2)
        self.assertEqual(len(snap["dms"]), 1)
        self.assertEqual(len(snap["messages"]), 1)
        self.assertFalse(snap["capabilities"]["threads"])
        self.assertTrue(snap["capabilities"]["create_channel"])

        mode = os.stat(self.rt.campfire_file).st_mode & 0o777
        self.assertEqual(mode, 0o600)
        with open(self.rt.campfire_file, encoding="utf-8") as fh:
            saved = json.load(fh)
        self.assertEqual(saved["session_token"], self.state.valid_cookie)
        self.assertNotIn("password", saved)

        # 3. Wait for live ActionCable WebSocket connection & subscriptions
        self.assertTrue(self._wait_for(lambda: self.rt.campfire.cable.connected and len(self.state.ws_clients) == 1))
        self.assertTrue(self._wait_for(lambda: len(self.state.ws_clients[0][1]) >= 4))

        # 4. Live incoming ActionCable message over RoomMessagesChannel
        live_msg = {
            "id": 999,
            "room_id": 1,
            "user_id": 2,
            "author": "Maya Lin",
            "body": "<p>Live from ActionCable!</p>",
            "ts_ms": int(time.time() * 1000),
            "updated_ms": int(time.time() * 1000),
            "boosts": [],
        }
        turbo_append = (
            f'<turbo-stream action="append" target="room_1_messages">'
            f"<template>{self.state.render_message(live_msg)}</template></turbo-stream>"
        )
        self.state.broadcast_cable(
            {"channel": "RoomMessagesChannel", "signed_stream_name": "signed-room-1"},
            turbo_append,
        )
        self.assertTrue(
            self._wait_for(lambda: any(m["id"] == "999" and "Live from ActionCable!" in m["body"] for m in self.rt.snapshot()["messages"]))
        )

        # 5. Live TypingNotificationsChannel + UnreadRoomsChannel
        self.state.broadcast_cable(
            {"channel": "TypingNotificationsChannel", "room_id": 1},
            {"action": "start", "user": {"id": 2, "name": "Maya Lin"}},
        )
        self.assertTrue(self._wait_for(lambda: "Maya Lin" in self.rt.snapshot()["typing"]))

        self.state.broadcast_cable(
            {"channel": "UnreadRoomsChannel"},
            json.dumps({"roomId": 3, "at": time.time()}),
        )
        self.assertTrue(
            self._wait_for(lambda: any(d["id"] == "3" and d["unread"] for d in self.rt.snapshot()["dms"]))
        )

        # 6. Send, edit, react (add + remove boost), and delete message
        self.rt.handle_message({"cmd": "send_message", "text": "Hello from Moonframe Chorus!"})
        sent = [m for m in self.rt.snapshot()["messages"] if "Hello from Moonframe Chorus!" in m["body"]]
        self.assertEqual(len(sent), 1)
        sent_id = sent[0]["id"]

        self.rt.handle_message({"cmd": "edit_message", "channel_id": "1", "message_id": sent_id, "text": "Edited message!"})
        edited = [m for m in self.rt.snapshot()["messages"] if m["id"] == sent_id][0]
        self.assertEqual(edited["body"], "Edited message!")
        self.assertTrue(edited["edited"])

        self.rt.handle_message({"cmd": "toggle_reaction", "channel_id": "1", "message_id": sent_id, "emoji": "🚀"})
        reacted = [m for m in self.rt.snapshot()["messages"] if m["id"] == sent_id][0]
        self.assertEqual(reacted["reactions"][0]["emoji"], "🚀")
        self.assertTrue(reacted["reactions"][0]["mine"])

        self.rt.handle_message({"cmd": "toggle_reaction", "channel_id": "1", "message_id": sent_id, "emoji": "🚀"})
        unreacted = [m for m in self.rt.snapshot()["messages"] if m["id"] == sent_id][0]
        self.assertEqual(unreacted["reactions"], [])

        self.rt.handle_message({"cmd": "delete_message", "channel_id": "1", "message_id": sent_id})
        self.assertFalse(any(m["id"] == sent_id for m in self.rt.snapshot()["messages"]))

        # 7. Server-side search (`GET /searches?q=...`)
        self.rt.handle_message({"cmd": "search_update", "query": "release"})
        search_snap = self.rt.snapshot()["search"]
        self.assertEqual(search_snap["total"], 1)
        self.assertIn("release build", search_snap["results"][0]["snippet"])

        # 8. Create private room and open DM
        self.rt.handle_message({"cmd": "create_channel", "name": "launch-war-room", "private": True})
        snap = self.rt.snapshot()
        self.assertEqual(snap["channel"]["name"], "launch-war-room")
        self.assertEqual(snap["channel"]["kind"], "private")

        self.rt.handle_message({"cmd": "confirm_picker", "member_ids": ["3"]})
        snap = self.rt.snapshot()
        self.assertTrue(snap["channel"]["is_dm"])
        self.assertEqual(snap["channel"]["name"], "Kenji")

        # 9. Switch to Demo Mode and reconnect using saved cookie (no password!)
        self.rt.handle_message({"cmd": "switch_backend", "backend": "demo"})
        self.assertEqual(self.rt.snapshot()["backend"], "demo")

        self.rt.campfire.disconnect(clear_saved=False)
        self.rt.handle_message({"cmd": "switch_backend", "backend": "campfire"})
        self.assertEqual(self.rt.snapshot()["backend"], "campfire")
        self.assertTrue(self.rt.snapshot()["campfire"]["connected"])


if __name__ == "__main__":
    unittest.main()
