#!/usr/bin/env python3
"""Tests for Chorus's Zulip backend: how Zulip's streams, topics, direct
messages and reactions map onto Chorus's backend protocol, and who may give
it commands. (Checked against a live server by hand: see BACKENDS.md.)"""

import json
import os
import sys
import threading
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import zulip_map as zm
from zulip import CACHED, Backend, command_of
from zulip_api import Zulip, ZulipError, normalize_server

ME = 8


def msg(mid, topic="", sender=9, ts=100, content="hi", **extra):
    m = {"id": mid, "type": "stream", "stream_id": 4, "subject": topic, "sender_id": sender,
         "timestamp": ts, "content": content, "reactions": []}
    m.update(extra)
    return m


class TestMapping(unittest.TestCase):
    def test_room_ids_round_trip(self):
        self.assertEqual(zm.parse_room(zm.stream_room(4)), ("stream", 4))
        self.assertEqual(zm.dm_room([9, ME, 3], ME), "d:3,9")
        self.assertEqual(zm.parse_room("d:3,9"), ("dm", [3, 9]))
        self.assertEqual(zm.dm_room([ME], ME), f"d:{ME}")
        self.assertIsNone(zm.parse_room("x:1"))

    def test_general_chat_is_flat_and_topics_are_threads(self):
        shown = zm.timeline([
            msg(1, "", ts=10, content="flat"),
            msg(2, "release", ts=20, content="notes drafted"),
            msg(3, "release", ts=30, content="ship it", sender=ME),
            msg(4, "general chat", ts=40, content="also flat"),
        ], ME, flat_topics=("", "general chat"))
        self.assertEqual([m["body"] for m in shown], ["flat", "**#release**\nnotes drafted", "also flat"])
        self.assertEqual(shown[1]["topic"], "release")
        self.assertEqual([r["body"] for r in shown[1]["replies"]], ["ship it"])
        self.assertEqual(shown[1]["replies"][0]["author_id"], str(ME))

    def test_an_edited_root_loses_its_title(self):
        self.assertEqual(zm.untitled("**#release**\nfixed", "release"), "fixed")
        self.assertEqual(zm.untitled("plain", ""), "plain")

    def test_reactions_become_characters_and_mark_mine(self):
        m = msg(1, reactions=[
            {"emoji_name": "rocket", "emoji_code": "1f680", "reaction_type": "unicode_emoji", "user_id": ME},
            {"emoji_name": "rocket", "emoji_code": "1f680", "reaction_type": "unicode_emoji", "user_id": 9},
            {"emoji_name": "party_parrot", "emoji_code": "12", "reaction_type": "realm_emoji", "user_id": 9},
        ])
        reactions = zm.reactions_of(m, ME)
        self.assertEqual(reactions[0], {"emoji": "🚀", "count": 2, "mine": True, "senders": [str(ME), "9"]})
        self.assertEqual(reactions[1]["emoji"], ":party_parrot:")

    def test_emoji_requests_carry_names_zulip_knows(self):
        self.assertEqual(zm.emoji_request("👍"), ("+1", "1f44d"))
        self.assertEqual(zm.emoji_request("❤️"), ("heart", "2764"))
        self.assertEqual(zm.emoji_request("🇺🇸")[1], "1f1fa-1f1f8")

    def test_rooms_list_streams_to_join_and_direct_chats(self):
        users = {"9": {"full_name": "Kenji Sato"}, "3": {"full_name": "Carol Diaz"}}
        rooms = zm.rooms(
            [{"stream_id": 4, "name": "general", "description": "Hi", "subscribers": [8, 9]}],
            [{"stream_id": 5, "name": "secret", "invite_only": True}],
            ["d:9", "d:3,9"],
            {"s:4": 2, "d:9": 1},
            ME,
            users,
        )
        self.assertEqual([(r["name"], r["joined"], r["unread"]) for r in rooms],
                         [("general", True, 2), ("secret", False, 0), ("Kenji Sato", True, 1),
                          ("Carol Diaz, Kenji Sato", True, 0)])
        self.assertEqual(rooms[3]["dm_members"], ["3", "9"])

    def test_unread_counts_per_room(self):
        counts = zm.unread_counts({
            "streams": [{"stream_id": 4, "topic": "a", "unread_message_ids": [1, 2]},
                        {"stream_id": 4, "topic": "b", "unread_message_ids": [3]}],
            "pms": [{"other_user_id": 9, "unread_message_ids": [5]}],
            "huddles": [{"user_ids_string": "3,8,9", "unread_message_ids": [6, 7]}],
        }, ME)
        self.assertEqual(counts, {"s:4": 3, "d:9": 1, "d:3,9": 2})

    def test_servers_get_https(self):
        self.assertEqual(normalize_server("chat.zulip.org/"), "https://chat.zulip.org")
        self.assertEqual(normalize_server("http://localhost:9991"), "http://localhost:9991")


