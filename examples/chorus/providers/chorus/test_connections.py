#!/usr/bin/env python3
"""Several connections at once: IRC networks beside Demo, the rail, and the Inbox."""

import json
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from chorus import Runtime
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
        self.assertEqual(rail["selected"], "irc-localhost")
        self.assertIsNotNone(rail["inbox"])

        self.rt.handle_message({"cmd": "select_workspace", "workspace_id": "irc-127-0-0-1"})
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
        self.assertEqual(self.rt.ircs.active_id, "irc-localhost")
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
        self.rt.handle_message({"cmd": "disconnect_irc", "network": "irc-localhost"})
        self.assertEqual(list(self.rt.ircs.nets), ["irc-127-0-0-1"])
        self.assertEqual(self.rt.snapshot()["backend"], "irc")
        self.assertEqual(self.rt.snapshot()["irc"]["network"], "Libera.Chat")

    def test_networks_come_back_after_a_restart_and_the_old_file_migrates(self):
        legacy = os.path.join(self.tmp.name, "irc.json")
        with open(legacy, "w", encoding="utf-8") as fh:
            json.dump({"host": "localhost", "port": self.ircnet.port, "tls": False, "nick": "fabien", "channels": ["#linux.fr"]}, fh)
        self.rt.close()
        self.rt = self.runtime()
        self.assertFalse(os.path.exists(legacy))
        self.assertTrue(pump(self.rt, lambda: "irc-localhost" in self.rt.ircs.nets and self.rt.ircs.nets["irc-localhost"].status == "online"))
        self.assertEqual(self.rt.snapshot()["backend"], "demo", "a restored network waits on the rail")

    def test_add_network_dialog_starts_blank_but_keeps_your_nick(self):
        self.both()
        self.rt.handle_message({"cmd": "open_modal", "modal": "irc", "fresh": True})
        irc = self.rt.snapshot()["irc"]
        self.assertEqual(irc["server"], "")
        self.assertEqual(irc["nick"], "fabien")
        self.rt.handle_message({"cmd": "close_modal"})
        self.assertNotEqual(self.rt.snapshot()["irc"]["server"], "")


if __name__ == "__main__":
    unittest.main()
