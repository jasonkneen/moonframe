"""One IRC connection for Chorus: socket/TLS, registration, CAP/SASL, keepalive.

A single I/O thread owns the socket. It registers (IRCv3 `CAP LS 302` with a
silent fallback for servers without CAP, such as IRCnet's ircd 2.11 or
Undernet's ircu), answers PINGs (including the anti-spoof cookies some servers
send before welcoming us), retries taken nicks, and paces outgoing lines so
flood protection never disconnects us. Everything else is queued as events for
the provider loop to drain on its own thread.
"""

import base64
import queue
import random
import socket
import ssl
import threading
import time

from irc_protocol import (
    apply_isupport,
    casefold,
    ctcp,
    decode_line,
    default_isupport,
    format_line,
    parse_ctcp,
    parse_line,
)

# Capabilities Chorus understands; requested only when the server offers them.
WANTED_CAPS = (
    # keep-sorted start
    "away-notify",
    "chghost",
    "echo-message",
    "extended-join",
    "message-tags",
    "multi-prefix",
    "server-time",
    "userhost-in-names",
    # keep-sorted end
)
VERSION_REPLY = "Chorus (Moonframe) IRC backend"
# IRC lines are <= 512 bytes plus up to 8 KiB of IRCv3 tags; close on anything bigger.
MAX_RX_LINE_BYTES = 16384
MAX_CAP_LS_LINES = 32
MAX_QUEUED_EVENTS = 4096
MAX_OUT_QUEUE = 256
CTCP_COOLDOWN = 1.0

_FATAL_BEFORE_WELCOME = {
    # keep-sorted start
    "432": "Nickname {} is not allowed on this server",
    "464": "The server rejected the password",
    "465": "You are banned from this server",
    # keep-sorted end
}
_NICK_TAKEN = {"433", "436", "437"}
LOOPBACK_HOSTS = {"localhost", "127.0.0.1", "::1"}
_SASL_FAILED = {"902", "904", "905", "906"}


def connect_error(cfg, exc):
    where = f"{cfg.host}:{cfg.port}"
    if isinstance(exc, ssl.SSLCertVerificationError):
        return f"{where} has an untrusted TLS certificate ({exc.verify_message}); try port 6667 without TLS"
    if isinstance(exc, ssl.SSLError) and "WRONG_VERSION_NUMBER" in str(exc):
        return f"{where} does not speak TLS; turn TLS off or use the network's TLS port (usually 6697)"
    if isinstance(exc, socket.timeout):
        return f"{where} did not answer"
    return f"Could not connect to {where}: {exc.strerror or exc}" if isinstance(exc, OSError) else str(exc)


class IrcConfig:
    def __init__(
        self,
        host,
        port=6697,
        tls=True,
        nick="chorus",
        username=None,
        realname=None,
        password=None,
        sasl_account=None,
        sasl_password=None,
    ):
        self.host = (host or "").strip()
        self.port = int(port or (6697 if tls else 6667))
        self.tls = bool(tls)
        self.nick = (nick or "chorus").strip()
        self.username = (username or self.nick).strip()[:10] or "chorus"
        self.realname = (realname or "Chorus user").strip() or "Chorus user"
        self.password = password or None
        self.sasl_account = (sasl_account or "").strip() or None
        self.sasl_password = sasl_password or None

    @property
    def private_link(self):
        """TLS, or a server on this machine (a local bouncer): safe for credentials."""
        return self.tls or self.host.lower() in LOOPBACK_HOSTS

    @property
    def wants_sasl(self):
        return bool(self.sasl_account and self.sasl_password and self.private_link)


