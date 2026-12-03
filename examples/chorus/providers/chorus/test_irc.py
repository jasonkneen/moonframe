#!/usr/bin/env python3
"""Unit tests and mock-server integration tests for Chorus's IRC backend.

`IrcNetworkTests` runs once per profile in `mock_irc_server.PROFILES` (IRCnet,
Libera.Chat, OFTC, EFnet, Undernet, QuakeNet, DALnet, UnrealIRCd, InspIRCd).
Live checks against the real networks are in `test_irc_live.py`.
"""

import json
import os
import sys
import tempfile
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import irc_backend
from chorus import Runtime
from irc_backend import parse_server, split_channels
from irc_networks import network_id
from irc_client import MAX_OUT_QUEUE, MAX_RX_LINE_BYTES, WANTED_CAPS
from irc_state import CHANNEL_LIMIT, MEMBER_LIMIT, ensure_member, tracked_channel_count
from irc_protocol import (
    MAX_LINE_BYTES,
    apply_isupport,
    casefold,
    decode_line,
    default_isupport,
    format_line,
    irc_to_markdown,
    mentions_nick,
    parse_ctcp,
    parse_line,
    split_names_entry,
    split_text,
)
from mock_irc_server import PROFILES, MockIrcServer


class TestIrcProtocol(unittest.TestCase):
    def test_parse_line_with_tags_source_and_trailing(self):
        msg = parse_line("@time=2026-12-02T10:00:00.000Z;msgid=abc;+draft/react=\\:)\\s :maya!m@host PRIVMSG #chorus :hello: world ")
        self.assertEqual(msg.command, "PRIVMSG")
        self.assertEqual(msg.params, ["#chorus", "hello: world "])
        self.assertEqual((msg.nick, msg.user, msg.host), ("maya", "m@host".split("@")[0], "host"))
        self.assertEqual(msg.tags["msgid"], "abc")
        self.assertEqual(msg.tags["+draft/react"], ";) ")

    def test_parse_line_numerics_and_bare_server_source(self):
        msg = parse_line(":irc.example.net 005 me PREFIX=(ov)@+ CHANTYPES=#& :are supported")
        self.assertEqual(msg.command, "005")
        self.assertEqual(msg.nick, "irc.example.net")
        self.assertEqual(msg.user, "")
        self.assertIsNone(parse_line("   "))
        self.assertEqual(parse_line("PING :abc").params, ["abc"])

    def test_format_line_trailing_and_injection(self):
        self.assertEqual(format_line("PRIVMSG", "#c", "hi there"), "PRIVMSG #c :hi there")
        self.assertEqual(format_line("NICK", "me"), "NICK me")
        self.assertEqual(format_line("PRIVMSG", "#c", ":)"), "PRIVMSG #c ::)")
        self.assertEqual(format_line("PRIVMSG", "#c", "a\r\nQUIT"), "PRIVMSG #c :a  QUIT")
        self.assertEqual(format_line("TAGMSG", "#c", tags={"+typing": "active"}), "@+typing=active TAGMSG #c")

    def test_casemapping(self):
        self.assertEqual(casefold("Nick[A]\\~", "rfc1459"), "nick{a}|^")
        self.assertEqual(casefold("Nick[A]\\~", "strict-rfc1459"), "nick{a}|~")
        self.assertEqual(casefold("Nick[A]", "ascii"), "nick[a]")

    def test_isupport_and_names(self):
        isupport = apply_isupport(default_isupport(), ["me", "PREFIX=(qaohv)~&@%+", "CASEMAPPING=ascii", "NICKLEN=30", "NETWORK=Test\\x20Net", "are supported"])
        self.assertEqual(isupport["PREFIX"], ("qaohv", "~&@%+"))
        self.assertEqual(isupport["CASEMAPPING"], "ascii")
        self.assertEqual(isupport["NICKLEN"], 30)
        self.assertEqual(isupport["NETWORK"], "Test Net")
        self.assertEqual(split_names_entry("@+maya!m@host", "~&@%+"), ("@+", "maya"))
        self.assertEqual(split_names_entry("kenji", "@+"), ("", "kenji"))

    def test_malformed_isupport_keeps_defaults(self):
        isupport = apply_isupport(default_isupport(), ["me", "CHANTYPES", "NETWORK=", "PREFIX", "CHANMODES", "are supported"])
        self.assertEqual(isupport["CHANTYPES"], "#&")
        self.assertEqual(isupport["PREFIX"], ("ov", "@+"))
        self.assertEqual(isupport["NETWORK"], "")
        self.assertNotIn("CHANMODES", isupport)

    def test_formatting_ctcp_and_mentions(self):
        self.assertEqual(irc_to_markdown("\x02bold\x02 \x1ditalic\x1d \x0304,01red\x03 plain"), "**bold** _italic_ red plain")
        self.assertEqual(irc_to_markdown("\x02unclosed"), "**unclosed**")
        self.assertEqual(parse_ctcp("\x01ACTION waves\x01"), ("ACTION", "waves"))
        self.assertIsNone(parse_ctcp("plain"))
        self.assertTrue(mentions_nick("fabien: ping", "Fabien"))
        self.assertTrue(mentions_nick("hey [fabien]?", "fabien"))
        self.assertFalse(mentions_nick("fabienne said hi", "fabien"))

    def test_decode_falls_back_to_latin1(self):
        self.assertEqual(decode_line("café".encode("utf-8")), "café")
        self.assertEqual(decode_line("café".encode("latin-1")), "café")

    def test_split_text_is_utf8_safe_and_prefers_spaces(self):
        text = ("héllo wörld " * 80).strip()
        chunks = split_text(text, 100)
        self.assertTrue(all(len(c.encode("utf-8")) <= 100 for c in chunks))
        self.assertEqual(" ".join(chunks), text)
        self.assertEqual(split_text("one\ntwo\r\n\nthree", 400), ["one", "two", "three"])
        self.assertTrue(all(len(c.encode()) <= 10 for c in split_text("ééééééééééééééé", 10)))

    def test_parse_server_and_channels(self):
        self.assertEqual(parse_server("irc.libera.chat"), ("irc.libera.chat", 6697, True))
        self.assertEqual(parse_server("irc.ircnet.com:6667", tls=False), ("irc.ircnet.com", 6667, False))
        self.assertEqual(parse_server("ircs://irc.oftc.net"), ("irc.oftc.net", 6697, True))
        self.assertEqual(parse_server("irc://open.ircnet.net"), ("open.ircnet.net", 6667, False))
        self.assertEqual(parse_server("irc.efnet.org:+9999", tls=False), ("irc.efnet.org", 9999, True))
        self.assertEqual(split_channels("chorus, #moonframe &local !abc"), ["#chorus", "#moonframe", "&local", "!abc"])


