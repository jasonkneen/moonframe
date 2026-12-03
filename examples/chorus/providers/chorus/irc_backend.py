"""IRC backend for Chorus: one network at a time, mapped onto the Chorus store.

Lifecycle lives here (connect, reconnect with backoff, saved settings, status);
incoming lines are handled in `irc_events.py` and UI commands in
`irc_commands.py`. Settings saved to `irc.json` (mode 0600) never include a
password.
"""

import json
import os
import time

from irc_client import LOOPBACK_HOSTS, IrcConfig, IrcConnection
from irc_commands import handle_command
from irc_events import handle_event
from irc_protocol import casefold, is_channel
from irc_state import (
    CHANNEL_LIMIT,
    SERVER_BUFFER,
    add_system,
    decorate_snapshot,
    empty_store,
    ensure_member,
    ensure_server_buffer,
    workspace,
)

RECONNECT_DELAYS = (2, 5, 15, 30, 60)
DEFAULT_PORTS = {True: 6697, False: 6667}


def parse_server(text, tls=True, port=None):
    """`irc.libera.chat`, `irc.libera.chat:6697`, `ircs://host`, `irc://host:6667` -> (host, port, tls)."""
    raw = (text or "").strip()
    if raw.startswith("ircs://"):
        tls, raw = True, raw[7:]
    elif raw.startswith("irc://"):
        tls, raw = False, raw[6:]
    raw = raw.split("/", 1)[0]
    host, sep, maybe_port = raw.rpartition(":")
    if sep and maybe_port.lstrip("+").isdigit() and "]" not in maybe_port:
        if maybe_port.startswith("+"):
            tls = True
        port = int(maybe_port.lstrip("+"))
        raw = host
    raw = raw.strip("[]")
    try:
        port = int(port) if port not in (None, "") else DEFAULT_PORTS[bool(tls)]
    except (TypeError, ValueError):
        port = 0  # not a number: rejected by `valid_port`
    return raw, port, bool(tls)


def valid_port(port):
    return isinstance(port, int) and 1 <= port <= 65535


PORT_ERROR = "Enter a port between 1 and 65535, such as 6697"


def split_channels(text):
    if isinstance(text, (list, tuple)):
        items = text
    else:
        items = str(text or "").replace(",", " ").split()
    out = []
    for item in items:
        name = str(item).strip()
        if name and name[0] not in "#&!+":
            name = "#" + name
        if name and name not in out:
            out.append(name)
    return out


