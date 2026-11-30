"""Pure-stdlib RFC 6455 WebSocket + Rails ActionCable client for `once-campfire`.

Runs on a background daemon thread, handles TLS (`wss://`) and plain (`ws://`),
client-to-server masking, ping/pong keepalive, automatic reconnect with
exponential backoff, and wakes the main provider loop immediately via a callback.
"""

import base64
import hashlib
import json
import os
import queue
import socket
import ssl
import struct
import threading
import time
from urllib.parse import urlparse


_WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
_OP_CONT = 0x0
_OP_TEXT = 0x1
_OP_BINARY = 0x2
_OP_CLOSE = 0x8
_OP_PING = 0x9
_OP_PONG = 0xA

MAX_FRAME_BYTES = 2 * 1024 * 1024
MAX_MESSAGE_BYTES = 4 * 1024 * 1024
MAX_CONTROL_FRAME_BYTES = 125
_RECV_CHUNK_BYTES = 65536
MAX_QUEUED_EVENTS = 2048


class WebSocketError(Exception):
    pass


class _RawWebSocket:
    """Minimal RFC 6455 WebSocket client over `socket` + optional `ssl`."""

    def __init__(
        self,
        url,
        headers=None,
        timeout=15.0,
        max_frame_bytes=MAX_FRAME_BYTES,
        max_message_bytes=MAX_MESSAGE_BYTES,
    ):
        self.url = url
        self.headers = dict(headers or {})
        self.timeout = timeout
        self.max_frame_bytes = max_frame_bytes
        self.max_message_bytes = max_message_bytes
        self._sock = None
        self._buf = bytearray()
        self._send_lock = threading.Lock()
        self._closed = False

    def connect(self):
        parsed = urlparse(self.url)
        scheme = parsed.scheme.lower()
        if scheme not in ("ws", "wss"):
            raise WebSocketError(f"Unsupported WebSocket scheme: {scheme}")
        host = parsed.hostname
        if not host:
            raise WebSocketError("WebSocket URL missing host")
        port = parsed.port or (443 if scheme == "wss" else 80)
        path = parsed.path or "/"
        if parsed.query:
            path = f"{path}?{parsed.query}"

        raw_sock = socket.create_connection((host, port), timeout=self.timeout)
        if scheme == "wss":
            ctx = ssl.create_default_context()
            raw_sock = ctx.wrap_socket(raw_sock, server_hostname=host)
        self._sock = raw_sock

        key = base64.b64encode(os.urandom(16)).decode("ascii")
        host_hdr = host if (port in (80, 443)) else f"{host}:{port}"
        req_headers = {
            "Host": host_hdr,
            "Upgrade": "websocket",
            "Connection": "Upgrade",
            "Sec-WebSocket-Key": key,
            "Sec-WebSocket-Version": "13",
            "Sec-WebSocket-Protocol": "actioncable-v1-json",
        }
        req_headers.update(self.headers)

        lines = [f"GET {path} HTTP/1.1"]
        for k, v in req_headers.items():
            lines.append(f"{k}: {v}")
        lines.append("")
        lines.append("")
        self._sock.sendall("\r\n".join(lines).encode("utf-8"))

        header_bytes = self._read_until(b"\r\n\r\n")
        header_text = header_bytes.decode("iso-8859-1", errors="replace")
        header_lines = header_text.split("\r\n")
        status_line = header_lines[0] if header_lines else ""
        if " 101 " not in status_line:
            raise WebSocketError(f"WebSocket handshake failed: {status_line.strip()}")

        resp_headers = {}
        for line in header_lines[1:]:
            if ":" in line:
                k, v = line.split(":", 1)
                resp_headers[k.strip().lower()] = v.strip()

        expected = base64.b64encode(
            hashlib.sha1((key + _WS_GUID).encode("ascii")).digest()
        ).decode("ascii")
        if resp_headers.get("sec-websocket-accept") != expected:
            raise WebSocketError("Invalid Sec-WebSocket-Accept header")

        self._sock.settimeout(20.0)

    def _read_exact(self, n):
        limit = max(8, self.max_frame_bytes)
        if n < 0 or n > limit:
            raise WebSocketError(f"WebSocket read exceeds frame limit ({n} > {self.max_frame_bytes} bytes)")
        while len(self._buf) < n:
            remaining = n - len(self._buf)
            want = min(_RECV_CHUNK_BYTES, max(4096, remaining))
            chunk = self._sock.recv(want)
            if not chunk:
                raise WebSocketError("Connection closed")
            self._buf.extend(chunk)
        out = bytes(self._buf[:n])
        del self._buf[:n]
        return out

    def _read_until(self, marker):
        while True:
            idx = self._buf.find(marker)
            if idx != -1:
                out = bytes(self._buf[:idx])
                del self._buf[: idx + len(marker)]
                return out
            chunk = self._sock.recv(4096)
            if not chunk:
                raise WebSocketError("Connection closed during handshake")
            self._buf.extend(chunk)
            if len(self._buf) > 65536:
                raise WebSocketError("Handshake headers too large")

    def send_text(self, text):
        self._send_frame(_OP_TEXT, text.encode("utf-8"))

    def _send_frame(self, opcode, payload):
        if self._closed or self._sock is None:
            return
        length = len(payload)
        header = bytearray([0x80 | (opcode & 0x0F)])
        if length < 126:
            header.append(0x80 | length)
        elif length < 65536:
            header.append(0x80 | 126)
            header.extend(struct.pack("!H", length))
        else:
            header.append(0x80 | 127)
            header.extend(struct.pack("!Q", length))
        mask = os.urandom(4)
        header.extend(mask)
        masked = bytes(b ^ mask[i & 3] for i, b in enumerate(payload))
        with self._send_lock:
            if not self._closed and self._sock is not None:
                self._sock.sendall(bytes(header) + masked)

    def recv_text(self):
        """Read next complete text message, answering pings automatically.

        Returns `None` on socket timeout (caller may check stop flag and loop).
        Raises `WebSocketError` on close, protocol/size limit violation, or network error.
        """
        fragments = []
        total_bytes = 0
        while True:
            try:
                head = self._read_exact(2)
            except socket.timeout:
                if not fragments:
                    return None
                continue
            b0, b1 = head[0], head[1]
            fin = bool(b0 & 0x80)
            opcode = b0 & 0x0F
            masked = bool(b1 & 0x80)
            length = b1 & 0x7F
            if length == 126:
                length = struct.unpack("!H", self._read_exact(2))[0]
            elif length == 127:
                length = struct.unpack("!Q", self._read_exact(8))[0]
                if length & (1 << 63):
                    raise WebSocketError("Invalid 64-bit WebSocket frame length")

            is_control = opcode >= 0x8
            if is_control:
                if not fin or length > MAX_CONTROL_FRAME_BYTES:
                    raise WebSocketError(f"Invalid WebSocket control frame (fin={fin}, length={length})")
            if length > self.max_frame_bytes:
                raise WebSocketError(f"WebSocket frame too large ({length} > {self.max_frame_bytes} bytes)")
            if opcode in (_OP_TEXT, _OP_BINARY, _OP_CONT) and (total_bytes + length > self.max_message_bytes):
                raise WebSocketError(
                    f"WebSocket message too large ({total_bytes + length} > {self.max_message_bytes} bytes)"
                )

            mask = self._read_exact(4) if masked else None
            payload = self._read_exact(length) if length else b""
            if mask:
                payload = bytes(b ^ mask[i & 3] for i, b in enumerate(payload))

            if opcode == _OP_PING:
                self._send_frame(_OP_PONG, payload)
                continue
            if opcode == _OP_PONG:
                continue
            if opcode == _OP_CLOSE:
                raise WebSocketError("Server closed WebSocket")
            if opcode == _OP_CONT:
                if not fragments:
                    raise WebSocketError("Unexpected continuation frame")
                total_bytes += len(payload)
                fragments.append(payload)
                if fin:
                    return b"".join(fragments).decode("utf-8", errors="replace")
                continue
            if opcode in (_OP_TEXT, _OP_BINARY):
                if fragments:
                    raise WebSocketError("Expected continuation frame")
                total_bytes += len(payload)
                fragments.append(payload)
                if fin:
                    return b"".join(fragments).decode("utf-8", errors="replace")
                continue
            raise WebSocketError(f"Unsupported WebSocket opcode: {opcode}")

    def close(self):
        self._closed = True
        sock = self._sock
        self._sock = None
        if sock is not None:
            try:
                sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            try:
                sock.close()
            except OSError:
                pass


