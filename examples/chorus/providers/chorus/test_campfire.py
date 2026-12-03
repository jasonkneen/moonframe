#!/usr/bin/env python3
"""Unit and mock-server integration tests for Chorus's ONCE Campfire adapter."""

from http.server import ThreadingHTTPServer
import json
import os
import struct
import sys
import tempfile
import threading
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from campfire_parse import (
    html_to_markdown,
    parse_messages,
    parse_meta,
    parse_room_page,
    parse_sidebar,
    parse_turbo_streams,
)
from campfire_ws import ActionCableClient, WebSocketError, _RawWebSocket
from chorus import Runtime
from mock_campfire_server import MockCampfireState, make_handler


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
        # Campfire keys message DOM ids by client_message_id, not the numeric id.
        self.assertEqual(m0["id"], "101")
        self.assertEqual(m0["client_message_id"], MockCampfireState.message_key({"id": 101}))
        self.assertEqual(m0["author_name"], "Maya Lin")
        self.assertIn("**Campfire**", m0["body"])
        self.assertEqual(m0["boosts"][0]["content"], "🔥")

        frames = parse_turbo_streams(
            '<turbo-stream action="remove" target="message_101"><template></template></turbo-stream>'
        )
        self.assertEqual(frames[0]["action"], "remove")
        self.assertEqual(frames[0]["target"], "message_101")

    def test_html_to_markdown_preserves_code_block_indentation(self):
        html = (
            "<p>  Check   this   snippet:  </p>"
            "<pre><code>def fib(n):\n"
            "    if n &lt;= 1:\n"
            "        return n\n"
            "\n"
            "    return fib(n - 1) + fib(n - 2)\n"
            "</code></pre>"
            "<p>   All   done.   </p>"
        )
        md, _atts = html_to_markdown(html)
        self.assertIn("Check this snippet:", md)
        self.assertIn("All done.", md)
        self.assertIn(
            "```\ndef fib(n):\n    if n <= 1:\n        return n\n\n    return fib(n - 1) + fib(n - 2)\n```",
            md,
        )

    def test_parse_sidebar_ignores_void_img_elements_in_dm_links(self):
        html = (
            '<turbo-frame id="user_sidebar">'
            '<div id="direct_rooms">'
            '<a id="list_room_3" href="/rooms/3" class="direct">'
            '<img src="/users/2/avatar" alt="Maya">'
            '<span class="direct__author"><span class="for-screen-reader">Ping with</span> Maya</span></a>'
            '<a id="list_room_4" href="/rooms/4" class="direct unread">'
            '<img src="/users/3/avatar" alt="Kenji" />'
            '<span class="direct__author">Kenji</span></a>'
            "</div>"
            '<div id="shared_rooms">'
            '<a id="list_room_1" href="/rooms/1" class="room"><img src="/icon.png" alt=""><span>All Talk</span></a>'
            '<a id="list_room_2" href="/rooms/2" class="room"><span>Core Eng</span></a>'
            "</div>"
            "</turbo-frame>"
        )
        sb = parse_sidebar(html)
        self.assertEqual([(r["id"], r["name"]) for r in sb["direct"]], [("3", "Maya"), ("4", "Kenji")])
        self.assertTrue(sb["direct"][1]["unread"])
        self.assertEqual([(r["id"], r["name"]) for r in sb["shared"]], [("1", "All Talk"), ("2", "Core Eng")])


class _FakeSocket:
    def __init__(self, data):
        self._data = bytearray(data)
        self.recv_sizes = []

    def recv(self, n):
        self.recv_sizes.append(n)
        if not self._data:
            return b""
        out = bytes(self._data[:n])
        del self._data[:n]
        return out

    def sendall(self, _data):
        pass