class TestProtocol(unittest.TestCase):
    def test_only_the_relay_mod_is_heard(self):
        wrap = lambda sender: json.dumps({"from": sender, "message": {"op": "open", "room_id": "s:4"}})
        self.assertEqual(command_of(wrap("backends")), {"op": "open", "room_id": "s:4"})
        self.assertIsNone(command_of(wrap("feed")))
        self.assertIsNone(command_of(json.dumps({"from": "", "message": {"project": "/x"}})))
        self.assertIsNone(command_of("not json"))

    def test_hello_lists_the_sign_in_fields(self):
        said = []
        Backend("/nonexistent", lambda ev, **f: said.append(dict(f, ev=ev))).hello()
        hello, status = said
        self.assertEqual((hello["ev"], hello["id"]), ("hello", "zulip"))
        self.assertEqual([f["id"] for f in hello["fields"]], ["server", "email", "password", "api_key"])
        self.assertEqual((status["state"], status["has_saved_session"]), ("logged_out", False))

    def test_a_sign_in_without_a_secret_is_refused_before_any_request(self):
        said = []
        Backend("/nonexistent", lambda ev, **f: said.append(dict(f, ev=ev))).login({"server": "x", "email": "a@b"})
        self.assertEqual(said[-1]["state"], "error")

    def test_reactions_change_once_however_often_they_are_applied(self):
        m = msg(1)
        entry = {"emoji_name": "rocket", "emoji_code": "1f680", "reaction_type": "unicode_emoji", "user_id": 9}
        Backend._set_reaction(m, entry, True)
        Backend._set_reaction(m, dict(entry), True)
        self.assertEqual(len(m["reactions"]), 1)
        Backend._set_reaction(m, entry, False)
        self.assertEqual(m["reactions"], [])


class TestLimits(unittest.TestCase):
    def test_a_timeline_stays_within_the_host_limits(self):
        big = "x" * 10_000
        messages = [msg(i, f"topic {i % 5}" if i % 3 else "", ts=i, content=big) for i in range(1, 600)]
        shown = zm.bounded(zm.timeline(messages, ME))
        self.assertLessEqual(sum(1 + len(m["replies"]) for m in shown), zm.MAX_SHOWN)
        self.assertTrue(all(len(m["replies"]) <= zm.MAX_REPLIES for m in shown))
        self.assertLessEqual(len(json.dumps(shown).encode()), zm.MAX_BYTES)

    def test_a_new_reply_keeps_an_old_topic(self):
        messages = [msg(i, "", ts=i, content="hi") for i in range(2, 400)]
        messages.insert(0, msg(1, "release", ts=1, content="old topic"))
        messages.append(msg(500, "release", ts=500, content="new reply"))
        shown = zm.bounded(zm.timeline(messages, ME))
        self.assertEqual(shown[0]["topic"], "release")
        self.assertEqual([r["body"] for r in shown[0]["replies"]], ["new reply"])

    def test_of_messages_sent_in_the_same_second_the_newest_stay(self):
        big = "x" * 9_000
        messages = [msg(i, "", ts=100, content=big) for i in range(1, 200)]
        shown = zm.bounded(zm.timeline(messages, ME))
        self.assertEqual(shown[-1]["id"], "199")
        self.assertEqual([int(m["id"]) for m in shown], sorted(int(m["id"]) for m in shown))

    def test_a_busy_room_keeps_only_its_newest_messages(self):
        backend = Backend("/nonexistent", lambda ev, **f: None)
        for i in range(CACHED + 50):
            backend._cache_message("s:4", msg(i))
        self.assertEqual(len(backend.cache["s:4"]), CACHED)
        self.assertEqual(min(backend.cache["s:4"]), 50)


