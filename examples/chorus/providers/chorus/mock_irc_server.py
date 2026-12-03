"""In-process IRC server for Chorus's tests, with profiles of popular networks.

Each profile reproduces the registration quirks of a network's server software
that a client has to cope with: no CAP at all (IRCnet's ircd 2.11, Undernet's
and QuakeNet's ircu, DALnet's bahamut), PING cookies that must be answered
before the welcome (ircu, UnrealIRCd), multi-line `CAP LS 302` (UnrealIRCd,
InspIRCd), SASL (Libera's Solanum, UnrealIRCd), five-rank PREFIX, `ascii` vs
`rfc1459` case mapping, short NICKLEN, and `NOTICE AUTH` lookups.
"""

import base64
import itertools
import socket
import socketserver
import threading
from datetime import datetime, timezone

from irc_protocol import casefold, format_line, parse_line

_V3 = ["away-notify", "chghost", "echo-message", "extended-join", "message-tags", "multi-prefix", "server-time"]

PROFILES = {
    # keep-sorted start
    "dalnet": {"software": "bahamut-2.2.2", "network": "DALnet", "cap": None, "isupport": ["PREFIX=(ov)@+", "CHANTYPES=#", "CASEMAPPING=ascii", "NICKLEN=30", "CHANMODES=b,k,l,ciLmMnOprRst"]},
    "efnet": {"software": "ircd-ratbox-3.0.10", "network": "EFnet", "cap": ["multi-prefix"], "isupport": ["PREFIX=(ov)@+", "CHANTYPES=&#", "CASEMAPPING=rfc1459", "NICKLEN=9", "CHANMODES=eIb,k,l,imnpstS"]},
    "inspircd": {"software": "InspIRCd-4", "network": "Inspire", "cap": _V3 + ["cap-notify", "userhost-in-names"], "cap_lines": 2, "isupport": ["PREFIX=(qaohv)~&@%+", "CHANTYPES=#", "CASEMAPPING=rfc1459", "NICKLEN=30", "CHANMODES=IXbeg,k,FHJLfjl,BCDKMNOPRSTcimnprstuz"]},
    "ircnet": {"software": "2.11.2p3", "network": "IRCnet", "cap": None, "auth_notice": True, "your_id": True, "isupport": ["PREFIX=(ov)@+", "CHANTYPES=#&!+", "CASEMAPPING=rfc1459", "NICKLEN=15", "CHANMODES=beIR,k,l,imnpstaqrzZ"]},
    "libera": {"software": "solanum-1.0-dev", "network": "Libera.Chat", "cap": _V3 + ["account-notify", "cap-notify", "sasl=PLAIN,EXTERNAL", "userhost-in-names"], "isupport": ["PREFIX=(ov)@+", "CHANTYPES=#", "CASEMAPPING=rfc1459", "NICKLEN=16", "CHANMODES=eIbq,k,flj,CFLMPQRScgimnprstuz"]},
    "oftc": {"software": "hybrid-7.2.2+oftc1.7.3", "network": "OFTC", "cap": ["multi-prefix"], "isupport": ["PREFIX=(ov)@+", "CHANTYPES=#", "CASEMAPPING=rfc1459", "NICKLEN=30", "CHANMODES=beI,k,l,cimnprstzMRS"]},
    "quakenet": {"software": "u2.10.12.10+snircd(1.3.4a)", "network": "QuakeNet", "cap": None, "auth_notice": True, "ping_cookie": True, "isupport": ["PREFIX=(ov)@+", "CHANTYPES=#&", "CASEMAPPING=rfc1459", "NICKLEN=15", "CHANMODES=b,k,l,imnpstrDducCNMT"]},
    "undernet": {"software": "u2.10.12.19", "network": "UnderNet", "cap": None, "auth_notice": True, "ping_cookie": True, "isupport": ["PREFIX=(ov)@+", "CHANTYPES=#&", "CASEMAPPING=rfc1459", "NICKLEN=12", "CHANMODES=b,AkU,l,imnpstrDdRcC"]},
    "unrealircd": {"software": "UnrealIRCd-6.1.8", "network": "Unreal", "cap": _V3 + ["sasl=PLAIN,EXTERNAL", "cap-notify"], "cap_lines": 2, "ping_cookie": True, "isupport": ["PREFIX=(qaohv)~&@%+", "CHANTYPES=#", "CASEMAPPING=ascii", "NICKLEN=30", "CHANMODES=beI,fkL,lFH,cdimnprstzCDGKMNOPQRSTVZ"]},
    # keep-sorted end
}