def pump(rt, cond, timeout=6.0):
    end = time.time() + timeout
    while time.time() < end:
        rt.step()
        if cond():
            return True
        time.sleep(0.02)
    rt.step()
    return bool(cond())


class IrcHarness:
    """A mock server with bot `maya` opping `#chorus`, and a Chorus runtime."""

    PROFILE = "libera"

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.server = MockIrcServer(self.PROFILE).__enter__()
        self.state = self.server.state
        self.state.add_bot("maya", ["#chorus"], op=True)
        self.state.channels["#chorus"]["topic"] = "Chorus on IRC"
        self.rt = Runtime(
            state_file=os.path.join(self.tmp.name, "state.json"),
            campfire_file=os.path.join(self.tmp.name, "campfire.json"),
            irc_file=os.path.join(self.tmp.name, "irc.json"),
        )
        self.rt.load()
        self._delays = irc_backend.RECONNECT_DELAYS
        irc_backend.RECONNECT_DELAYS = (0.1,)

    def tearDown(self):
        irc_backend.RECONNECT_DELAYS = self._delays
        self.rt.close()
        self.server.__exit__(None, None, None)
        self.tmp.cleanup()

    @property
    def caps(self):
        return {c.split("=")[0] for c in (PROFILES[self.PROFILE].get("cap") or [])}

    def connect(self, nick="fabien", channels="#chorus", **extra):
        msg = {"cmd": "connect_irc", "server": f"127.0.0.1:{self.server.port}", "tls": False, "nick": nick, "channels": channels}
        msg.update(extra)
        self.rt.handle_message(msg)

    def connect_and_join(self, nick="fabien"):
        self.connect(nick)
        self.assertTrue(pump(self.rt, lambda: self.snap()["channel_id"] == "#chorus" and self.channel_members()), self.server_log())

    def snap(self):
        return self.rt.snapshot()

    def channel_members(self):
        return {m["name"]: m for m in self.snap()["members"]}

    def bodies(self, cid="#chorus"):
        return [m.get("body") for m in self.rt.irc.store["messages"].get(cid, []) if m.get("entry") == "message"]

    def server_log(self):
        rows = self.rt.irc.store["messages"].get("*server", [])
        return "\n".join(" ".join(p.get("text", p.get("tag", "")) for p in r.get("parts", [])) for r in rows)

    def bot_saw(self, nick, needle):
        return lambda: any(needle in line for line in self.state.bot(nick).received)