class IrcBackend:
    def __init__(self, config_path, on_wake=None, connection_factory=IrcConnection):
        self.config_path = config_path
        self._on_wake = on_wake
        self._factory = connection_factory
        self.conn = None
        self.config = None
        self.connected = False
        self.status = "offline"
        self.error = None
        self.ever_registered = False
        self.store = empty_store()
        self.autojoin = []
        self.listing = False
        self.list_fetched_at = 0.0
        self.names_pending = {}
        self.pending_focus = None
        self.typing_expires = {}
        self._reconnect_at = 0.0
        self._attempt = 0
        self._failure = None
        self._save_needed = False
        self.saved = self._load_saved()
        # False while another connection is on screen (set by the runtime each step).
        self.visible = True

    # -- status -----------------------------------------------------------------------------------

    @property
    def mapping(self):
        return (self.conn.isupport.get("CASEMAPPING") if self.conn else None) or "rfc1459"

    @property
    def isupport(self):
        return self.conn.isupport if self.conn else {}

    @property
    def nick(self):
        return self.conn.nick if self.conn else (self.config.nick if self.config else "")

    @property
    def network(self):
        net = self.isupport.get("NETWORK") if self.conn else ""
        return net or (self.config.host if self.config else "") or "IRC"

    def server_label(self):
        return self.network if self.config else (self.saved.get("host") or "IRC")

    def status_dict(self):
        cfg = self.config
        saved = self.saved
        return {
            "id": getattr(self, "net_id", ""),
            "connected": self.connected,
            "status": self.status,
            "error": self.error,
            "network": self.server_label(),
            "server": cfg.host if cfg else saved.get("host", ""),
            "port": cfg.port if cfg else saved.get("port", 6697),
            "tls": cfg.tls if cfg else saved.get("tls", True),
            "nick": self.nick or saved.get("nick", ""),
            "realname": cfg.realname if cfg else saved.get("realname", ""),
            "account": (cfg.sasl_account if cfg else saved.get("account")) or "",
            "channels": ", ".join(self.autojoin if cfg else saved.get("channels", [])),
            "sasl": bool(self.conn and self.conn.sasl_ok),
            "caps": sorted(self.conn.caps) if self.conn else [],
            "has_saved_session": bool(saved.get("host") and saved.get("nick")),
            "listing": self.listing,
        }

    def has_pending_work(self):
        return bool(self.typing_expires) or (self._reconnect_at > 0.0 and time.time() + 1.0 >= self._reconnect_at)

    def take_failure(self):
        failure, self._failure = self._failure, None
        return failure

    def snapshot_extras(self, snap):
        symbols = self.isupport.get("PREFIX", ("ov", "@+"))[1] if self.conn else "@+"
        return decorate_snapshot(snap, self.store, symbols)

    # -- saved settings -----------------------------------------------------------------------------

    def _load_saved(self):
        try:
            with open(self.config_path, encoding="utf-8") as fh:
                data = json.load(fh)
            return data if isinstance(data, dict) else {}
        except (OSError, ValueError):
            return {}

    def request_save(self):
        self._save_needed = True

    def settings(self):
        """What is saved for this network: never the password."""
        cfg = self.config
        return {
            "host": cfg.host,
            "port": cfg.port,
            "tls": cfg.tls,
            "nick": cfg.nick,
            "realname": cfg.realname,
            "account": cfg.sasl_account or "",
            "channels": list(self.autojoin[:CHANNEL_LIMIT]),
            "network": self.network,
        }

    def save(self):
        self._save_needed = False
        if self.config is None:
            return
        payload = self.settings()
        if payload == self.saved:
            return
        try:
            os.makedirs(os.path.dirname(self.config_path), exist_ok=True)
            tmp = self.config_path + ".tmp"
            fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
            with os.fdopen(fd, "w", encoding="utf-8") as fh:
                fh.write(json.dumps(payload, indent=2) + "\n")
            os.replace(tmp, self.config_path)
            self.saved = payload
        except OSError:
            pass

    def forget(self):
        self.saved = {}
        try:
            os.remove(self.config_path)
        except OSError:
            pass

    def joined_channel_names(self):
        return [
            ch["_target"]
            for ch in self.store["channels"].values()
            if ch.get("joined") and not ch.get("is_dm") and ch.get("_target") and not ch.get("_listed")
        ]

    def remember_channel(self, name):
        folded = casefold(name, self.mapping)
        for i, existing in enumerate(self.autojoin):
            if casefold(existing, self.mapping) == folded:
                self.autojoin[i] = name
                return
        if len(self.autojoin) < CHANNEL_LIMIT:
            self.autojoin.append(name)

    def forget_channel(self, cid):
        self.autojoin = [name for name in self.autojoin if casefold(name, self.mapping) != cid]

    # -- lifecycle ----------------------------------------------------------------------------------

    def connect(self, server, nick, port=None, tls=True, realname="", account="", password="", channels=""):
        host, port, tls = parse_server(server, tls=tls, port=port)
        nick = (nick or "").strip()
        if not host:
            return False, "Enter an IRC server, such as irc.libera.chat"
        if not valid_port(port):
            return False, PORT_ERROR
        if not nick or " " in nick or nick[0].isdigit() or nick[0] == "-":
            return False, "Enter a nickname without spaces that starts with a letter"
        if account and not password:
            return False, "Enter the password for your account, or leave the account empty"
        if password and not tls and host.lower() not in LOOPBACK_HOSTS:
            return False, "Signing in needs TLS: turn TLS on (usually port 6697), or leave the account and password empty"
        self.disconnect()
        self.config = IrcConfig(
            host=host,
            port=port,
            tls=tls,
            nick=nick,
            realname=realname,
            sasl_account=account,
            sasl_password=password if account else None,
            password=password if (password and not account) else None,
        )
        self.autojoin = split_channels(channels)[:CHANNEL_LIMIT]
        self.store = empty_store(host)
        ensure_server_buffer(self.store, host)
        self.store["channel_id"] = SERVER_BUFFER
        self.ever_registered = False
        self.error = None
        self._attempt = 0
        self._open()
        return True, None

    def reconnect_saved(self, password=""):
        saved = self.saved
        if not saved.get("host"):
            return False, "No saved IRC network"
        return self.connect(
            server=saved["host"],
            port=saved.get("port"),
            tls=saved.get("tls", True),
            nick=saved.get("nick", ""),
            realname=saved.get("realname", ""),
            account=saved.get("account", "") if password else "",
            password=password,
            channels=saved.get("channels", []),
        )

    def _open(self):
        self.status = "connecting"
        self.connected = True
        self._reconnect_at = 0.0
        self.conn = self._factory(self.config, on_wake=self._on_wake)
        self.conn.start()

    def disconnect(self, forget=False, message="Chorus signing off"):
        if self._save_needed and not forget:
            self.save()
        self._save_needed = False
        conn, self.conn = self.conn, None
        if conn is not None:
            conn.stop(message)
        self.connected = False
        self.status = "offline"
        self._reconnect_at = 0.0
        self.listing = False
        self.list_fetched_at = 0.0
        self.names_pending = {}
        self.pending_focus = None
        self.typing_expires = {}
        self.store["typing"] = {}
        if forget:
            self.forget()

    def on_registered(self, info, rt):
        self.ever_registered = True
        self._attempt = 0
        self.status = "online"
        self.error = None
        nick = info.get("nick") or self.nick
        me = ensure_member(self.store, nick, self.mapping, is_self=True)
        self.store["self_id"] = me["id"]
        self.store["workspaces"] = [workspace(self.network)]
        cfg = self.config
        if cfg.sasl_account and not self.conn.sasl_ok:
            # Never fall back to `PRIVMSG NickServ :IDENTIFY`: on networks without services
            # (IRCnet has none) anyone can take the nick NickServ and read the password.
            warning = f"{self.network} does not offer SASL, so Chorus did not send your password"
            add_system(self.store, SERVER_BUFFER, "info", [{"text": warning, "strong": True}])
            rt.set_toast(warning, "muted", seconds=8.0)
        wanted = list(self.autojoin)
        for i in range(0, len(wanted), 4):
            self.conn.send("JOIN", ",".join(wanted[i:i + 4]))
        if wanted and self.store.get("channel_id") == SERVER_BUFFER:
            self.pending_focus = casefold(wanted[0], self.mapping)
        add_system(self.store, SERVER_BUFFER, "info", [
            {"text": "Signed in to", "muted": True},
            {"text": self.network, "strong": True},
            {"text": f"as {nick}", "muted": True},
        ])
        self.request_save()

    def on_lost(self, reason, rt):
        self.listing = False
        self.list_fetched_at = 0.0
        self.names_pending = {}
        self.pending_focus = None
        for ch in self.store["channels"].values():
            ch["_members"] = {}
            ch["member_count"] = 0
        add_system(self.store, SERVER_BUFFER, "leave", [{"text": reason, "muted": True}])
        if not self.ever_registered:
            self.error = reason
            self.disconnect()
            self._failure = reason
            return
        delay = RECONNECT_DELAYS[min(self._attempt, len(RECONNECT_DELAYS) - 1)]
        self._attempt += 1
        self.status = "reconnecting"
        self.conn = None
        self._reconnect_at = time.time() + delay
        rt.set_toast(f"Lost {self.network} ({reason}) — reconnecting in {delay}s", "muted")

    def step(self, rt):
        changed = False
        now = time.time()
        if self._reconnect_at and now >= self._reconnect_at:
            add_system(self.store, SERVER_BUFFER, "info", [{"text": f"Reconnecting to {self.config.host}…", "muted": True}])
            self._open()
            changed = True
        if self.conn is not None:
            for kind, payload in self.conn.drain_events():
                try:
                    handle_event(self, kind, payload, rt)
                except Exception as exc:  # untrusted server input: drop the line, keep running
                    add_system(self.store, SERVER_BUFFER, "info", [
                        {"text": f"Ignored a line Chorus could not handle ({type(exc).__name__})", "muted": True},
                    ])
                changed = True
        if self._save_needed:
            self.save()
        expired = [key for key, at in self.typing_expires.items() if now >= at]
        if expired:
            for key in expired:
                self.typing_expires.pop(key, None)
            self.rebuild_typing()
            changed = True
        return changed

    def rebuild_typing(self):
        typing = {}
        for (cid, name) in self.typing_expires:
            typing.setdefault(cid, []).append(name)
        self.store["typing"] = typing

    def handle_command(self, msg, rt):
        handle_command(self, msg, rt)

    def is_channel(self, name):
        return is_channel(name, self.isupport.get("CHANTYPES") or "#&")