class IrcConnection:
    """Owns one socket. Thread-safe `send`; events come out of `drain_events`."""

    def __init__(
        self,
        config,
        on_wake=None,
        connect_timeout=20.0,
        register_timeout=90.0,
        ping_interval=90.0,
        ping_timeout=240.0,
        burst=5,
        rate=0.6,
    ):
        self.config = config
        self._on_wake = on_wake
        self.connect_timeout = connect_timeout
        self.register_timeout = register_timeout
        self.ping_interval = ping_interval
        self.ping_timeout = ping_timeout
        self._burst = burst
        self._rate = rate
        self._tokens = float(burst)
        self._last_refill = time.time()
        self._out = queue.Queue(maxsize=MAX_OUT_QUEUE)
        self._events = []
        self._lock = threading.Lock()
        self._stop = threading.Event()
        self._thread = None
        self._sock = None
        self.registered = False
        self.nick = config.nick
        self.isupport = default_isupport()
        self.caps = set()
        self.server_name = config.host
        self.sasl_ok = False
        self._offered = {}
        self._cap_ls_lines = 0
        self._cap_negotiating = False
        self._sasl_in_progress = False
        self._nick_attempt = 0
        self._last_ctcp_reply = 0.0

    # -- public API ---------------------------------------------------------------------------

    def start(self):
        self._thread = threading.Thread(target=self._run, name=f"irc-{self.config.host}", daemon=True)
        self._thread.start()

    def stop(self, message="Chorus signing off", wait=2.0):
        if self._stop.is_set():
            return
        if self.registered:
            self.send("QUIT", message)
        self._stop.set()
        if self._thread is not None and self._thread is not threading.current_thread():
            self._thread.join(wait)
        self._close()

    def _enqueue(self, line):
        try:
            self._out.put_nowait(line)
        except queue.Full:
            pass

    def send(self, command, *params, tags=None):
        self._enqueue(format_line(command, *params, tags=tags))

    def send_raw(self, line):
        self._enqueue(line.replace("\r", " ").replace("\n", " "))

    def drain_events(self):
        with self._lock:
            events, self._events = self._events, []
        return events

    @property
    def alive(self):
        return self._thread is not None and self._thread.is_alive()

    # -- internals ----------------------------------------------------------------------------

    def _emit(self, kind, payload=None):
        with self._lock:
            if kind == "message" and len(self._events) >= MAX_QUEUED_EVENTS:
                return
            self._events.append((kind, payload))
        if self._on_wake:
            try:
                self._on_wake()
            except Exception:
                pass

    def _open_socket(self):
        cfg = self.config
        raw = socket.create_connection((cfg.host, cfg.port), timeout=self.connect_timeout)
        if cfg.tls:
            ctx = ssl.create_default_context()
            raw = ctx.wrap_socket(raw, server_hostname=cfg.host)
        raw.settimeout(0.2)
        return raw

    def _close(self):
        sock, self._sock = self._sock, None
        if sock is not None:
            try:
                sock.close()
            except OSError:
                pass

    def _write_now(self, line):
        data = line.encode("utf-8") + b"\r\n"
        self._sock.sendall(data)

    def _flush_queue(self):
        now = time.time()
        self._tokens = min(float(self._burst), self._tokens + (now - self._last_refill) / self._rate)
        self._last_refill = now
        while self._tokens >= 1.0:
            try:
                line = self._out.get_nowait()
            except queue.Empty:
                return
            self._write_now(line)
            self._tokens -= 1.0

    def _register(self):
        cfg = self.config
        self._cap_negotiating = True
        self._write_now("CAP LS 302")
        if cfg.password and cfg.private_link:
            self._write_now(format_line("PASS", cfg.password))
        self._write_now(format_line("NICK", self.nick))
        self._write_now(format_line("USER", cfg.username, "0", "*", cfg.realname))

    def _next_nick(self):
        base = self.config.nick
        nicklen = int(self.isupport.get("NICKLEN") or 9)
        self._nick_attempt += 1
        if self._nick_attempt <= 2:
            candidate = base + "_" * self._nick_attempt
            if len(candidate) <= nicklen:
                return candidate
        digits = str(random.randint(100, 999))
        return base[: max(1, nicklen - len(digits))] + digits

    def _run(self):
        try:
            self._emit("status", f"Connecting to {self.config.host}:{self.config.port}…")
            self._sock = self._open_socket()
            self._emit("status", "Connected, registering…")
            self._register()
        except (OSError, ssl.SSLError) as exc:
            self._emit("failed", connect_error(self.config, exc))
            self._close()
            return

        buf = b""
        started = time.time()
        last_rx = time.time()
        pinged = False
        reason = "Connection closed by server"
        try:
            while not self._stop.is_set():
                if self.registered:
                    self._flush_queue()
                try:
                    chunk = self._sock.recv(MAX_RX_LINE_BYTES)
                    if not chunk:
                        break
                    buf += chunk
                except (socket.timeout, ssl.SSLWantReadError):
                    pass
                oversized = False
                while b"\n" in buf:
                    raw, buf = buf.split(b"\n", 1)
                    if len(raw) > MAX_RX_LINE_BYTES:
                        oversized = True
                        break
                    last_rx = time.time()
                    pinged = False
                    msg = parse_line(decode_line(raw.rstrip(b"\r")))
                    if msg is not None and self._handle(msg) is False:
                        return
                if oversized or len(buf) > MAX_RX_LINE_BYTES:
                    reason = "Server sent an oversized line"
                    break
                now = time.time()
                if not self.registered and now - started > self.register_timeout:
                    self._emit("failed", "Timed out waiting for the server to accept the connection")
                    return
                if self.registered and not pinged and now - last_rx > self.ping_interval:
                    self._write_now(f"PING :chorus-{int(now)}")
                    pinged = True
                if self.registered and now - last_rx > self.ping_timeout:
                    reason = "Ping timeout"
                    break
            else:
                reason = None
        except (OSError, ssl.SSLError) as exc:
            reason = f"Connection lost: {exc}"
        finally:
            self._close()
        if reason and not self._stop.is_set():
            self._emit("disconnected" if self.registered else "failed", reason)

    def _handle(self, msg):
        """Handle protocol-level lines; returns False to end the connection."""
        cmd = msg.command
        if cmd == "PING":
            self._write_now(format_line("PONG", *(msg.params or [self.server_name])))
            return True
        if cmd == "PONG":
            return True
        if cmd == "CAP":
            self._handle_cap(msg)
            return True
        if cmd == "AUTHENTICATE":
            self._handle_authenticate(msg)
            return True
        if cmd == "005":
            apply_isupport(self.isupport, msg.params)
        if cmd == "903":
            self.sasl_ok = True
            self._end_cap()
        if cmd in _SASL_FAILED and not self.registered:
            text = msg.trailing or "SASL authentication failed"
            self._emit("failed", f"SASL login failed for {self.config.sasl_account}: {text}")
            return False
        if cmd == "908":
            return True
        if not self.registered:
            if cmd == "001":
                self.registered = True
                self.nick = msg.param(0, self.nick)
                self.server_name = msg.source or self.server_name
                self._emit("registered", {"nick": self.nick, "server": self.server_name})
            elif cmd in _NICK_TAKEN:
                self.nick = self._next_nick()
                self._write_now(format_line("NICK", self.nick))
                return True
            elif cmd in _FATAL_BEFORE_WELCOME:
                if cmd == "432" and self._nick_attempt:
                    self.nick = self._next_nick()
                    self._write_now(format_line("NICK", self.nick))
                    return True
                self._emit("failed", _FATAL_BEFORE_WELCOME[cmd].format(self.nick))
                return False
            elif cmd == "ERROR":
                self._emit("failed", f"Server closed the connection: {msg.trailing}")
                return False
            elif cmd == "421" and msg.param(1).upper() == "CAP":
                # No IRCv3 here (ircd 2.11, ircu, bahamut): registration simply continues.
                self._cap_negotiating = False
                return True
        if cmd == "NICK" and msg.nick and msg.nick.lower() == self.nick.lower():
            self.nick = msg.param(0, self.nick)
        if cmd == "PRIVMSG" and self._reply_ctcp(msg):
            return True
        self._emit("message", msg)
        return True

    def _end_cap(self):
        if self._cap_negotiating:
            self._cap_negotiating = False
            self._write_now("CAP END")

    def _handle_cap(self, msg):
        sub = msg.param(1).upper()
        if sub == "LS" or sub == "NEW":
            more = len(msg.params) > 3 and msg.params[2] == "*"
            for item in msg.trailing.split():
                name, _, value = item.partition("=")
                if name in WANTED_CAPS or name == "sasl":
                    self._offered[name] = value
            if sub == "LS":
                self._cap_ls_lines += 1
            if more and (sub != "LS" or self._cap_ls_lines < MAX_CAP_LS_LINES):
                return
            self._cap_ls_lines = 0
            wanted = [c for c in WANTED_CAPS if c in self._offered and c not in self.caps]
            sasl = self._offered.get("sasl")
            if self.config.wants_sasl and sasl is not None and (not sasl or "PLAIN" in sasl.split(",")):
                if not self.registered:
                    wanted.append("sasl")
            if wanted:
                self._write_now(format_line("CAP", "REQ", " ".join(wanted)))
            elif sub == "LS":
                self._end_cap()
        elif sub == "ACK":
            acked = set(msg.trailing.split())
            for cap in acked:
                if cap.startswith("-"):
                    self.caps.discard(cap[1:])
                elif cap in WANTED_CAPS or cap == "sasl":
                    self.caps.add(cap)
            if "sasl" in acked and not self.registered and self.config.wants_sasl:
                self._sasl_in_progress = True
                self._write_now("AUTHENTICATE PLAIN")
            else:
                self._end_cap()
        elif sub == "NAK":
            self._end_cap()
        elif sub == "DEL":
            for cap in msg.trailing.split():
                self.caps.discard(cap)

    def _handle_authenticate(self, msg):
        # Answer only the exchange we started: an unprompted `AUTHENTICATE +` gets nothing.
        if msg.param(0) != "+" or not self._sasl_in_progress:
            return
        self._sasl_in_progress = False
        cfg = self.config
        payload = f"{cfg.sasl_account}\0{cfg.sasl_account}\0{cfg.sasl_password}".encode("utf-8")
        encoded = base64.b64encode(payload).decode("ascii")
        for i in range(0, len(encoded), 400):
            self._write_now(f"AUTHENTICATE {encoded[i:i + 400]}")
        if len(encoded) % 400 == 0:
            self._write_now("AUTHENTICATE +")

    def _reply_ctcp(self, msg):
        parsed = parse_ctcp(msg.trailing)
        if not parsed or parsed[0] == "ACTION" or not msg.nick:
            return False
        mapping = self.isupport.get("CASEMAPPING") or "rfc1459"
        if casefold(msg.param(0), mapping) != casefold(self.nick, mapping):
            return True
        now = time.time()
        if now - self._last_ctcp_reply < CTCP_COOLDOWN or self._out.qsize() >= 32:
            return True
        name, arg = parsed
        replies = {
            "VERSION": VERSION_REPLY,
            "PING": arg[:128],
            "TIME": time.strftime("%a %b %d %H:%M:%S %Y"),
            "CLIENTINFO": "ACTION CLIENTINFO PING TIME VERSION",
        }
        if name in replies:
            self._last_ctcp_reply = now
            self.send("NOTICE", msg.nick, ctcp(name, replies[name]))
        return True