class IrcNetworkTests(IrcHarness):
    """Mixed into one TestCase per mock network profile (see bottom of file)."""

    def test_registers_joins_and_lists_members(self):
        self.connect_and_join()
        snap = self.snap()
        self.assertEqual(snap["backend"], "irc")
        self.assertEqual(snap["irc"]["status"], "online")
        self.assertEqual(snap["irc"]["network"], PROFILES[self.PROFILE]["network"])
        self.assertEqual(snap["channel"]["topic"], "Chorus on IRC")
        members = self.channel_members()
        self.assertEqual(set(members), {"maya", "fabien"})
        self.assertEqual(members["maya"]["group"], "Operators")
        self.assertEqual(members["maya"]["badge"], "@")
        self.assertIn("Message of the Day", self.server_log())
        self.assertNotIn('"_members"', json.dumps(snap), "private buffer fields stay out of the snapshot")
        self.assertLessEqual(self.rt.irc.conn.caps, self.caps)
        if not self.caps:
            self.assertEqual(self.rt.irc.conn.caps, set(), "servers without CAP still register")

    def test_send_receive_and_mentions(self):
        self.connect_and_join()
        self.rt.handle_message({"cmd": "send_message", "text": "hello **all**"})
        self.assertTrue(pump(self.rt, self.bot_saw("maya", "PRIVMSG #chorus :hello **all**")))
        self.assertTrue(pump(self.rt, lambda: "hello **all**" in self.bodies()))
        time.sleep(0.2)
        self.rt.step()
        self.assertEqual(self.bodies().count("hello **all**"), 1, "echo-message must not duplicate our line")

        self.rt.handle_message({"cmd": "open_channel", "channel_id": "*server"})
        self.state.bot_line("maya", "PRIVMSG #chorus :fabien: \x02ship it\x02?")
        self.assertTrue(pump(self.rt, lambda: "fabien: **ship it**?" in self.bodies()))
        ch = self.rt.irc.store["channels"]["#chorus"]
        self.assertTrue(ch["unread"])
        self.assertEqual(ch["mentions"], 1)
        self.assertEqual(self.snap()["activity"][0]["actor"], "maya")
        self.rt.handle_message({"cmd": "activity_jump", "id": self.snap()["activity"][0]["id"]})
        self.assertEqual(self.snap()["channel_id"], "#chorus")
        self.assertEqual(self.rt.irc.store["channels"]["#chorus"]["mentions"], 0)

    def test_taken_nick_falls_back(self):
        self.state.add_bot("fabien", ["#elsewhere"])
        self.connect_and_join()
        self.assertEqual(self.snap()["irc"]["nick"], "fabien_")
        self.assertIn("fabien_", self.channel_members())

    def test_private_messages_actions_and_ctcp(self):
        self.connect_and_join()
        self.state.bot_line("maya", "PRIVMSG fabien :psst")
        self.assertTrue(pump(self.rt, lambda: "@maya" in self.rt.irc.store["channels"]))
        self.assertIn("maya", [d["name"] for d in self.snap()["dms"]])
        self.rt.handle_message({"cmd": "open_channel", "channel_id": "@maya"})
        self.rt.handle_message({"cmd": "send_message", "text": "/me waves"})
        self.assertTrue(pump(self.rt, self.bot_saw("maya", "PRIVMSG maya :\x01ACTION waves\x01")))
        self.assertTrue(pump(self.rt, lambda: "_waves_" in self.bodies("@maya")))
        self.state.bot_line("maya", "PRIVMSG fabien :\x01VERSION\x01")
        self.assertTrue(pump(self.rt, self.bot_saw("maya", "NOTICE maya :\x01VERSION Chorus")))

    def test_slash_commands(self):
        self.connect_and_join()
        self.rt.handle_message({"cmd": "send_message", "text": "/join #second"})
        self.assertTrue(pump(self.rt, lambda: self.snap()["channel_id"] == "#second"))
        self.rt.handle_message({"cmd": "send_message", "text": "/topic Fresh topic"})
        self.assertTrue(pump(self.rt, lambda: self.snap()["channel"]["topic"] == "Fresh topic"))
        self.rt.handle_message({"cmd": "send_message", "text": "/part"})
        self.assertTrue(pump(self.rt, lambda: not self.rt.irc.store["channels"]["#second"]["joined"]))
        self.assertNotIn("#second", [c["id"] for c in self.snap()["channels"]])
        self.rt.handle_message({"cmd": "send_message", "text": "/nick fab2"})
        self.assertTrue(pump(self.rt, lambda: self.snap()["irc"]["nick"] == "fab2"))
        self.assertEqual(self.snap()["self"]["name"], "fab2")
        self.rt.handle_message({"cmd": "send_message", "text": "/msg maya hi from slash"})
        self.assertTrue(pump(self.rt, self.bot_saw("maya", "PRIVMSG maya :hi from slash")))

    def test_long_messages_are_split_under_the_line_limit(self):
        self.connect_and_join()
        text = " ".join(f"word{i}" for i in range(300))
        self.rt.handle_message({"cmd": "send_message", "text": text})
        got = lambda: [ln for ln in self.state.bot("maya").received if " PRIVMSG #chorus :" in ln]
        self.assertTrue(pump(self.rt, lambda: " ".join(ln.split(" :", 1)[1] for ln in got()) == text, timeout=10))
        self.assertGreater(len(got()), 1)
        self.assertTrue(all(len(ln.encode()) + 2 <= MAX_LINE_BYTES for ln in got()))

    def test_case_insensitive_channel_names(self):
        self.connect_and_join()
        self.state.bot_line("maya", "PRIVMSG #CHORUS :shouting the channel name")
        self.assertTrue(pump(self.rt, lambda: "shouting the channel name" in self.bodies()))
        self.assertNotIn("#CHORUS", self.rt.irc.store["channels"])

    def test_member_modes_and_quits(self):
        self.connect_and_join()
        self.state.add_bot("kenji", ["#chorus"])
        self.assertTrue(pump(self.rt, lambda: "kenji" in self.channel_members()))
        self.state.bot_line("maya", "MODE #chorus +v kenji")
        self.assertTrue(pump(self.rt, lambda: self.channel_members()["kenji"]["group"] == "Voiced"))
        self.state.quit(self.state.bot("kenji"), "bye")
        self.assertTrue(pump(self.rt, lambda: "kenji" not in self.channel_members()))

    def test_reconnects_and_rejoins_after_a_drop(self):
        self.connect_and_join()
        self.state.bot_line("maya", "PRIVMSG #chorus :before the drop")
        self.assertTrue(pump(self.rt, lambda: "before the drop" in self.bodies()))
        self.state.drop_clients()
        self.assertTrue(pump(self.rt, lambda: self.rt.irc.status != "online"))
        self.assertTrue(pump(self.rt, lambda: self.rt.irc.status == "online" and "fabien" in self.channel_members(), timeout=8), self.server_log())
        self.assertIn("before the drop", self.bodies())
        self.assertEqual(self.snap()["backend"], "irc")

    def test_channel_browser_lists_and_joins(self):
        self.state.add_bot("kenji", ["#rust", "#python"])
        self.connect_and_join()
        self.rt.handle_message({"cmd": "set_view", "view": "browser"})
        self.assertTrue(pump(self.rt, lambda: {"rust", "python"} <= {c["name"] for c in self.snap()["browser_channels"]}))
        self.rt.handle_message({"cmd": "join_channel", "channel_id": "#rust"})
        self.assertTrue(pump(self.rt, lambda: self.snap()["channel_id"] == "#rust" and "kenji" in self.channel_members()))

    def test_account_login(self):
        self.connect(account="chorus", password="hunter2")
        self.assertTrue(pump(self.rt, lambda: self.rt.irc.status == "online"), self.server_log())
        if "sasl" in self.caps:
            self.assertTrue(self.snap()["irc"]["sasl"])
        else:
            self.assertIn("did not send your password", self.snap()["toast"]["text"])
        self.assertFalse(any("hunter2" in ln for ln in self.state.lines_from_clients if not ln.startswith("AUTHENTICATE")),
                         "the password only ever travels inside SASL")
        with open(os.path.join(self.tmp.name, "irc", network_id("127.0.0.1", self.server.port) + ".json"), encoding="utf-8") as fh:
            saved = fh.read()
        self.assertNotIn("hunter2", saved)

    def test_failed_login_returns_to_demo_with_the_reason(self):
        if "sasl" in self.caps:
            self.connect(account="chorus", password="wrong")
            expected = "SASL"
        else:
            self.state.server_password = "letmein"
            self.connect(password="wrong")
            expected = "password"
        self.assertTrue(pump(self.rt, lambda: self.rt.active_backend == "demo" and self.rt.active_modal == "irc"))
        self.assertIn(expected, self.snap()["irc_form"]["error"])

    def test_typing_and_reactions_follow_message_tags(self):
        self.connect_and_join()
        self.state.bot_line("maya", "PRIVMSG #chorus :react to me")
        self.assertTrue(pump(self.rt, lambda: "react to me" in self.bodies()))
        mid = next(m["id"] for m in self.rt.irc.store["messages"]["#chorus"] if m.get("body") == "react to me")
        self.rt.handle_message({"cmd": "toggle_reaction", "channel_id": "#chorus", "message_id": mid, "emoji": "🚀"})
        if "message-tags" not in self.caps:
            self.assertIn("does not support reactions", self.snap()["toast"]["text"])
            return
        self.state.bot("maya").caps.add("message-tags")
        self.assertTrue(pump(self.rt, lambda: self.snap()["messages"] and any(r["emoji"] == "🚀" for m in self.snap()["messages"] if m["id"] == mid for r in m["reactions"])))
        self.state.bot_line("maya", "@+typing=active TAGMSG #chorus")
        self.assertTrue(pump(self.rt, lambda: self.snap()["typing"] == ["maya"]))


