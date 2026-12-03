#!/usr/bin/env python3
"""Several connections at once: IRC networks beside Demo, the rail, and the Inbox."""

import json
import os
import sys
import tempfile
import unittest

import workspaces
from campfire_backend import CampfireBackend

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from chorus import Runtime
from irc_networks import network_id
from mock_irc_server import MockIrcServer
from test_irc import pump


class TestConnections(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.libera = MockIrcServer("libera").__enter__()
        self.ircnet = MockIrcServer("ircnet").__enter__()
        self.libera.state.add_bot("maya", ["#moonframe"], op=True)
        self.ircnet.state.add_bot("toto", ["#linux.fr"])
        self.rt = self.runtime()
        self.libera_id = network_id("127.0.0.1", self.libera.port)
        self.ircnet_id = network_id("localhost", self.ircnet.port)

    def tearDown(self):
        self.rt.close()
        for srv in (self.libera, self.ircnet):
            srv.__exit__(None, None, None)
        self.tmp.cleanup()

    def runtime(self):
        rt = Runtime(
            state_file=os.path.join(self.tmp.name, "state.json"),
            campfire_file=os.path.join(self.tmp.name, "campfire.json"),
            irc_file=os.path.join(self.tmp.name, "irc.json"),
        )
        rt.load()
        return rt

    def connect(self, server, channel, nick="fabien"):
        # Each network is a different host for Chorus; both mocks listen on 127.0.0.1, so tell them
        # apart with localhost for one of them.
        self.rt.handle_message({"cmd": "connect_irc", "server": f"{server}", "tls": False, "nick": nick, "channels": channel})

    def both(self):
        self.connect(f"127.0.0.1:{self.libera.port}", "#moonframe")
        self.connect(f"localhost:{self.ircnet.port}", "#linux.fr")
        self.assertTrue(pump(self.rt, lambda: len(self.rt.ircs.nets) == 2 and all(be.status == "online" for be in self.rt.ircs.nets.values())))
        self.assertTrue(pump(self.rt, lambda: all(any(c.get("joined") and c["id"].startswith("#") for c in be.store["channels"].values()) for be in self.rt.ircs.nets.values())))

    def test_two_networks_and_demo_share_the_rail(self):
        self.both()
        rail = self.rt.snapshot()["rail"]
        ids = [item["id"] for item in rail["items"]]
        self.assertIn("hq", ids, "Demo workspaces stay on the rail")
        irc = next(item for item in rail["items"] if item["id"] == "folder-irc")
        self.assertEqual({t["name"] for t in irc["items"]}, {"Libera.Chat", "IRCnet"})
        self.assertEqual(rail["selected"], self.ircnet_id)
        self.assertIsNotNone(rail["inbox"])

        self.rt.handle_message({"cmd": "select_workspace", "workspace_id": self.libera_id})
        self.assertEqual(self.rt.snapshot()["channel"]["name"], "moonframe")
        self.rt.handle_message({"cmd": "select_workspace", "workspace_id": "hq"})
        snap = self.rt.snapshot()
        self.assertEqual(snap["backend"], "demo")
        self.assertEqual(len(self.rt.ircs.live()), 2, "switching to Demo keeps the networks open")

    def test_inbox_merges_private_messages_from_every_network(self):
        self.both()
        self.libera.state.bot_line("maya", "PRIVMSG fabien :from libera")
        self.ircnet.state.bot_line("toto", "PRIVMSG fabien :salut depuis IRCnet")
        self.assertTrue(pump(self.rt, lambda: {"maya", "toto"} <= {r["name"] for r in self.rt.snapshot()["inbox"]}))
        rows = {r["name"]: r for r in self.rt.snapshot()["inbox"]}
        self.assertEqual(rows["maya"]["network"], "Libera.Chat")
        self.assertEqual(rows["toto"]["network"], "IRCnet")
        self.assertTrue(rows["toto"]["unread"])
        self.assertEqual(rows["toto"]["preview"], "salut depuis IRCnet")
        self.assertGreaterEqual(self.rt.snapshot()["rail"]["inbox"]["count"], 2)

        self.rt.handle_message({"cmd": "open_inbox"})
        self.assertEqual(self.rt.snapshot()["sidebar_mode"], "inbox")
        self.assertIsNone(self.rt.snapshot()["rail"]["selected"])
        self.rt.handle_message({"cmd": "inbox_open", "connection": rows["toto"]["connection"], "channel_id": rows["toto"]["channel_id"]})
        snap = self.rt.snapshot()
        self.assertEqual(snap["channel"]["name"], "toto")
        self.assertEqual(snap["irc"]["network"], "IRCnet")
        self.assertEqual(snap["sidebar_mode"], "inbox", "the Inbox stays open beside the conversation")
        self.assertFalse(next(r for r in snap["inbox"] if r["name"] == "toto")["unread"])

    def test_a_network_in_the_background_counts_mentions_in_its_open_channel(self):
        self.both()
        self.assertEqual(self.rt.ircs.active_id, self.ircnet_id)
        self.libera.state.bot_line("maya", "PRIVMSG #moonframe :fabien: are you there?")
        self.assertTrue(pump(self.rt, lambda: any(r["name"] == "#moonframe" for r in self.rt.snapshot()["inbox"])))
        row = next(r for r in self.rt.snapshot()["inbox"] if r["name"] == "#moonframe")
        self.assertEqual(row["mentions"], 1)
        self.assertEqual(row["preview"], "maya: fabien: are you there?")
        self.ircnet.state.bot_line("toto", "PRIVMSG #linux.fr :fabien: et ici ?")
        self.assertTrue(pump(self.rt, lambda: any("et ici" in (m.get("body") or "") for m in self.rt.irc.store["messages"]["#linux.fr"])))
        self.assertEqual(self.rt.irc.store["channels"]["#linux.fr"]["mentions"], 0, "the channel on screen is read")

    def test_dropping_one_network_keeps_the_other(self):
        self.both()
        self.rt.handle_message({"cmd": "disconnect_irc", "network": self.ircnet_id})
        self.assertEqual(list(self.rt.ircs.nets), [self.libera_id])
        self.assertEqual(self.rt.snapshot()["backend"], "irc")
        self.assertEqual(self.rt.snapshot()["irc"]["network"], "Libera.Chat")

    def test_networks_come_back_after_a_restart_and_the_old_file_migrates(self):
        legacy = os.path.join(self.tmp.name, "irc.json")
        with open(legacy, "w", encoding="utf-8") as fh:
            json.dump({"host": "localhost", "port": self.ircnet.port, "tls": False, "nick": "fabien", "channels": ["#linux.fr"]}, fh)
        self.rt.close()
        self.rt = self.runtime()
        self.assertFalse(os.path.exists(legacy))
        self.assertTrue(pump(self.rt, lambda: self.ircnet_id in self.rt.ircs.nets and self.rt.ircs.nets[self.ircnet_id].status == "online"))
        self.assertEqual(self.rt.snapshot()["backend"], "demo", "a restored network waits on the rail")

    def test_add_network_dialog_starts_blank_but_keeps_your_nick(self):
        self.both()
        self.rt.handle_message({"cmd": "open_modal", "modal": "irc", "fresh": True})
        irc = self.rt.snapshot()["irc_form"]
        self.assertEqual(irc["server"], "")
        self.assertEqual(irc["nick"], "fabien")
        self.rt.handle_message({"cmd": "close_modal"})
        self.assertNotEqual(self.rt.snapshot()["irc_form"]["server"], "")

    # -- review findings ------------------------------------------------------------------------

    def test_network_ids_keep_distinct_servers_apart(self):
        ids = {network_id("chat.example.net", 6667), network_id("chat.example.net", 7000),
               network_id("irc.example.net", 6697), network_id("irc-example.net", 6697)}
        self.assertEqual(len(ids), 4)
        self.assertEqual(network_id("IRC.Example.NET", 6697), network_id("irc.example.net", 6697))

    def test_a_failed_new_network_reopens_on_itself_not_the_open_one(self):
        self.connect(f"127.0.0.1:{self.libera.port}", "#moonframe")
        self.assertTrue(pump(self.rt, lambda: self.rt.irc.status == "online"))
        self.rt.handle_message({"cmd": "open_modal", "modal": "irc", "fresh": True})
        self.rt.handle_message({"cmd": "connect_irc", "server": "127.0.0.1:1", "tls": False, "nick": "fabien", "channels": "#nope"})
        self.assertTrue(pump(self.rt, lambda: self.rt.active_modal == "irc" and self.rt.snapshot()["irc_form"]["error"]))
        form = self.rt.snapshot()["irc_form"]
        self.assertEqual((form["server"], form["port"], form["channels"]), ("127.0.0.1", 1, "#nope"))
        self.assertEqual(self.rt.snapshot()["irc"]["network"], "Libera.Chat", "the open network is untouched")
        # Retrying with nothing retyped goes to the failed server again, not to Libera.
        self.rt.handle_message({"cmd": "connect_irc"})
        self.assertTrue(pump(self.rt, lambda: "127.0.0.1:1" in (self.rt.snapshot()["irc_form"]["error"] or "")))
        self.assertEqual(list(self.rt.ircs.nets), [self.libera_id])

    def test_a_rejected_attempt_keeps_its_channel_list(self):
        self.rt.handle_message({"cmd": "open_modal", "modal": "irc", "fresh": True})
        self.rt.handle_message({"cmd": "connect_irc", "server": "irc.example.org:6667", "tls": False, "nick": "fabien",
                                "channels": "#chorus, #moonframe", "account": "fabien", "password": "pw"})
        form = self.rt.snapshot()["irc_form"]
        self.assertIn("needs TLS", form["error"])
        self.assertEqual(form["channels"], "#chorus, #moonframe")

    def test_the_configured_server_opens_even_when_a_restored_network_is_on_screen(self):
        os.makedirs(os.path.join(self.tmp.name, "irc"), exist_ok=True)
        with open(os.path.join(self.tmp.name, "irc", self.ircnet_id + ".json"), "w", encoding="utf-8") as fh:
            json.dump({"host": "localhost", "port": self.ircnet.port, "tls": False, "nick": "fabien", "channels": ["#linux.fr"]}, fh)
        with open(os.path.join(self.tmp.name, "state.json"), "w", encoding="utf-8") as fh:
            json.dump({**self.rt.demo_store, "demo_mode": False}, fh)
        self.rt.close()
        env = {"CHORUS_IRC_SERVER": f"127.0.0.1:{self.libera.port}", "CHORUS_IRC_TLS": "0", "CHORUS_IRC_NICK": "fabien", "CHORUS_IRC_CHANNELS": "#moonframe"}
        old = {k: os.environ.get(k) for k in env}
        os.environ.update(env)
        try:
            self.rt = self.runtime()
        finally:
            for k, v in old.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v
        self.assertEqual(set(self.rt.ircs.nets), {self.ircnet_id, self.libera_id})
        self.assertEqual(self.rt.ircs.active_id, self.libera_id, "the configured server is the one shown")

    def test_hidden_campfire_still_marks_its_last_room_unread(self):
        cf = CampfireBackend(os.path.join(self.tmp.name, "cf.json"))
        cf.store["channels"] = {"5": {"id": "5", "name": "All Talk", "unread": False}}
        cf.store["channel_id"] = "5"
        cf._handle_cable_event("message", {"channel": "UnreadRoomsChannel"}, {"roomId": 5})
        self.assertFalse(cf.store["channels"]["5"]["unread"], "the room on screen stays read")
        cf.visible = False
        cf._handle_cable_event("message", {"channel": "UnreadRoomsChannel"}, {"roomId": 5})
        self.assertTrue(cf.store["channels"]["5"]["unread"])

    def test_bringing_a_network_back_on_screen_reads_its_conversation(self):
        self.both()
        self.libera.state.bot_line("maya", "PRIVMSG #moonframe :fabien: still there?")
        self.assertTrue(pump(self.rt, lambda: self.rt.ircs.nets[self.libera_id].store["channels"]["#moonframe"]["mentions"] == 1))
        self.rt.handle_message({"cmd": "select_workspace", "workspace_id": self.libera_id})
        ch = self.rt.ircs.nets[self.libera_id].store["channels"]["#moonframe"]
        self.assertEqual((ch["unread"], ch["mentions"]), (False, 0))
        tile = next(t for f in self.rt.snapshot()["rail"]["items"] if f["id"] == "folder-irc" for t in f["items"] if t["id"] == self.libera_id)
        self.assertEqual(tile["mentions"], 0)

    def test_saved_networks_that_sign_in_are_on_the_rail_and_ask_for_the_password(self):
        os.makedirs(os.path.join(self.tmp.name, "irc"), exist_ok=True)
        nid = network_id("irc.libera.chat", 6697)
        with open(os.path.join(self.tmp.name, "irc", nid + ".json"), "w", encoding="utf-8") as fh:
            json.dump({"host": "irc.libera.chat", "port": 6697, "tls": True, "nick": "fabien", "account": "fabien", "channels": ["#moonframe"], "network": "Libera.Chat"}, fh)
        self.rt.close()
        self.rt = self.runtime()
        self.assertEqual(self.rt.ircs.nets, {}, "a network that signs in is not reopened without its password")
        irc = next(item for item in self.rt.snapshot()["rail"]["items"] if item["id"] == "folder-irc")
        tile = next(t for t in irc["items"] if t["id"] == nid)
        self.assertIn("sign in", tile["tooltip"])
        self.assertEqual(tile["context"], {"cmd": "forget_irc", "network": nid})
        self.rt.handle_message({"cmd": "select_workspace", "workspace_id": nid})
        self.assertEqual(self.rt.active_modal, "irc")
        form = self.rt.snapshot()["irc_form"]
        self.assertEqual((form["server"], form["account"], form["channels"]), ("irc.libera.chat", "fabien", "#moonframe"))
        self.rt.handle_message({"cmd": "forget_irc", "network": nid})
        self.assertFalse(any(t["id"] == nid for f in self.rt.snapshot()["rail"]["items"] for t in f.get("items", [])))

    def test_forget_only_ever_deletes_a_known_network_file(self):
        victim = os.path.join(self.tmp.name, "settings.json")
        with open(victim, "w", encoding="utf-8") as fh:
            fh.write("{}")
        os.makedirs(os.path.join(self.tmp.name, "irc"), exist_ok=True)
        for bad in (victim[:-5], "../settings", "../../settings", "irc-x-1-zzzzzz", "", None, 7):
            self.rt.handle_message({"cmd": "forget_irc", "network": bad})
            self.rt.handle_message({"cmd": "disconnect_irc", "network": bad, "forget": True})
        self.assertTrue(os.path.exists(victim), "a made-up id must never reach the disk")
        self.assertTrue(os.path.exists(os.path.join(self.tmp.name, "state.json")))

    def test_a_bad_port_is_a_form_error_not_a_crash(self):
        for server, port in (("localhost:100000", None), ("localhost", "abc"), ("localhost:0", None)):
            self.rt.receive(json.dumps({"from": "irc", "message": {"cmd": "connect_irc", "server": server, "port": port, "tls": False, "nick": "fabien"}}).encode())
            self.assertIn("port between 1 and 65535", self.rt.snapshot()["irc_form"]["error"])
        self.assertEqual(self.rt.ircs.nets, {})

    def test_a_command_that_raises_leaves_the_provider_running(self):
        def boom(*_args):
            raise RuntimeError("bug")
        real, self.rt.handle_message = self.rt.handle_message, boom
        try:
            self.rt.receive(json.dumps({"from": "feed", "message": {"cmd": "send_message", "text": "x"}}).encode())
        finally:
            self.rt.handle_message = real
        self.assertIn("could not do that", self.rt.snapshot()["toast"]["text"])

    def test_a_plugin_signs_in_beside_irc_and_stops_when_left(self):
        from test_plugins import HELLO, ME, ROOMS
        self.connect(f"127.0.0.1:{self.libera.port}", "#moonframe")
        self.assertTrue(pump(self.rt, lambda: self.rt.irc.status == "online"))

        def event(ev):
            self.rt.handle_message({"cmd": "backend_event", "backend": "acme", "event": ev}, "backends")
        event(dict(HELLO))
        self.rt.handle_message({"cmd": "backend_signing_in", "backend": "acme"}, "backends")
        event({"ev": "status", "state": "live", "user_id": ME, "server": "https://example.org"})
        event({"ev": "rooms", "rooms": ROOMS})
        self.rt.step()
        self.assertEqual(self.rt.active_backend, "acme")
        self.assertEqual(self.rt.ircs.nets[self.libera_id].status, "online", "a plug-in signing in keeps IRC open")
        ids = [t["id"] for f in self.rt.snapshot()["rail"]["items"] for t in f.get("items", [])]
        self.assertIn("acme", ids)
        self.assertIn(self.libera_id, ids)

        # Plug-ins run only while on screen: going back to IRC stops it, session kept.
        self.rt.handle_message({"cmd": "select_workspace", "workspace_id": self.libera_id})
        self.assertEqual(self.rt.active_backend, "irc")
        self.assertFalse(self.rt.plugins.known("acme").connected)

    def test_saved_networks_reopen_beside_a_configured_campfire(self):
        os.makedirs(os.path.join(self.tmp.name, "irc"), exist_ok=True)
        with open(os.path.join(self.tmp.name, "irc", self.ircnet_id + ".json"), "w", encoding="utf-8") as fh:
            json.dump({"host": "localhost", "port": self.ircnet.port, "tls": False, "nick": "fabien", "channels": ["#linux.fr"]}, fh)
        self.rt.close()
        old = os.environ.get("CHORUS_CAMPFIRE_URL")
        os.environ["CHORUS_CAMPFIRE_URL"] = "http://127.0.0.1:1"  # fails to connect: still restore IRC
        try:
            self.rt = self.runtime()
        finally:
            if old is None:
                os.environ.pop("CHORUS_CAMPFIRE_URL", None)
            else:
                os.environ["CHORUS_CAMPFIRE_URL"] = old
        self.assertIn(self.ircnet_id, self.rt.ircs.nets)

    def test_a_plugin_inbox_row_opens_its_conversation(self):
        from test_plugins import HELLO, ME, ROOMS

        def event(ev):
            self.rt.handle_message({"cmd": "backend_event", "backend": "acme", "event": ev}, "backends")
        event(dict(HELLO))
        self.rt.handle_message({"cmd": "backend_signing_in", "backend": "acme"}, "backends")
        event({"ev": "status", "state": "live", "user_id": ME, "server": "https://example.org"})
        event({"ev": "rooms", "rooms": ROOMS})
        self.rt.step()
        row = next(r for r in self.rt.snapshot()["inbox"] if r["connection"] == "acme")
        self.rt.handle_message({"cmd": "open_inbox"})
        self.rt.handle_message({"cmd": "inbox_open", "connection": "acme", "channel_id": row["channel_id"]})
        snap = self.rt.snapshot()
        self.assertEqual(snap["backend"], "acme")
        self.assertEqual(snap["channel_id"], row["channel_id"])
        self.assertEqual(snap["channel"]["name"], row["name"])

    def test_inbox_badge_counts_beyond_the_rows_shown(self):
        self.both()
        self.libera.state.bot_line("maya", "PRIVMSG fabien :one")
        self.ircnet.state.bot_line("toto", "PRIVMSG fabien :two")
        self.assertTrue(pump(self.rt, lambda: {"maya", "toto"} <= {r["name"] for r in self.rt.snapshot()["inbox"]}))
        unread = self.rt.snapshot()["rail"]["inbox"]["count"]
        old, workspaces.INBOX_LIMIT = workspaces.INBOX_LIMIT, 1
        try:
            snap = self.rt.snapshot()
            self.assertEqual(len(snap["inbox"]), 1)
            self.assertEqual(snap["rail"]["inbox"]["count"], unread)
        finally:
            workspaces.INBOX_LIMIT = old


if __name__ == "__main__":
    unittest.main()
