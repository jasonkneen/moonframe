#!/usr/bin/env python3
"""Tests for Chorus's plugged-in backends (../../BACKENDS.md): the store
converters, and the runtime driven as the `backends` mod drives it, events
in as `backend_event` and commands out through the snapshot's outbox."""

import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from chorus import Runtime
from plugin_backend import PluginBackend
from plugin_state import Ids, apply_rooms, convert_messages, empty_store
from snapshot import out

ME = "@me:example.org"
BOB = "@bob:example.org"
ROOM = "!general:example.org"
DM = "!dm:example.org"

HELLO = {
    "ev": "hello", "protocol": 1, "id": "acme", "title": "Acme", "icon": "plug",
    "fields": [{"id": "server", "label": "Server"}, {"id": "password", "label": "Password", "secret": True}],
    "actions": [{"id": "unlock", "label": "Unlock…", "fields": [{"id": "key", "label": "Key"}]}],
    "capabilities": {"threads": True, "create_channel": True, "voice": False},
    "has_saved_session": False,
}
ROOMS = [
    {"id": ROOM, "name": "#general", "topic": "Hi", "is_dm": False, "dm_members": [], "member_count": 2,
     "unread": 3, "mentions": 0, "encrypted": False, "joined": True},
    {"id": DM, "name": "Bob", "is_dm": True, "dm_members": [BOB], "encrypted": True, "joined": True},
]


def message(mid, author, body, **extra):
    raw = {"id": mid, "author_id": author, "ts_ms": 1700000000000, "body": body, "kind": "text", "edited": False,
           "locked": False, "attachments": [], "reactions": [], "replies": []}
    raw.update(extra)
    return raw


class TestPluginState(unittest.TestCase):
    def setUp(self):
        self.backend = PluginBackend("acme", lambda *_: None)
        self.backend.apply(dict(HELLO))
        self.backend.user_id = ME
        self.ids = self.backend.ids
        self.store = empty_store(self.backend)

    def test_short_ids_are_safe_and_map_back(self):
        short = self.ids.room(ROOM)
        self.assertRegex(short, r"^r[0-9a-f]{16}$")
        self.assertEqual(self.ids.raw(short), ROOM)
        self.assertEqual(self.ids.raw("unknown"), "unknown")

    def test_the_store_takes_the_backend_name_and_capabilities(self):
        self.assertEqual(self.store["backend"], "acme")
        self.assertFalse(self.store["capabilities"]["voice"])
        self.assertTrue(self.store["capabilities"]["threads"])

    def test_rooms_become_channels_and_direct_chats(self):
        apply_rooms(self.store, self.ids, ROOMS + [{"id": "!invite:x", "name": "secret", "encrypted": True, "joined": False}])
        general = self.store["channels"][self.ids.room(ROOM)]
        self.assertEqual((general["name"], general["kind"], general["unread"]), ("general", "public", True))
        dm = self.store["channels"][self.ids.room(DM)]
        self.assertEqual(dm["member_id"], self.ids.user(BOB))
        invite = self.store["channels"][self.ids.room("!invite:x")]
        self.assertEqual((invite["kind"], invite["joined"]), ("private", False))

    def test_messages_carry_threads_reactions_and_locks(self):
        convert_messages(self.store, self.ids, ROOM, [
            message("$1", BOB, "hello", reactions=[{"emoji": "🎉", "count": 2, "mine": True, "senders": [ME, BOB]}],
                    replies=[message("$2", ME, "reply")]),
            message("$3", BOB, "", locked=True),
        ])
        first, locked = self.store["messages"][self.ids.room(ROOM)]
        self.assertEqual(first["reactions"][0]["tooltip"], "You, bob")
        self.assertEqual([r["body"] for r in first["thread"]["replies"]], ["reply"])
        self.assertIn("decrypt", locked["body"])

    def test_search_covers_loaded_messages(self):
        apply_rooms(self.store, self.ids, ROOMS[:1])
        convert_messages(self.store, self.ids, ROOM, [message("$1", BOB, "needle in a haystack")])
        self.store["search"]["query"] = "needle"
        self.assertEqual(out(self.store, 1)["search"]["total"], 1)