SERVER = "mock.irc.test"


class Client:
    def __init__(self, server, wfile=None):
        self.server = server
        self.wfile = wfile
        self.lock = threading.Lock()
        self.nick = None
        self.user = None
        self.realname = ""
        self.account = None
        self.caps = set()
        self.cap_pending = False
        self.cookie = None
        self.registered = False
        self.received = []  # every line sent to this client (bots keep them for assertions)
        self.closed = False

    @property
    def mask(self):
        return f"{self.nick}!{self.user or 'u'}@{'bot.test' if self.wfile is None else 'client.test'}"

    def send(self, line):
        self.received.append(line)
        if self.wfile is None or self.closed:
            return
        with self.lock:
            try:
                self.wfile.write(line.encode("utf-8") + b"\r\n")
                self.wfile.flush()
            except OSError:
                self.closed = True


class MockIrcState:
    def __init__(self, profile="libera"):
        self.profile_name = profile
        self.profile = PROFILES[profile]
        self.lock = threading.RLock()
        self.clients = {}  # folded nick -> Client
        self.conns = []
        self.channels = {}  # folded name -> {"name", "topic", "members": {folded nick: prefix string}}
        self.accounts = {"chorus": "hunter2"}
        self.server_password = None
        self.lines_from_clients = []
        self._msgid = itertools.count(1)
        self._cookie = itertools.count(4242)

    # -- profile helpers ------------------------------------------------------------------------

    @property
    def mapping(self):
        for tok in self.profile["isupport"]:
            if tok.startswith("CASEMAPPING="):
                return tok.split("=", 1)[1]
        return "rfc1459"

    @property
    def prefix(self):
        tok = next(t for t in self.profile["isupport"] if t.startswith("PREFIX="))
        modes, syms = tok[8:].split(")")
        return modes, syms

    @property
    def nicklen(self):
        tok = next((t for t in self.profile["isupport"] if t.startswith("NICKLEN=")), "NICKLEN=9")
        return int(tok.split("=")[1])

    def fold(self, name):
        return casefold(name, self.mapping)

    # -- test helpers ---------------------------------------------------------------------------

    def add_bot(self, nick, channels=(), op=False):
        bot = Client(self)
        bot.nick, bot.user, bot.registered = nick, "bot", True
        with self.lock:
            self.clients[self.fold(nick)] = bot
            for chan in channels:
                self._join(bot, chan, quiet=False)
                if op:
                    self.channels[self.fold(chan)]["members"][self.fold(nick)] = "@"
        return bot

    def bot(self, nick):
        return self.clients[self.fold(nick)]

    def bot_line(self, nick, line):
        """Have a bot send `line` as if it were a client."""
        with self.lock:
            self.dispatch(self.bot(nick), parse_line(line))

    def drop_clients(self):
        with self.lock:
            for conn in list(self.conns):
                conn.closed = True
                try:
                    conn.sock.shutdown(socket.SHUT_RDWR)
                except (OSError, AttributeError):
                    pass

    def real_clients(self):
        return [c for c in self.clients.values() if c.wfile is not None and not c.closed]

    # -- protocol -------------------------------------------------------------------------------

    def tags_for(self, client, msgid=None, extra=None):
        tags = {}
        if "server-time" in client.caps:
            tags["time"] = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000Z")
        if "message-tags" in client.caps:
            if msgid:
                tags["msgid"] = msgid
            tags.update(extra or {})
        return tags

    def reply(self, client, code, *params):
        client.send(f":{SERVER} " + format_line(code, client.nick or "*", *params))

    def relay(self, client, source, command, *params, msgid=None, extra=None):
        line = format_line(command, *params, tags=self.tags_for(client, msgid, extra))
        if line.startswith("@"):
            tag, rest = line.split(" ", 1)
            client.send(f"{tag} :{source} {rest}")
        else:
            client.send(f":{source} {line}")

    def handle_line(self, client, line):
        msg = parse_line(line)
        if msg is None:
            return
        with self.lock:
            self.lines_from_clients.append(line)
            self.dispatch(client, msg)

    def dispatch(self, c, msg):
        cmd = msg.command
        p = self.profile
        if cmd == "CAP":
            if p.get("cap") is None:
                self.reply(c, "421", "CAP", "Unknown command")
                return
            self._cap(c, msg)
        elif cmd == "PASS":
            c.password = msg.param(0)
        elif cmd == "AUTHENTICATE":
            self._authenticate(c, msg)
        elif cmd == "NICK":
            self._nick(c, msg.param(0))
        elif cmd == "USER":
            c.user, c.realname = msg.param(0), msg.trailing
            self._maybe_welcome(c)
        elif cmd == "PONG":
            if c.cookie and msg.trailing == c.cookie:
                c.cookie = None
                self._maybe_welcome(c)
        elif cmd == "PING":
            c.send(f":{SERVER} PONG {SERVER} :{msg.trailing}")
        elif not c.registered:
            self.reply(c, "451", "You have not registered")
        elif cmd == "JOIN":
            for name in msg.param(0).split(","):
                self._join(c, name)
        elif cmd == "PART":
            self._part(c, msg.param(0), msg.param(1))
        elif cmd in ("PRIVMSG", "NOTICE", "TAGMSG"):
            self._message(c, msg)
        elif cmd == "TOPIC":
            self._topic(c, msg)
        elif cmd == "LIST":
            self.reply(c, "321", "Channel", "Users  Name")
            for ch in self.channels.values():
                self.reply(c, "322", ch["name"], str(len(ch["members"])), ch["topic"])
            self.reply(c, "323", "End of /LIST")
        elif cmd == "MODE":
            self._mode(c, msg)
        elif cmd == "WHOIS":
            target = self.clients.get(self.fold(msg.param(0)))
            if target is None:
                self.reply(c, "401", msg.param(0), "No such nick/channel")
            else:
                self.reply(c, "311", target.nick, target.user, "client.test", "*", target.realname or "Bot")
            self.reply(c, "318", msg.param(0), "End of /WHOIS list.")
        elif cmd == "AWAY":
            self.reply(c, "306" if msg.params else "305", "away status changed")
        elif cmd == "QUIT":
            self.quit(c, msg.param(0) or "Quit")
        else:
            self.reply(c, "421", cmd, "Unknown command")

    def _cap(self, c, msg):
        sub = msg.param(0).upper()
        caps = self.profile["cap"]
        if sub == "LS":
            c.cap_pending = True
            lines = self.profile.get("cap_lines", 1) if msg.param(1) == "302" else 1
            size = max(1, (len(caps) + lines - 1) // lines)
            chunks = [caps[i:i + size] for i in range(0, len(caps), size)] or [[]]
            for idx, chunk in enumerate(chunks):
                more = ["*"] if idx < len(chunks) - 1 else []
                c.send(f":{SERVER} " + format_line("CAP", c.nick or "*", "LS", *more, " ".join(chunk) + " "))
        elif sub == "REQ":
            names = {x.split("=")[0] for x in caps}
            wanted = msg.trailing.split()
            if all(w.lstrip("-") in names for w in wanted):
                c.caps.update(w for w in wanted if not w.startswith("-"))
                c.send(f":{SERVER} " + format_line("CAP", c.nick or "*", "ACK", " ".join(wanted) + " "))
            else:
                c.send(f":{SERVER} " + format_line("CAP", c.nick or "*", "NAK", " ".join(wanted) + " "))
        elif sub == "END":
            c.cap_pending = False
            self._maybe_welcome(c)

    def _authenticate(self, c, msg):
        arg = msg.param(0)
        if arg == "PLAIN":
            c.send("AUTHENTICATE +")
            return
        try:
            _authz, account, password = base64.b64decode(arg).decode("utf-8").split("\0")
        except ValueError:
            self.reply(c, "904", "SASL authentication failed")
            return
        if self.accounts.get(account) == password:
            c.account = account
            self.reply(c, "900", c.mask, account, f"You are now logged in as {account}")
            self.reply(c, "903", "SASL authentication successful")
        else:
            self.reply(c, "904", "SASL authentication failed")

    def _nick(self, c, nick):
        folded = self.fold(nick)
        if not nick or len(nick) > self.nicklen or nick[0].isdigit():
            self.reply(c, "432", nick, "Erroneous Nickname")
            return
        owner = self.clients.get(folded)
        if owner is not None and owner is not c:
            self.reply(c, "433", nick, "Nickname is already in use")
            return
        old_mask = c.mask
        if c.nick:
            self.clients.pop(self.fold(c.nick), None)
        if c.registered:
            peers = {c} | {self.clients[m] for ch in self.channels.values() if self.fold(c.nick) in ch["members"] for m in ch["members"] if m in self.clients}
            for ch in self.channels.values():
                if self.fold(c.nick) in ch["members"]:
                    ch["members"][folded] = ch["members"].pop(self.fold(c.nick))
            for peer in peers:
                self.relay(peer, old_mask, "NICK", nick)
        c.nick = nick
        self.clients[folded] = c
        self._maybe_welcome(c)

    def _maybe_welcome(self, c):
        if c.registered or not c.nick or not c.user or c.cap_pending:
            return
        if self.server_password and getattr(c, "password", None) != self.server_password:
            self.reply(c, "464", "Password incorrect")
            c.send(f"ERROR :Closing Link: {c.nick} (Bad Password)")
            c.closed = True
            return
        if self.profile.get("ping_cookie") and c.cookie is None and not getattr(c, "ponged", False):
            c.cookie = str(next(self._cookie))
            c.ponged = True
            c.send(f"PING :{c.cookie}")
            return
        if c.cookie:
            return
        c.registered = True
        p = self.profile
        self.reply(c, "001", f"Welcome to the {p['network']} IRC Network {c.mask}")
        self.reply(c, "002", f"Your host is {SERVER}, running version {p['software']}")
        self.reply(c, "003", "This server was created today")
        self.reply(c, "004", SERVER, p["software"], "iosw", "biklmnopstv")
        if p.get("your_id"):
            self.reply(c, "042", "0PNXAAAAA", "your unique ID")
        tokens = p["isupport"] + [f"NETWORK={p['network']}"]
        for i in range(0, len(tokens), 3):
            c.send(f":{SERVER} " + format_line("005", c.nick, *tokens[i:i + 3], "are supported by this server"))
        self.reply(c, "375", f"- {SERVER} Message of the Day -")
        self.reply(c, "372", f"- Welcome to the mock {p['network']} server.")
        self.reply(c, "376", "End of /MOTD command.")

    def _members_of(self, folded_chan):
        ch = self.channels.get(folded_chan)
        return [self.clients[m] for m in ch["members"] if m in self.clients] if ch else []

    def _join(self, c, name, quiet=False):
        if not name or name[0] not in "#&!+":
            self.reply(c, "403", name, "No such channel")
            return
        key = self.fold(name)
        ch = self.channels.setdefault(key, {"name": name, "topic": "", "members": {}})
        first = not ch["members"]
        ch["members"][self.fold(c.nick)] = "@" if first else ""
        for member in self._members_of(key):
            if "extended-join" in member.caps:
                self.relay(member, c.mask, "JOIN", ch["name"], c.account or "*", c.realname or "Bot")
            else:
                self.relay(member, c.mask, "JOIN", ch["name"])
        if c.wfile is None:
            return
        if ch["topic"]:
            self.reply(c, "332", ch["name"], ch["topic"])
        self.reply(c, "353", "=", ch["name"], " ".join(self._names_entry(c, m, pre) for m, pre in ch["members"].items()))
        self.reply(c, "366", ch["name"], "End of /NAMES list.")

    def _names_entry(self, viewer, folded_nick, prefixes):
        _modes, syms = self.prefix
        ordered = "".join(s for s in syms if s in prefixes)
        shown = ordered if "multi-prefix" in viewer.caps else ordered[:1]
        return shown + self.clients[folded_nick].nick

    def _part(self, c, name, reason):
        key = self.fold(name)
        ch = self.channels.get(key)
        if ch is None or self.fold(c.nick) not in ch["members"]:
            self.reply(c, "442", name, "You're not on that channel")
            return
        for member in self._members_of(key):
            self.relay(member, c.mask, "PART", ch["name"], *([reason] if reason else []))
        ch["members"].pop(self.fold(c.nick), None)

    def _message(self, c, msg):
        target = msg.param(0)
        cmd = msg.command
        msgid = f"mock{next(self._msgid)}"
        extra = {k: v for k, v in msg.tags.items() if k.startswith("+")}
        text = [] if cmd == "TAGMSG" else [msg.param(1)]
        if target[:1] in "#&!+":
            key = self.fold(target)
            if key not in self.channels:
                self.reply(c, "403", target, "No such channel")
                return
            recipients = [m for m in self._members_of(key) if m is not c or "echo-message" in c.caps]
        else:
            peer = self.clients.get(self.fold(target))
            if peer is None:
                self.reply(c, "401", target, "No such nick/channel")
                return
            recipients = [peer] + ([c] if "echo-message" in c.caps and peer is not c else [])
        for r in recipients:
            if cmd == "TAGMSG" and "message-tags" not in r.caps:
                continue
            self.relay(r, c.mask, cmd, target, *text, msgid=msgid, extra=extra)

    def _topic(self, c, msg):
        key = self.fold(msg.param(0))
        ch = self.channels.get(key)
        if ch is None:
            self.reply(c, "403", msg.param(0), "No such channel")
            return
        if len(msg.params) < 2:
            self.reply(c, "332" if ch["topic"] else "331", ch["name"], ch["topic"] or "No topic is set")
            return
        ch["topic"] = msg.param(1)
        for member in self._members_of(key):
            self.relay(member, c.mask, "TOPIC", ch["name"], ch["topic"])

    def _mode(self, c, msg):
        key = self.fold(msg.param(0))
        ch = self.channels.get(key)
        if ch is None or len(msg.params) < 3:
            return
        modes, syms = self.prefix
        adding = msg.param(1).startswith("+")
        mode = msg.param(1).lstrip("+-")[:1]
        who = self.fold(msg.param(2))
        if mode in modes and who in ch["members"]:
            sym = syms[modes.index(mode)]
            current = ch["members"][who]
            if adding and sym not in current:
                ch["members"][who] = current + sym
            elif not adding:
                ch["members"][who] = current.replace(sym, "")
            for member in self._members_of(key):
                self.relay(member, c.mask, "MODE", ch["name"], msg.param(1), msg.param(2))

    def quit(self, c, reason):
        if not c.nick:
            return
        folded = self.fold(c.nick)
        peers = set()
        for ch in self.channels.values():
            if folded in ch["members"]:
                ch["members"].pop(folded)
                peers.update(self.clients[m] for m in ch["members"] if m in self.clients)
        for peer in peers:
            self.relay(peer, c.mask, "QUIT", reason)
        if self.clients.get(folded) is c:
            self.clients.pop(folded)


def make_handler(state):
    class Handler(socketserver.StreamRequestHandler):
        def handle(self):
            client = Client(state, self.wfile)
            client.sock = self.connection
            with state.lock:
                state.conns.append(client)
            if state.profile.get("auth_notice"):
                client.send(f":{SERVER} NOTICE AUTH :*** Looking up your hostname...")
            try:
                for raw in self.rfile:
                    if client.closed:
                        break
                    state.handle_line(client, raw.decode("utf-8", "replace").rstrip("\r\n"))
            except (OSError, ValueError):
                pass
            finally:
                client.closed = True
                with state.lock:
                    state.quit(client, "Connection closed")

    return Handler


class MockIrcServer(socketserver.ThreadingTCPServer):
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, profile="libera"):
        self.state = MockIrcState(profile)
        super().__init__(("127.0.0.1", 0), make_handler(self.state))
        self.thread = threading.Thread(target=self.serve_forever, daemon=True)

    @property
    def port(self):
        return self.server_address[1]

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *exc):
        self.state.drop_clients()
        self.shutdown()
        self.server_close()