class TestIrcRuntime(IrcHarness, unittest.TestCase):
    """Runtime behaviour that does not depend on the server's software."""

    def test_saved_network_fills_untouched_fields_and_password_is_asked_again(self):
        self.connect_and_join()
        self.rt.handle_message({"cmd": "disconnect_irc"})
        self.assertEqual(self.rt.active_backend, "demo")
        self.assertTrue(self.snap()["irc"]["has_saved_session"])
        self.rt.handle_message({"cmd": "connect_irc"})
        self.assertTrue(pump(self.rt, lambda: self.snap()["channel_id"] == "#chorus" and self.rt.irc.status == "online"))
        self.assertEqual(self.snap()["irc"]["nick"], "fabien")

        self.rt.handle_message({"cmd": "disconnect_irc"})
        self.rt.irc.saved["account"] = "chorus"
        self.rt.handle_message({"cmd": "switch_backend", "backend": "irc"})
        self.assertEqual(self.rt.active_modal, "irc", "an account needs its password typed again")
        self.rt.handle_message({"cmd": "connect_irc", "use_account": False})
        self.assertTrue(pump(self.rt, lambda: self.rt.irc.status == "online"))

    def test_server_log_buffer_rejects_plain_text_and_explains(self):
        self.connect_and_join()
        self.rt.handle_message({"cmd": "open_channel", "channel_id": "*server"})
        self.rt.handle_message({"cmd": "send_message", "text": "hello?"})
        self.assertIn("/join", self.snap()["toast"]["text"])

    def test_credentials_never_cross_a_plain_text_link(self):
        self.rt.handle_message({"cmd": "connect_irc", "server": "irc.example.org:6667", "tls": False, "nick": "fabien", "account": "chorus", "password": "hunter2"})
        self.assertEqual(self.rt.active_backend, "demo")
        self.assertIn("needs TLS", self.snap()["irc_form"]["error"])

    def test_unprompted_authenticate_gets_no_password(self):
        self.connect_and_join()
        conn = self.rt.irc.conn
        conn.config.sasl_account, conn.config.sasl_password = "chorus", "hunter2"
        self.state.lines_from_clients.clear()
        for c in self.state.real_clients():
            c.send("AUTHENTICATE +")
        time.sleep(0.5)
        self.assertFalse(any(ln.startswith("AUTHENTICATE") for ln in self.state.lines_from_clients))

    def test_a_line_that_breaks_a_handler_is_dropped_not_fatal(self):
        self.connect_and_join()
        self.rt.irc.conn.isupport["PREFIX"] = None  # a handler now raises on every message
        self.state.bot_line("maya", "PRIVMSG #chorus :boom")
        self.assertTrue(pump(self.rt, lambda: "could not handle" in self.server_log()))
        self.rt.irc.conn.isupport["PREFIX"] = ("ov", "@+")
        self.state.bot_line("maya", "PRIVMSG #chorus :still alive")
        self.assertTrue(pump(self.rt, lambda: "still alive" in self.bodies()))

    def test_unreachable_server_reports_and_returns_to_demo(self):
        self.rt.handle_message({"cmd": "connect_irc", "server": "127.0.0.1:1", "tls": False, "nick": "fabien"})
        self.assertTrue(pump(self.rt, lambda: self.rt.active_backend == "demo" and self.rt.active_modal == "irc"))
        self.assertIn("127.0.0.1:1", self.snap()["irc_form"]["error"])

    def test_disabled_account_sign_in_drops_password(self):
        self.connect(use_account=False, account="chorus", password="hunter2")
        self.assertTrue(pump(self.rt, lambda: self.rt.irc.status == "online"), self.server_log())
        self.assertIsNone(self.rt.irc.config.password)
        self.assertIsNone(self.rt.irc.config.sasl_password)
        self.assertFalse(any("PASS" in ln or "hunter2" in ln for ln in self.state.lines_from_clients))

    def test_oversized_line_without_newline_closes_connection(self):
        self.connect_and_join()
        for c in self.state.real_clients():
            with c.lock:
                c.wfile.write(b"A" * (MAX_RX_LINE_BYTES + 1024))
                c.wfile.flush()
        self.assertTrue(pump(self.rt, lambda: "oversized line" in self.server_log()))

    def test_nick_change_onto_existing_dm_preserves_both_histories(self):
        self.connect_and_join()
        self.state.bot_line("maya", "PRIVMSG fabien :first from maya")
        self.assertTrue(pump(self.rt, lambda: "first from maya" in self.bodies("@maya")))
        self.state.add_bot("kenji", ["#chorus"])
        self.state.bot_line("kenji", "PRIVMSG fabien :hello from kenji")
        self.assertTrue(pump(self.rt, lambda: "hello from kenji" in self.bodies("@kenji")))
        self.state.quit(self.state.bot("maya"), "bye")
        self.assertTrue(pump(self.rt, lambda: "maya" not in self.channel_members()))
        self.state.bot_line("kenji", "NICK maya")
        self.assertTrue(pump(self.rt, lambda: "@kenji" not in self.rt.irc.store["channels"]))
        self.assertIn("first from maya", self.bodies("@maya"))
        self.assertIn("hello from kenji", self.bodies("@maya"))

    def test_channel_browser_recovers_after_drop_mid_list(self):
        self.state.add_bot("kenji", ["#rust"])
        self.connect_and_join()
        self.rt.irc.listing = True
        self.state.drop_clients()
        self.assertTrue(pump(self.rt, lambda: self.rt.irc.status != "online"))
        self.assertFalse(self.rt.irc.listing)
        self.assertTrue(pump(self.rt, lambda: self.rt.irc.status == "online", timeout=8))
        self.rt.handle_message({"cmd": "set_view", "view": "browser"})
        self.assertTrue(pump(self.rt, lambda: "rust" in {c["name"] for c in self.snap()["browser_channels"]}))

    def test_parting_last_channel_does_not_rejoin_or_resave_it(self):
        self.connect_and_join()
        self.rt.handle_message({"cmd": "send_message", "text": "/part"})
        self.assertTrue(pump(self.rt, lambda: not self.rt.irc.store["channels"]["#chorus"]["joined"]))
        with open(os.path.join(self.tmp.name, "irc", network_id("127.0.0.1", self.server.port) + ".json"), encoding="utf-8") as fh:
            saved = json.load(fh)
        self.assertEqual(saved["channels"], [])
        self.state.drop_clients()
        self.assertTrue(pump(self.rt, lambda: self.rt.irc.status != "online"))
        self.assertTrue(pump(self.rt, lambda: self.rt.irc.status == "online", timeout=8))
        time.sleep(0.2)
        self.rt.step()
        self.assertFalse(self.rt.irc.store["channels"]["#chorus"]["joined"])

    def test_msg_to_unjoined_channel_still_allows_join(self):
        self.state.add_bot("kenji", ["#other"])
        self.connect_and_join()
        self.rt.handle_message({"cmd": "send_message", "text": "/msg #other hi outside"})
        self.assertTrue(pump(self.rt, self.bot_saw("kenji", "PRIVMSG #other :hi outside")))
        self.assertFalse(self.rt.irc.store["channels"]["#other"]["joined"])
        self.assertNotIn("#other", [c["id"] for c in self.snap()["channels"]])
        self.rt.handle_message({"cmd": "send_message", "text": "/join #other"})
        self.assertTrue(pump(self.rt, lambda: self.snap()["channel_id"] == "#other" and "kenji" in self.channel_members()))

    def test_campfire_and_irc_stay_open_side_by_side(self):
        self.connect_and_join()
        self.rt.campfire.connect = lambda **kw: (setattr(self.rt.campfire, "connected", True) or True, None)
        self.rt.campfire._server_name = lambda: "test"
        self.rt.handle_message({"cmd": "connect_campfire", "url": "https://campfire.example"})
        self.assertEqual(self.rt.active_backend, "campfire")
        self.assertEqual(self.rt.ircs.nets[network_id("127.0.0.1", self.server.port)].status, "online", "connecting Campfire keeps IRC open")

        self.rt.handle_message({"cmd": "select_workspace", "workspace_id": network_id("127.0.0.1", self.server.port)})
        self.assertEqual(self.rt.active_backend, "irc")
        self.rt.handle_message({"cmd": "switch_backend", "backend": "campfire"})
        self.assertEqual(self.rt.active_backend, "campfire")
        self.assertTrue(self.rt.ircs.nets[network_id("127.0.0.1", self.server.port)].connected)

    def test_hostile_server_cannot_grow_channels_members_or_caps_without_bound(self):
        self.connect_and_join()
        conn = self.rt.irc.conn
        conn._handle(parse_line(":srv CAP * LS * :" + " ".join(f"vendor/cap{i}" for i in range(200))))
        self.assertLessEqual(len(conn._offered), len(WANTED_CAPS) + 1)

        for c in self.state.real_clients():
            for i in range(CHANNEL_LIMIT + 25):
                c.send(f":fabien!u@h JOIN #flood{i}")
        self.assertTrue(pump(self.rt, lambda: tracked_channel_count(self.rt.irc.store) == CHANNEL_LIMIT))
        time.sleep(0.1)
        self.rt.step()
        self.assertEqual(tracked_channel_count(self.rt.irc.store), CHANNEL_LIMIT)
        self.assertLessEqual(len(self.rt.irc.autojoin), CHANNEL_LIMIT)

        store = self.rt.irc.store
        for i in range(MEMBER_LIMIT + 50):
            ensure_member(store, f"ghost{i}", "rfc1459")
        self.assertLessEqual(len(store["members"]), MEMBER_LIMIT)
        self.assertIn(store["self_id"], store["members"])

    def test_ctcp_flood_and_channel_ctcp_stay_bounded(self):
        self.connect_and_join()
        conn = self.rt.irc.conn
        # Channel-wide CTCP requests must not trigger automatic replies.
        self.state.bot_line("maya", "PRIVMSG #chorus :\x01VERSION\x01")
        time.sleep(0.2)
        self.rt.step()
        self.assertFalse(any("NOTICE maya :\x01VERSION" in ln for ln in self.state.bot("maya").received))
        # Direct CTCP floods are throttled and the outgoing queue is bounded.
        for _ in range(MAX_OUT_QUEUE + 50):
            conn._reply_ctcp(parse_line(":maya!m@host PRIVMSG fabien :\x01VERSION\x01"))
        self.assertLessEqual(conn._out.qsize(), 1)
        for i in range(MAX_OUT_QUEUE + 50):
            conn.send("PRIVMSG", "#chorus", f"line {i}")
        self.assertLessEqual(conn._out.qsize(), MAX_OUT_QUEUE)

    def test_messages_for_unjoined_or_listed_channels_are_dropped(self):
        self.state.add_bot("kenji", ["#listed"])
        self.connect_and_join()
        self.rt.handle_message({"cmd": "set_view", "view": "browser"})
        self.assertTrue(pump(self.rt, lambda: "#listed" in self.rt.irc.store["channels"]))
        for c in self.state.real_clients():
            c.send(":kenji!u@h PRIVMSG #listed :unsolicited flood")
            c.send(":kenji!u@h PRIVMSG #neverjoined :also unsolicited")
        time.sleep(0.2)
        self.rt.step()
        self.assertEqual(self.bodies("#listed"), [])
        self.assertNotIn("#neverjoined", self.rt.irc.store["channels"])


for _name in PROFILES:
    _cls = type(f"Test{_name.capitalize()}", (IrcNetworkTests, unittest.TestCase), {"PROFILE": _name})
    globals()[_cls.__name__] = _cls
del _name, _cls


if __name__ == "__main__":
    unittest.main()