class TestWebSocketLimits(unittest.TestCase):
    def test_rejects_oversized_64bit_frame_before_reading_body(self):
        # Single text frame claiming 1 << 60 bytes without sending body bytes.
        header = bytes([0x81, 127]) + struct.pack("!Q", 1 << 60)
        ws = _RawWebSocket("ws://127.0.0.1/cable", max_frame_bytes=1024, max_message_bytes=2048)
        fake = _FakeSocket(header)
        ws._sock = fake
        with self.assertRaises(WebSocketError):
            ws.recv_text()
        self.assertTrue(all(size <= 65536 for size in fake.recv_sizes))

    def test_rejects_fragmented_message_exceeding_message_limit(self):
        f1 = bytes([0x01, 10]) + (b"a" * 10)  # FIN=0, TEXT, 10 bytes
        f2 = bytes([0x80, 10]) + (b"b" * 10)  # FIN=1, CONT, 10 bytes
        ws = _RawWebSocket("ws://127.0.0.1/cable", max_frame_bytes=12, max_message_bytes=15)
        ws._sock = _FakeSocket(f1 + f2)
        with self.assertRaises(WebSocketError):
            ws.recv_text()

    def test_rejects_oversized_control_frame(self):
        header = bytes([0x89, 126]) + struct.pack("!H", 130) + (b"x" * 130)
        ws = _RawWebSocket("ws://127.0.0.1/cable", max_frame_bytes=1024, max_message_bytes=2048)
        ws._sock = _FakeSocket(header)
        with self.assertRaises(WebSocketError):
            ws.recv_text()

    def test_actioncable_event_queue_is_bounded(self):
        cable = ActionCableClient("ws://127.0.0.1/cable", "", "http://127.0.0.1", "UA", max_queued_events=3)
        for i in range(6):
            cable._push("message", {"channel": "Test"}, i)
        events = cable.drain_events()
        self.assertEqual(len(events), 4)  # 3 retained + 1 resync_needed marker
        self.assertEqual(events[-1][0], "resync_needed")


