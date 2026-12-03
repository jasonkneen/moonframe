#!/usr/bin/env python3
"""Live checks of Chorus's IRC backend against real public networks.

Off by default, since they need the internet and each network's goodwill. Run:

    CHORUS_IRC_LIVE=1 python3 -B test_irc_live.py             # every network
    CHORUS_IRC_LIVE=ircnet,libera python3 -B test_irc_live.py  # some of them

For each network two Chorus runtimes sign in with throwaway nicks, join a
fresh random channel, exchange a message both ways, and quit. Nothing else is
sent, and nothing is saved outside a temporary directory.
"""

import os
import random
import string
import sys
import tempfile
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from chorus import Runtime
from irc_protocol import casefold

NETWORKS = {
    # keep-sorted start
    "dalnet": ("irc.dal.net", 6667, False),  # some servers in its rotation lack TLS on 6697
    "efnet": ("irc.efnet.org", 6667, False),  # its TLS ports serve self-signed certificates
    "ircnet": ("open.ircnet.net", 6667, False),
    "libera": ("irc.libera.chat", 6697, True),
    "oftc": ("irc.oftc.net", 6697, True),
    "quakenet": ("irc.quakenet.org", 6667, False),
    "rizon": ("irc.rizon.net", 6697, True),
    "undernet": ("irc.undernet.org", 6667, False),
    # keep-sorted end
}

_SELECTED = os.environ.get("CHORUS_IRC_LIVE", "").strip().lower()
REGISTER_TIMEOUT = float(os.environ.get("CHORUS_IRC_LIVE_TIMEOUT", "120"))


def _wanted(name):
    if _SELECTED in ("1", "all", "yes", "true"):
        return True
    return name in {n.strip() for n in _SELECTED.split(",")}


def _token(n=5):
    return "".join(random.choice(string.ascii_lowercase) for _ in range(n))


def pump(rts, cond, timeout):
    end = time.time() + timeout
    while time.time() < end:
        for rt in rts:
            rt.step()
        if cond():
            return True
        time.sleep(0.1)
    return False


def server_log(rt):
    rows = rt.irc.store["messages"].get("*server", [])
    lines = [" ".join(p.get("text", p.get("tag", "")) for p in r.get("parts", [])) for r in rows]
    return "\n".join(lines[-25:])


def feed(rt, cid):
    rows = rt.irc.store["messages"].get(cid, [])
    return "\n".join(r.get("body") or " ".join(p.get("text", "") or "" for p in r.get("parts", [])) for r in rows)


class LiveNetworkTests:
    NETWORK = "libera"

    def setUp(self):
        if not _wanted(self.NETWORK):
            self.skipTest("set CHORUS_IRC_LIVE=1 (or a comma list of networks) to run live IRC tests")
        self.tmp = tempfile.TemporaryDirectory()
        self.rts = []

    def tearDown(self):
        for rt in getattr(self, "rts", []):
            rt.close()
        if hasattr(self, "tmp"):
            self.tmp.cleanup()

    def runtime(self, label):
        base = os.path.join(self.tmp.name, label)
        os.makedirs(base)
        rt = Runtime(
            state_file=os.path.join(base, "state.json"),
            campfire_file=os.path.join(base, "campfire.json"),
            irc_file=os.path.join(base, "irc.json"),
        )
        rt.load()
        self.rts.append(rt)
        return rt

    def test_two_clients_meet_in_a_fresh_channel(self):
        host, port, tls = NETWORKS[self.NETWORK]
        channel = f"#chorus-{_token(6)}"
        cid = channel.lower()
        a, b = self.runtime("a"), self.runtime("b")
        for rt, who in ((a, "a"), (b, "b")):
            rt.handle_message({
                "cmd": "connect_irc",
                "server": host,
                "port": port,
                "tls": tls,
                "nick": f"chr{who}{_token(4)}",
                "realname": "Chorus IRC backend test",
                "channels": channel,
            })
            # Stagger the two sign-ins; some networks throttle back-to-back connections.
            time.sleep(2)

        def ready(rt):
            return rt.irc.status == "online" and rt.irc.store["channels"].get(cid, {}).get("joined")

        for rt, who in ((a, "a"), (b, "b")):
            ok = pump([a, b], lambda: ready(rt), REGISTER_TIMEOUT)
            self.assertTrue(ok, f"{who} did not join {channel} on {host}: {rt.irc.error}\n{server_log(rt)}")

        nick_a, nick_b = a.irc.nick, b.irc.nick
        self.assertTrue(pump([a, b], lambda: nick_a in {m["name"] for m in b.snapshot()["members"]}, 30))

        a.handle_message({"cmd": "open_channel", "channel_id": cid})
        a.handle_message({"cmd": "send_message", "text": f"hello from {nick_a} ✓"})
        got = lambda: any(m.get("body") == f"hello from {nick_a} ✓" for m in b.irc.store["messages"].get(cid, []))
        self.assertTrue(pump([a, b], got, 30), f"{nick_b} never saw the message\n{feed(b, cid)}\n{nick_a} sent:\n{feed(a, cid)}\n{server_log(a)}")

        b.handle_message({"cmd": "open_channel", "channel_id": cid})
        b.handle_message({"cmd": "send_message", "text": f"/msg {nick_a} private hello"})
        dm = "@" + casefold(nick_b, a.irc.mapping)
        got_dm = lambda: any(m.get("body") == "private hello" for m in a.irc.store["messages"].get(dm, []))
        self.assertTrue(pump([a, b], got_dm, 30), f"{nick_a} never saw the private message\n{server_log(a)}")


for _name in NETWORKS:
    _cls = type(f"Live{_name.capitalize()}", (LiveNetworkTests, unittest.TestCase), {"NETWORK": _name})
    globals()[_cls.__name__] = _cls
del _name, _cls


if __name__ == "__main__":
    unittest.main()