class FakeClient:
    """Answers `register` and `me` as a server would, one account."""

    def __init__(self, user_id):
        self.server = "https://x"
        self.user_id = user_id

    def register(self):
        return {"queue_id": "q", "last_event_id": -1, "realm_users": [{"user_id": self.user_id, "full_name": "U"}]}

    def me(self):
        return {"user_id": self.user_id}

    def events(self, *_):
        threading.Event().wait(60)


class TestAccounts(unittest.TestCase):
    def test_a_recovering_queue_never_brings_back_a_signed_out_account(self):
        said = []
        backend = Backend("/nonexistent", lambda ev, **f: said.append(ev))
        backend._connect(FakeClient(8))
        stale = backend.generation
        backend.logout(forget=False)
        backend._connect(FakeClient(8), expected=stale)
        self.assertIsNone(backend.client)
        backend._connect(FakeClient(9))
        backend._connect(FakeClient(8), expected=stale)
        self.assertEqual(backend.self_id, 9)


class TestOpening(unittest.TestCase):
    def test_messages_arriving_while_a_room_opens_are_kept_and_read(self):
        said = []
        backend = Backend("/nonexistent", lambda ev, **f: said.append(dict(f, ev=ev)))
        backend.self_id = ME

        class Client:
            server = "https://x"
            marked = []

            def messages(self, narrow):
                # The queue brings a new message while the history loads.
                backend._event({"type": "message", "message": msg(9, "", ts=900, content="live")})
                return [msg(1, "", ts=100, content="old")]

            def mark_read(self, ids):
                Client.marked += list(ids)

        backend.client = Client()
        backend.open("s:4")
        self.assertEqual(sorted(backend.cache["s:4"]), [1, 9])
        timeline = [e for e in said if e["ev"] == "timeline"][-1]
        self.assertEqual([m["body"] for m in timeline["messages"]], ["old", "live"])
        backend._event({"type": "message", "message": msg(10, "", ts=1000, content="after")})
        self.assertIn(10, backend._to_read)
        self.assertEqual(backend.unread.get("s:4", 0), 0)


class TestReloading(unittest.TestCase):
    def test_a_reload_takes_the_servers_copy_of_what_did_not_change_meanwhile(self):
        backend = Backend("/nonexistent", lambda ev, **f: None)
        backend.self_id = ME
        backend.cache["s:4"] = {1: msg(1, "", content="old text")}

        class Client:
            server = "https://x"

            def messages(self, narrow):
                return [msg(1, "", content="edited on the server")]

            def mark_read(self, ids):
                pass

        backend.client = Client()
        backend.open("s:4")
        self.assertEqual(backend.cache["s:4"][1]["content"], "edited on the server")


class TestOverlappingLoads(unittest.TestCase):
    def test_two_loads_of_a_room_each_keep_what_changed_meanwhile(self):
        backend = Backend("/nonexistent", lambda ev, **f: None)
        backend.self_id = ME
        calls = []

        class Client:
            server = "https://x"

            def messages(self, narrow):
                calls.append(1)
                if len(calls) == 1:
                    # A second load (queue recovery) starts and ends during the first.
                    backend.open("s:4")
                    backend._event({"type": "message", "message": msg(9, "", ts=900, content="live")})
                return [msg(1, "", ts=100, content="old")]

            def mark_read(self, ids):
                pass

        backend.client = Client()
        backend.open("s:4")
        self.assertEqual(sorted(backend.cache["s:4"]), [1, 9])
        self.assertEqual(backend._fetching, {})


class Redirecting(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(302)
        self.send_header("Location", "http://elsewhere.example/api/v1/users/me")
        self.end_headers()

    def log_message(self, *_):
        pass


class TestRedirects(unittest.TestCase):
    def test_a_redirect_is_refused_and_the_key_not_carried(self):
        server = HTTPServer(("127.0.0.1", 0), Redirecting)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            client = Zulip(f"http://127.0.0.1:{server.server_port}", "me@example.com", "secret-key")
            with self.assertRaises(ZulipError) as caught:
                client.me()
            self.assertIn("redirects to http://elsewhere.example", str(caught.exception))
        finally:
            server.shutdown()


if __name__ == "__main__":
    unittest.main()