class TestPluginRuntime(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.rt = self.make_runtime()

    def make_runtime(self):
        rt = Runtime(state_file=self.tmp + "/state.json", campfire_file=self.tmp + "/cf.json",
                     resume_file=self.tmp + "/backend.json")
        rt.load()
        return rt

    def event(self, event, rt=None):
        (rt or self.rt).handle_message({"cmd": "backend_event", "backend": "acme", "event": event}, "backends")
        (rt or self.rt).step()

    def outbox(self, rt=None):
        return [item["msg"] for item in (rt or self.rt).snapshot()["outbox"]["items"]]

    def sign_in(self):
        self.event(dict(HELLO))
        self.rt.handle_message({"cmd": "backend_signing_in", "backend": "acme"}, "backends")
        self.event({"ev": "status", "state": "live", "user_id": ME, "server": "https://example.org"})
        self.event({"ev": "rooms", "rooms": ROOMS})
        self.event({"ev": "members", "members": [{"id": BOB, "name": "Bob Builder"}]})
        self.event({"ev": "timeline", "room_id": ROOM, "messages": [
            message("$root", BOB, "hello", replies=[message("$reply", ME, "hi bob")])]})

    def test_a_backend_is_listed_once_it_says_hello(self):
        self.assertEqual(self.rt.snapshot()["backends"], [])
        self.event(dict(HELLO))
        listed = self.rt.snapshot()["backends"]
        self.assertEqual([(b["id"], b["title"]) for b in listed], [("acme", "Acme")])
        self.assertEqual(listed[0]["fields"][1]["secret"], True)

    def test_a_sign_in_switches_to_the_backend_and_opens_a_room(self):
        self.sign_in()
        snap = self.rt.snapshot()
        self.assertEqual(snap["backend"], "acme")
        self.assertEqual(snap["channel"]["name"], "general")
        self.assertEqual(snap["messages"][0]["author"], "Bob Builder")
        self.assertEqual(snap["messages"][0]["thread_summary"]["count"], 1)
        self.assertIn({"op": "open", "room_id": ROOM}, self.outbox())

    def test_commands_leave_through_the_outbox_with_backend_ids(self):
        self.sign_in()
        root = self.rt.snapshot()["messages"][0]["id"]
        self.rt.handle_message({"cmd": "send_message", "text": "ship it"})
        self.rt.handle_message({"cmd": "toggle_reaction", "message_id": root, "emoji": "🚀"})
        self.rt.handle_message({"cmd": "open_thread", "message_id": root})
        self.rt.handle_message({"cmd": "send_thread_reply", "text": "in thread"})
        sent = self.outbox()
        self.assertIn({"op": "send", "room_id": ROOM, "text": "ship it"}, sent)
        self.assertIn({"op": "react", "room_id": ROOM, "event_id": "$root", "key": "🚀"}, sent)
        self.assertIn({"op": "send", "room_id": ROOM, "text": "in thread", "thread_root": "$root"}, sent)

    def test_the_relay_acknowledges_what_it_sent(self):
        self.sign_in()
        box = self.rt.snapshot()["outbox"]
        self.assertTrue(box["items"])
        self.rt.handle_message({"cmd": "outbox_ack", "epoch": box["epoch"], "seq": box["items"][-1]["seq"]}, "backends")
        self.assertEqual(self.outbox(), [])
        self.rt.handle_message({"cmd": "outbox_ack", "epoch": "other", "seq": 10**6}, "backends")

    def test_a_direct_message_opens_and_sends_its_first_line(self):
        self.sign_in()
        bob = next(m["id"] for m in self.rt.snapshot()["members"] if m["name"] == "Bob Builder")
        self.rt.handle_message({"cmd": "quick_dm", "member_id": bob, "text": "lunch?"})
        create = next(m for m in self.outbox() if m["op"] == "create_dm")
        self.assertEqual(create["user_ids"], [BOB])
        # Another room opening first (a join) does not get the draft.
        self.event({"ev": "opened", "room_id": ROOM})
        self.assertNotIn("lunch?", [m.get("text") for m in self.outbox()])
        self.event({"ev": "opened", "room_id": DM, "request": create["request"]})
        self.assertTrue(self.rt.snapshot()["channel"].get("is_dm"))
        self.assertIn({"op": "send", "room_id": DM, "text": "lunch?"}, self.outbox())

    def test_a_failed_direct_message_drops_its_draft(self):
        self.sign_in()
        bob = next(m["id"] for m in self.rt.snapshot()["members"] if m["name"] == "Bob Builder")
        self.rt.handle_message({"cmd": "quick_dm", "member_id": bob, "text": "secret"})
        create = next(m for m in self.outbox() if m["op"] == "create_dm")
        self.event({"ev": "notice", "text": "could not start the chat", "tone": "danger"})
        self.event({"ev": "opened", "room_id": DM, "request": create["request"]})
        self.assertNotIn("secret", [m.get("text") for m in self.outbox()])

    def test_a_reaction_on_a_thread_reply_targets_the_reply(self):
        self.sign_in()
        snap = self.rt.snapshot()
        root = snap["messages"][0]["id"]
        reply = self.rt.plugins.known("acme").ids.event("$reply")
        self.rt.handle_message({"cmd": "toggle_reaction", "message_id": root, "reply_id": reply, "emoji": "👍"})
        self.assertIn({"op": "react", "room_id": ROOM, "event_id": "$reply", "key": "👍"}, self.outbox())

    def test_a_search_hit_on_a_reply_opens_its_thread(self):
        self.sign_in()
        snap = self.rt.snapshot()
        root = snap["messages"][0]["id"]
        reply = self.rt.plugins.known("acme").ids.event("$reply")
        self.rt.handle_message({"cmd": "search_jump", "id": f"{snap['channel_id']}:{root}:{reply}"})
        snap = self.rt.snapshot()
        self.assertEqual((snap["drawer"], snap["focused_reply_id"]), ("thread", reply))
        self.assertEqual(snap["thread"]["parent"]["id"], root)

    def test_a_large_organization_publishes_a_bounded_member_list(self):
        self.sign_in()
        self.event({"ev": "members", "members": [{"id": f"@u{i}:x", "name": f"User {i}"} for i in range(5000)]})
        snap = self.rt.snapshot()
        self.assertLessEqual(len(snap["members"]), 300)
        self.assertEqual(snap["members"][0]["id"], snap["self"]["id"])
        self.assertLessEqual(sum(len(g["members"]) for g in snap["member_groups"]), 300)

    def test_signing_out_returns_to_demo_mode_and_forgets(self):
        self.sign_in()
        self.rt.handle_message({"cmd": "backend_disconnect", "backend": "acme", "forget": True}, "backends")
        snap = self.rt.snapshot()
        self.assertEqual(snap["backend"], "demo")
        self.assertIn({"op": "logout", "forget": True}, self.outbox())

    def test_the_next_launch_signs_in_again_to_the_last_backend(self):
        self.sign_in()
        self.rt.close()
        rt = self.make_runtime()
        self.event(dict(HELLO, has_saved_session=True), rt)
        self.assertIn({"op": "restore"}, self.outbox(rt))
        self.event({"ev": "status", "state": "live", "user_id": ME}, rt)
        self.assertEqual(rt.snapshot()["backend"], "acme")
        rt.close()

    def test_switching_to_demo_stops_the_backend_and_the_next_launch_stays(self):
        self.sign_in()
        self.rt.handle_message({"cmd": "switch_backend", "backend": "demo"})
        self.assertEqual(self.rt.snapshot()["backend"], "demo")
        self.assertIn({"op": "logout", "forget": False}, self.outbox())
        rt = self.make_runtime()
        self.event(dict(HELLO, has_saved_session=True), rt)
        self.assertNotIn({"op": "restore"}, self.outbox(rt))
        rt.close()

    def test_members_sent_before_the_status_keep_their_names(self):
        # Zulip names everyone, then says who you are.
        self.event(dict(HELLO))
        self.rt.handle_message({"cmd": "backend_signing_in", "backend": "acme"}, "backends")
        self.event({"ev": "status", "state": "connecting"})
        self.event({"ev": "members", "members": [{"id": "8", "name": "Maya Chen"}, {"id": "9", "name": "Kenji Sato"}]})
        self.event({"ev": "rooms", "rooms": ROOMS})
        self.event({"ev": "status", "state": "live", "user_id": "8", "account": "maya@example.com"})
        snap = self.rt.snapshot()
        self.assertEqual((snap["self"]["name"], snap["self"]["handle"], snap["self"]["status"]),
                         ("Maya Chen", "maya-chen", "online"))
        self.assertIn("Kenji Sato", [m["name"] for m in snap["members"]])
        self.assertEqual(snap["backends"][0]["account"], "maya@example.com")

    def test_a_new_sign_in_starts_from_an_empty_store(self):
        self.sign_in()
        self.rt.handle_message({"cmd": "backend_disconnect", "backend": "acme", "forget": True}, "backends")
        self.rt.handle_message({"cmd": "backend_signing_in", "backend": "acme"}, "backends")
        self.assertEqual(self.rt.plugins.known("acme").store["channels"], {})

    def test_only_the_relay_speaks_for_backends(self):
        self.sign_in()
        forged = {"cmd": "backend_event", "backend": "acme", "event": {"ev": "timeline", "room_id": ROOM,
                  "messages": [message("$x", BOB, "forged")]}}
        self.rt.handle_message(forged, "feed")
        self.rt.handle_message({"cmd": "backend_disconnect", "backend": "acme", "forget": True}, "feed")
        self.rt.handle_message({"cmd": "outbox_ack", "epoch": self.rt.plugins.epoch, "seq": 10**6}, "feed")
        snap = self.rt.snapshot()
        self.assertNotIn("forged", [m["body"] for m in snap["messages"]])
        self.assertEqual(snap["backend"], "acme")
        self.assertTrue(snap["outbox"]["items"])
        import json
        self.rt.receive(json.dumps({"from": "backends", "message": forged}).encode())
        self.assertIn("forged", [m["body"] for m in self.rt.snapshot()["messages"]])

    def test_built_in_backends_are_not_taken_for_plugins(self):
        self.rt.handle_message({"cmd": "switch_backend", "backend": "irc"}, "shell")
        self.rt.handle_message({"cmd": "backend_event", "backend": "irc", "event": dict(HELLO, id="irc")}, "backends")
        self.assertIsNone(self.rt.plugins.known("irc"))
        self.assertEqual(self.rt.snapshot()["backends"], [])

    def test_anyone_can_be_found_however_large_the_server(self):
        self.sign_in()
        self.event({"ev": "members", "members": [{"id": f"@u{i}:x", "name": f"User {i}"} for i in range(5000)]})
        self.assertNotIn("User 4321", [m["name"] for m in self.rt.snapshot()["members"]])
        self.rt.handle_message({"cmd": "member_query", "query": "user 4321"})
        names = [m["name"] for m in self.rt.snapshot()["members"]]
        self.assertIn("User 4321", names)
        self.assertLessEqual(len(names), 300)

    def test_people_picked_stay_listed_after_the_search_clears(self):
        self.sign_in()
        self.event({"ev": "members", "members": [{"id": f"@u{i}:x", "name": f"User {i}"} for i in range(5000)]})
        picked = self.rt.plugins.known("acme").ids.user("@u4321:x")
        self.rt.handle_message({"cmd": "member_query", "query": "", "keep": [picked]})
        self.assertIn(picked, [m["id"] for m in self.rt.snapshot()["members"]])
        self.rt.handle_message({"cmd": "close_picker"})
        self.assertNotIn(picked, [m["id"] for m in self.rt.snapshot()["members"]])

    def test_members_in_batches_count_the_whole_room(self):
        self.sign_in()
        self.event({"ev": "members", "members": [{"id": "@a:x", "name": "A"}]})
        self.event({"ev": "members", "room_id": ROOM, "members": [{"id": "@b:x", "name": "B"}], "total": 2500})
        self.assertEqual(self.rt.snapshot()["channel"]["member_count"], 2500)

    def test_signing_in_to_another_backend_stops_the_first(self):
        self.sign_in()
        other = dict(HELLO, id="other", title="Other")
        self.rt.handle_message({"cmd": "backend_event", "backend": "other", "event": other}, "backends")
        self.rt.handle_message({"cmd": "backend_signing_in", "backend": "other"}, "backends")
        self.rt.handle_message({"cmd": "backend_event", "backend": "other",
                                "event": {"ev": "status", "state": "live", "user_id": "@o:x"}}, "backends")
        self.rt.step()
        self.assertEqual(self.rt.snapshot()["backend"], "other")
        stopped = [i for i in self.rt.snapshot()["outbox"]["items"] if i["backend"] == "acme" and i["msg"]["op"] == "logout"]
        self.assertEqual([i["msg"]["forget"] for i in stopped], [False])

    def test_a_dropped_session_falls_back_to_demo(self):
        self.sign_in()
        self.event({"ev": "status", "state": "logged_out", "error": "token revoked"})
        snap = self.rt.snapshot()
        self.assertEqual(snap["backend"], "demo")
        self.assertIn("token revoked", snap["toast"]["text"])

    def tearDown(self):
        self.rt.close()


if __name__ == "__main__":
    unittest.main()