class TestCampfireEndToEnd(unittest.TestCase):
    def setUp(self):
        self.tmpdir = tempfile.TemporaryDirectory()
        self.state = MockCampfireState()
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), make_handler(self.state))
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
            f'<turbo-stream action="append" target="messages_rooms_open_1">'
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

        # A redirect to sign-in is not a saved edit: keep the text, say why.
        self.state.edit_signed_out = True
        self.rt.handle_message({"cmd": "edit_message", "channel_id": "1", "message_id": sent_id, "text": "Never saved"})
        kept = [m for m in self.rt.snapshot()["messages"] if m["id"] == sent_id][0]
        self.assertEqual(kept["body"], "Edited message!")
        self.assertIn("Signed out", self.rt.snapshot()["toast"]["text"])
        stored = [r for r in self.state.messages[1] if str(r["id"]) == sent_id][0]
        self.assertEqual(stored["body"], "<p>Edited message!</p>")
        self.state.edit_signed_out = False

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

        # 9. Switch to Demo Mode disconnects Campfire cleanly; switching back reconnects via saved cookie
        self.rt.handle_message({"cmd": "switch_backend", "backend": "demo"})
        self.assertEqual(self.rt.snapshot()["backend"], "demo")
        self.assertFalse(self.rt.campfire.connected)
        self.assertIsNone(self.rt.campfire.cable)

        self.rt.handle_message({"cmd": "switch_backend", "backend": "campfire"})
        self.assertEqual(self.rt.snapshot()["backend"], "campfire")
        self.assertTrue(self.rt.snapshot()["campfire"]["connected"])

    def test_saved_cookie_stays_bound_to_server_and_account(self):
        # Connect and save session on Server A
        self.rt.handle_message({
            "cmd": "connect_campfire",
            "url": self.base_url,
            "email": "fabien@example.com",
            "password": "secret",
        })
        self.assertTrue(self.rt.campfire.connected)

        # Spin up Server B to verify A's saved cookie never leaks to B
        state_b = MockCampfireState()
        server_b = ThreadingHTTPServer(("127.0.0.1", 0), make_handler(state_b))
        url_b = f"http://127.0.0.1:{server_b.server_address[1]}"
        thread_b = threading.Thread(target=server_b.serve_forever, daemon=True)
        thread_b.start()
        try:
            # Switch to Demo (disconnects socket while keeping saved session bound to Server A)
            self.rt.handle_message({"cmd": "switch_backend", "backend": "demo"})
            self.assertFalse(self.rt.campfire.connected)

            # Changing URL to Server B without credentials must NOT send Server A's cookie
            ok, _err = self.rt.campfire.connect(url=url_b)
            self.assertFalse(ok)
            self.assertEqual(state_b.received_cookies, [])

            # Different account on Server A without credentials must NOT reuse Fabien's cookie
            ok, _err = self.rt.campfire.connect(url=self.base_url, email="other@example.com")
            self.assertFalse(ok)

            # Submitting connect_campfire modal without credentials must NOT silently reuse saved cookie
            self.rt.handle_message({"cmd": "connect_campfire", "url": self.base_url, "email": "fabien@example.com"})
            self.assertFalse(self.rt.campfire.connected)

            # Failed attempt against Server B must NOT rebind saved URL/email to Server B
            self.rt.handle_message({
                "cmd": "connect_campfire",
                "url": url_b,
                "email": "attacker@example.com",
                "password": "wrong",
            })
            self.assertFalse(self.rt.campfire.connected)
            self.assertEqual(self.rt.campfire.url, self.base_url)

            # Reconnecting saved session must hit Server A, never Server B
            self.rt.handle_message({"cmd": "switch_backend", "backend": "campfire"})
            self.assertTrue(self.rt.campfire.connected)
            self.assertEqual(self.rt.campfire.url, self.base_url)
            self.assertEqual(state_b.received_cookies, [])

            # Failed server switch during bootstrap (sidebar fails on B) must NOT mix B's client with A's store
            state_b.fail_sidebar = True
            self.rt.handle_message({
                "cmd": "connect_campfire",
                "url": url_b,
                "email": "fabien@example.com",
                "password": "secret",
            })
            self.assertTrue(self.rt.campfire.connected)
            self.assertEqual(self.rt.campfire.url, self.base_url)
            self.assertEqual(self.rt.campfire.client.base_url, self.base_url)
            self.rt.handle_message({"cmd": "send_message", "text": "Still on server A"})
            self.assertTrue(any("Still on server A" in m["body"] for m in self.state.messages[1]))
            self.assertFalse(any("Still on server A" in m["body"] for m in state_b.messages[1]))
        finally:
            server_b.shutdown()
            server_b.server_close()

    def test_reconnect_resyncs_active_room_and_sidebar_and_schedules_throttled_sidebar(self):
        self.rt.handle_message({
            "cmd": "connect_campfire",
            "url": self.base_url,
            "email": "fabien@example.com",
            "password": "secret",
        })
        self.assertTrue(self._wait_for(lambda: self.rt.campfire.cable.connected and len(self.state.ws_clients) == 1))

        # Trailing-edge sidebar throttle: trigger update within quiet period, verify it runs after delay
        self.rt.campfire._sidebar_refresh_interval = 0.15
        self.rt.campfire._last_sidebar_refresh = time.time()
        with self.state.lock:
            self.state.rooms[41] = {"id": 41, "name": "Design Crit", "type": "opens", "unread": False, "involvement": "mentions"}
            self.state.messages[41] = []
        self.state.broadcast_cable(
            {"channel": "Turbo::StreamsChannel", "signed_stream_name": "signed-rooms"},
            '<turbo-stream action="append" target="shared_rooms"><template></template></turbo-stream>',
        )
        self.assertTrue(self._wait_for(lambda: any(c["id"] == "41" for c in self.rt.snapshot()["channels"]), timeout=2.0))

        # Simulate network drop, mutate room + sidebar while offline, verify reconnect resyncs all changes
        self.state.drop_ws_clients()
        self.assertTrue(self._wait_for(lambda: not self.rt.campfire.cable.connected, timeout=2.0))
        with self.state.lock:
            self.state.messages[1][0]["body"] = "<p>Edited during outage</p>"
            self.state.messages[1][0]["updated_ms"] = self.state.messages[1][0]["ts_ms"] + 9000
            self.state.messages[1].append({
                "id": 777,
                "room_id": 1,
                "user_id": 3,
                "author": "Kenji Sato",
                "body": "<p>Arrived while disconnected</p>",
                "ts_ms": int(time.time() * 1000),
                "updated_ms": int(time.time() * 1000),
                "boosts": [],
            })
            self.state.rooms[42] = {"id": 42, "name": "Incident Room", "type": "opens", "unread": False, "involvement": "mentions"}
            self.state.messages[42] = []

        self.assertTrue(
            self._wait_for(
                lambda: self.rt.campfire.cable.connected
                and any(m["id"] == "777" for m in self.rt.snapshot()["messages"])
                and any(m["id"] == "101" and "Edited during outage" in m["body"] for m in self.rt.snapshot()["messages"])
                and any(c["id"] == "42" for c in self.rt.snapshot()["channels"]),
                timeout=4.0,
            )
        )

    def test_search_controls_and_jump_to_older_messages(self):
        # Populate Room 2 with older history outside the latest page (page_size=2)
        with self.state.lock:
            self.state.messages[1].append({
                "id": 102,
                "room_id": 1,
                "user_id": 2,
                "author": "Maya Lin",
                "body": '<p>Release checklist attached</p><action-text-attachment filename="rel.pdf" content-type="application/pdf" url="/rails/active_storage/rel.pdf"></action-text-attachment>',
                "ts_ms": 1732900500000,
                "updated_ms": 1732900500000,
                "boosts": [],
            })
            self.state.messages[2] = [
                {
                    "id": 150,
                    "room_id": 2,
                    "user_id": 3,
                    "author": "Kenji Sato",
                    "body": "<p>Ancient release note from page one</p>",
                    "ts_ms": 1732800000000,
                    "updated_ms": 1732800000000,
                    "boosts": [],
                },
                {
                    "id": 201,
                    "room_id": 2,
                    "user_id": 3,
                    "author": "Kenji Sato",
                    "body": "<p>Shipping the release build today.</p>",
                    "ts_ms": 1732900100000,
                    "updated_ms": 1732900100000,
                    "boosts": [],
                },
                {
                    "id": 202,
                    "room_id": 2,
                    "user_id": 2,
                    "author": "Maya Lin",
                    "body": "<p>Latest room 2 message</p>",
                    "ts_ms": 1732900200000,
                    "updated_ms": 1732900200000,
                    "boosts": [],
                },
                {
                    "id": 203,
                    "room_id": 2,
                    "user_id": 2,
                    "author": "Maya Lin",
                    "body": "<p>Another recent room 2 update</p>",
                    "ts_ms": 1732900300000,
                    "updated_ms": 1732900300000,
                    "boosts": [],
                },
            ]
            self.state.page_size = 2

        self.rt.handle_message({
            "cmd": "connect_campfire",
            "url": self.base_url,
            "email": "fabien@example.com",
            "password": "secret",
        })

        # Sort controls: oldest vs newest vs relevant
        self.rt.handle_message({"cmd": "search_update", "query": "release"})
        newest_ids = [r["id"] for r in self.rt.snapshot()["search"]["results"]]
        self.assertEqual(newest_ids, ["1:102", "2:201", "2:150"])

        self.rt.handle_message({"cmd": "search_update", "sort": "oldest"})
        oldest_ids = [r["id"] for r in self.rt.snapshot()["search"]["results"]]
        self.assertEqual(oldest_ids, ["2:150", "2:201", "1:102"])

        self.rt.handle_message({"cmd": "search_update", "sort": "relevant"})
        self.assertEqual(self.rt.snapshot()["search"]["sort"], "relevant")
        self.assertEqual(self.rt.snapshot()["search"]["results"][0]["id"], "1:102")

        # Filter tokens: in:#Core Eng, from:@kenji, has:file, and remove
        self.rt.handle_message({
            "cmd": "search_add_token",
            "token": {"id": "in:Core Eng", "key": "in", "value": "#Core Eng", "label": "in:#Core Eng"},
        })
        self.assertEqual(sorted(r["id"] for r in self.rt.snapshot()["search"]["results"]), ["2:150", "2:201"])

        self.rt.handle_message({"cmd": "search_remove_token", "id": "in:Core Eng"})
        self.rt.handle_message({
            "cmd": "search_add_token",
            "token": {"id": "has-file", "key": "has", "value": "file", "label": "has:file"},
        })
        self.assertEqual([r["id"] for r in self.rt.snapshot()["search"]["results"]], ["1:102"])
        self.rt.handle_message({"cmd": "search_remove_token", "id": "has-file"})

        # Jump to older message 150 via `/rooms/2/@150`
        self.rt.handle_message({"cmd": "search_jump", "id": "2:150"})
        snap = self.rt.snapshot()
        self.assertEqual(snap["channel_id"], "2")
        self.assertEqual(snap["focused_message_id"], "150")
        self.assertGreater(snap["focus_seq"], 0)
        self.assertTrue(any(m["id"] == "150" for m in snap["messages"]))

        # Clear focus returns to latest room messages
        self.rt.handle_message({"cmd": "clear_focus"})
        snap = self.rt.snapshot()
        self.assertIsNone(snap["focused_message_id"])
        self.assertTrue(any(m["id"] == "203" for m in snap["messages"]))

        # Fallback paging via `/rooms/2/messages?before=...` when `/@:mid` returns 404
        self.state.disable_at_message = True
        self.rt.handle_message({"cmd": "search_jump", "id": "2:150"})
        snap = self.rt.snapshot()
        self.assertEqual(snap["focused_message_id"], "150")
        self.assertTrue(any(m["id"] == "150" for m in snap["messages"]))

        # Failed search clears stale results from the previous query
        self.rt.handle_message({"cmd": "search_update", "query": "release"})
        self.assertEqual(self.rt.snapshot()["search"]["total"], 3)
        self.state.fail_searches = True
        self.rt.handle_message({"cmd": "search_update", "query": "outage"})
        failed_search = self.rt.snapshot()["search"]
        self.assertEqual(failed_search["query"], "outage")
        self.assertEqual(failed_search["results"], [])
        self.assertEqual(failed_search["total"], 0)
        self.state.fail_searches = False

    def test_attachments_resolve_urls_and_update_on_live_edits(self):
        with self.state.lock:
            self.state.messages[1][0]["body"] = (
                '<p>Initial doc</p>'
                '<action-text-attachment filename="spec.pdf" content-type="application/pdf" '
                'url="/rails/active_storage/spec.pdf"></action-text-attachment>'
            )
        self.rt.handle_message({
            "cmd": "connect_campfire",
            "url": self.base_url,
            "email": "fabien@example.com",
            "password": "secret",
        })
        self.assertTrue(self._wait_for(lambda: self.rt.campfire.cable.connected and len(self.state.ws_clients) == 1))
        self.assertTrue(self._wait_for(lambda: len(self.state.ws_clients[0][1]) >= 4))

        snap = self.rt.snapshot()
        att = snap["messages"][0]["attachments"][0]
        self.assertEqual(att["url"], f"{self.base_url}/rails/active_storage/spec.pdf")
        self.assertEqual(snap["files"][0]["url"], f"{self.base_url}/rails/active_storage/spec.pdf")

        # Live edit replaces the PDF attachment with an image attachment
        key = MockCampfireState.message_key({"id": 101})
        turbo_replace = (
            f'<turbo-stream action="replace" target="presentation_message_{key}"><template>'
            f'<div id="presentation_message_{key}"><p>Updated with screenshot</p>'
            '<action-text-attachment filename="shot.png" content-type="image/png" '
            'url="/rails/active_storage/shot.png"></action-text-attachment></div>'
            "</template></turbo-stream>"
        )
        self.state.broadcast_cable(
            {"channel": "RoomMessagesChannel", "signed_stream_name": "signed-room-1"},
            turbo_replace,
        )
        self.assertTrue(
            self._wait_for(
                lambda: self.rt.snapshot()["messages"][0]["attachments"]
                and self.rt.snapshot()["messages"][0]["attachments"][0]["name"] == "shot.png"
            )
        )
        updated = self.rt.snapshot()
        img_att = updated["messages"][0]["attachments"][0]
        self.assertEqual(img_att["url"], f"{self.base_url}/rails/active_storage/shot.png")
        self.assertEqual(img_att["kind"], "image")
        self.assertNotIn("src", img_att)
        self.assertEqual(len(updated["files"]), 1)
        self.assertEqual(updated["files"][0]["name"], "shot.png")
        self.assertEqual(updated["files"][0]["url"], f"{self.base_url}/rails/active_storage/shot.png")
        self.assertNotIn("src", updated["files"][0])


if __name__ == "__main__":
    unittest.main()