def encode_identifier(ident):
    return json.dumps(ident, sort_keys=True, separators=(",", ":"))


class ActionCableClient:
    """Managed ActionCable WebSocket connection with auto-reconnect."""

    def __init__(
        self,
        ws_url,
        cookie_header,
        origin,
        user_agent,
        on_wake=None,
        max_frame_bytes=MAX_FRAME_BYTES,
        max_message_bytes=MAX_MESSAGE_BYTES,
        max_queued_events=MAX_QUEUED_EVENTS,
    ):
        self.ws_url = ws_url
        self.headers = {
            "Origin": origin,
            "User-Agent": user_agent,
        }
        if cookie_header:
            self.headers["Cookie"] = cookie_header
        self._on_wake = on_wake
        self._max_frame_bytes = max_frame_bytes
        self._max_message_bytes = max_message_bytes
        self._events = queue.Queue(maxsize=max_queued_events)
        self._queue_overflowed = False
        self._stop = threading.Event()
        self._lock = threading.Lock()
        self._subscriptions = {}
        self._ws = None
        self._connected = False
        self._thread = None

    @property
    def connected(self):
        return self._connected

    def start(self):
        if self._thread is not None and self._thread.is_alive():
            return
        self._stop.clear()
        self._thread = threading.Thread(target=self._run, name="campfire-cable", daemon=True)
        self._thread.start()

    def stop(self):
        self._stop.set()
        with self._lock:
            ws = self._ws
            self._ws = None
            self._connected = False
        if ws is not None:
            ws.close()
        if self._thread is not None:
            self._thread.join(timeout=1.5)
            self._thread = None

    def drain_events(self):
        out = []
        while True:
            try:
                out.append(self._events.get_nowait())
            except queue.Empty:
                break
        with self._lock:
            overflowed = self._queue_overflowed
            self._queue_overflowed = False
        if overflowed:
            out.append(("resync_needed", None, None))
        return out

    def subscribe(self, identifier):
        key = encode_identifier(identifier)
        with self._lock:
            already = key in self._subscriptions
            self._subscriptions[key] = dict(identifier)
            ws = self._ws if self._connected else None
        if not already and ws is not None:
            self._safe_send(ws, {"command": "subscribe", "identifier": key})
        return key

    def unsubscribe(self, identifier):
        key = encode_identifier(identifier)
        with self._lock:
            existed = self._subscriptions.pop(key, None) is not None
            ws = self._ws if self._connected else None
        if existed and ws is not None:
            self._safe_send(ws, {"command": "unsubscribe", "identifier": key})

    def perform(self, identifier, data):
        key = encode_identifier(identifier)
        with self._lock:
            ws = self._ws if self._connected else None
        if ws is not None:
            self._safe_send(
                ws,
                {
                    "command": "message",
                    "identifier": key,
                    "data": json.dumps(data, separators=(",", ":")),
                },
            )

    def _safe_send(self, ws, payload):
        try:
            ws.send_text(json.dumps(payload, separators=(",", ":")))
        except (OSError, WebSocketError):
            pass

    def _push(self, kind, identifier=None, payload=None):
        item = (kind, identifier, payload)
        try:
            self._events.put_nowait(item)
        except queue.Full:
            try:
                self._events.get_nowait()
            except queue.Empty:
                pass
            try:
                self._events.put_nowait(item)
            except queue.Full:
                pass
            with self._lock:
                self._queue_overflowed = True
        if self._on_wake:
            try:
                self._on_wake()
            except OSError:
                pass

    def _run(self):
        backoff = 1.0
        while not self._stop.is_set():
            ws = _RawWebSocket(
                self.ws_url,
                headers=self.headers,
                max_frame_bytes=self._max_frame_bytes,
                max_message_bytes=self._max_message_bytes,
            )
            try:
                ws.connect()
                with self._lock:
                    if self._stop.is_set():
                        ws.close()
                        return
                    self._ws = ws
                    self._connected = True
                    subs = list(self._subscriptions.keys())
                backoff = 1.0
                self._push("connected")
                for key in subs:
                    self._safe_send(ws, {"command": "subscribe", "identifier": key})

                while not self._stop.is_set():
                    raw = ws.recv_text()
                    if raw is None:
                        continue
                    self._handle_frame(raw)
            except (OSError, WebSocketError) as exc:
                if not self._stop.is_set():
                    self._push("disconnected", payload=str(exc))
            finally:
                with self._lock:
                    if self._ws is ws:
                        self._ws = None
                    self._connected = False
                ws.close()

            if self._stop.is_set():
                break
            self._stop.wait(backoff)
            backoff = min(backoff * 2.0, 20.0)

    def _handle_frame(self, raw):
        try:
            frame = json.loads(raw)
        except ValueError:
            return
        if not isinstance(frame, dict):
            return
        ftype = frame.get("type")
        if ftype in ("ping", "welcome"):
            return
        if ftype == "disconnect":
            raise WebSocketError(frame.get("reason") or "server disconnect")

        ident_raw = frame.get("identifier")
        ident = None
        if isinstance(ident_raw, str):
            try:
                ident = json.loads(ident_raw)
            except ValueError:
                ident = None

        if ftype == "confirm_subscription":
            self._push("confirm_subscription", ident)
        elif ftype == "reject_subscription":
            self._push("reject_subscription", ident)
        elif "message" in frame:
            self._push("message", ident, frame.get("message"))
