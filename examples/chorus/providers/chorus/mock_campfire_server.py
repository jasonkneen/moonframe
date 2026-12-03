"""In-memory mock HTTP + ActionCable server for ONCE Campfire integration tests."""

import base64
import hashlib
from http.server import BaseHTTPRequestHandler
import json
import re
import struct
import threading
import time
import uuid
from urllib.parse import parse_qs, urlparse


_WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


def _ws_send_text(sock, text):
    payload = text.encode("utf-8")
    n = len(payload)
    if n < 126:
        header = bytes([0x81, n])
    elif n < 65536:
        header = bytes([0x81, 126]) + struct.pack("!H", n)
    else:
        header = bytes([0x81, 127]) + struct.pack("!Q", n)
    sock.sendall(header + payload)


def _ws_recv_text(sock):
    def read_exact(n):
        buf = bytearray()
        while len(buf) < n:
            chunk = sock.recv(n - len(buf))
            if not chunk:
                return None
            buf.extend(chunk)
        return bytes(buf)

    head = read_exact(2)
    if not head:
        return None
    opcode = head[0] & 0x0F
    masked = bool(head[1] & 0x80)
    length = head[1] & 0x7F
    if length == 126:
        length = struct.unpack("!H", read_exact(2))[0]
    elif length == 127:
        length = struct.unpack("!Q", read_exact(8))[0]
    mask = read_exact(4) if masked else None
    payload = read_exact(length) if length else b""
    if payload is None:
        return None
    if mask:
        payload = bytes(b ^ mask[i & 3] for i, b in enumerate(payload))
    if opcode == 0x8:
        return None
    if opcode == 0x9:
        sock.sendall(bytes([0x8A, len(payload)]) + payload)
        return _ws_recv_text(sock)
    return payload.decode("utf-8", errors="replace")


class MockCampfireState:
    """In-memory mock of a stock `basecamp/once-campfire` Rails server."""

    def __init__(self):
        self.lock = threading.Lock()
        self.valid_cookie = "signed-session-abc123"
        self.users = [
            {"id": 1, "name": "Fabien Penso", "email": "fabien@example.com", "password": "secret"},
            {"id": 2, "name": "Maya Lin", "email": "maya@example.com", "password": "secret"},
            {"id": 3, "name": "Kenji Sato", "email": "kenji@example.com", "password": "secret"},
        ]
        self.rooms = {
            1: {"id": 1, "name": "All Talk", "type": "opens", "unread": False, "involvement": "mentions"},
            2: {"id": 2, "name": "Core Eng", "type": "closeds", "unread": True, "involvement": "everything"},
            3: {"id": 3, "name": "Maya", "type": "directs", "unread": False, "involvement": "everything"},
        }
        self.messages = {
            1: [
                {
                    "id": 101,
                    "room_id": 1,
                    "user_id": 2,
                    "author": "Maya Lin",
                    "body": "<p>Welcome to <strong>Campfire</strong>! Check <code>/cable</code>.</p>",
                    "ts_ms": 1732900000000,
                    "updated_ms": 1732900000000,
                    "boosts": [{"id": 501, "booster_id": 3, "content": "🔥"}],
                }
            ],
            2: [
                {
                    "id": 201,
                    "room_id": 2,
                    "user_id": 3,
                    "author": "Kenji Sato",
                    "body": "<p>Shipping the release build today.</p>",
                    "ts_ms": 1732900100000,
                    "updated_ms": 1732900100000,
                    "boosts": [],
                }
            ],
            3: [],
        }
        self.next_room_id = 10
        self.next_msg_id = 300
        self.next_boost_id = 600
        self.ws_clients = []
        self.received_cookies = []
        self.page_size = None
        self.disable_at_message = False
        self.fail_sidebar = False
        self.fail_searches = False
        self.edit_signed_out = False

    def drop_ws_clients(self):
        with self.lock:
            clients = list(self.ws_clients)
        for sock, _subs in clients:
            try:
                sock.shutdown(2)
            except OSError:
                pass
            try:
                sock.close()
            except OSError:
                pass

    def render_boost(self, mid, b):
        return (
            f'<div id="boost_{b["id"]}" class="boost boost-item" '
            f'data-boost-delete-booster-id-value="{b["booster_id"]}">'
            f'<span data-boost-delete-target="content">{b["content"]}</span>'
            f"</div>"
        )

    def messages_target(self, rid):
        """dom_id(room, :messages), e.g. messages_rooms_open_1."""
        kind = self.rooms[rid]["type"][:-1]  # opens -> open
        return f"messages_rooms_{kind}_{rid}"

    @staticmethod
    def message_key(m):
        """Campfire's Message#to_key: the client_message_id, a UUID."""
        return m.get("client_message_id") or f"00000000-0000-4000-8000-{m['id']:012d}"

    def render_message(self, m):
        # Real Campfire keys every message DOM id by the client_message_id and
        # carries the numeric id only in data-message-id.
        room = self.rooms[m["room_id"]]
        key = self.message_key(m)
        boosts_html = "".join(self.render_boost(m["id"], b) for b in m["boosts"])
        return (
            f'<div id="message_{key}" class="message" '
            f'data-user-id="{m["user_id"]}" data-message-id="{m["id"]}" '
            f'data-message-timestamp="{m["ts_ms"]}" data-message-updated-at="{m["updated_ms"]}">'
            f'<turbo-frame id="edit_message_{key}">'
            f'<strong data-reply-target="author">{m["author"]}</strong>'
            f'<span class="message__room"><a href="/rooms/{m["room_id"]}/@{m["id"]}">{room["name"]}</a></span>'
            f'<div id="presentation_message_{key}">{m["body"]}</div>'
            f'<div id="boosts_message_{key}">{boosts_html}</div>'
            f"</turbo-frame></div>"
        )

    def render_room_page(self, rid, around_mid=None):
        room = self.rooms[rid]
        all_msgs = list(self.messages.get(rid, []))
        if self.page_size:
            if around_mid is not None:
                idx = next((i for i, m in enumerate(all_msgs) if m["id"] == around_mid), None)
                if idx is not None:
                    start = max(0, idx - self.page_size // 2)
                    msgs = all_msgs[start : start + self.page_size]
                else:
                    msgs = all_msgs[-self.page_size :]
            else:
                msgs = all_msgs[-self.page_size :]
        else:
            msgs = all_msgs
        msgs_html = "".join(self.render_message(m) for m in msgs)
        return (
            f"<!DOCTYPE html><html><head>"
            f"<title>{room['name']}</title>"
            f'<meta name="current-user-id" content="1">'
            f'<meta name="current-user-name" content="Fabien Penso">'
            f'<meta name="current-room-id" content="{rid}">'
            f'<meta name="action-cable-url" content="/cable">'
            f"</head><body>"
            f'<h1 class="room__contents">{room["name"]}</h1>'
            f'<a href="/rooms/{room["type"]}/{rid}/edit">Settings</a>'
            f'<div data-involvement="{room["involvement"]}"></div>'
            f'<div id="{self.messages_target(rid)}">{msgs_html}</div>'
            f'<turbo-cable-stream-source channel="RoomMessagesChannel" signed-stream-name="signed-room-{rid}"></turbo-cable-stream-source>'
            f"</body></html>"
        )

    def render_sidebar(self):
        shared = []
        direct = []
        for r in self.rooms.values():
            cls_unread = " unread" if r["unread"] else ""
            if r["type"] == "directs":
                direct.append(
                    f'<a id="list_room_{r["id"]}" href="/rooms/{r["id"]}" class="direct{cls_unread}">'
                    f'<span class="direct__author"><span class="for-screen-reader">Ping with</span> {r["name"]}</span></a>'
                )
            else:
                shared.append(
                    f'<a id="list_room_{r["id"]}" href="/rooms/{r["id"]}" '
                    f'class="room btn{cls_unread}" data-sorted-list-name="{r["name"]}">'
                    f"<span>{r['name']}</span></a>"
                )
        return (
            '<turbo-frame id="user_sidebar">'
            '<turbo-cable-stream-source channel="Turbo::StreamsChannel" signed-stream-name="signed-rooms"></turbo-cable-stream-source>'
            f'<div id="direct_rooms">{"".join(direct)}</div>'
            f'<div id="shared_rooms">{"".join(shared)}</div>'
            "</turbo-frame>"
        )

    def broadcast_cable(self, identifier, message):
        ident_str = json.dumps(identifier, sort_keys=True, separators=(",", ":"))
        frame = json.dumps({"identifier": ident_str, "message": message}, separators=(",", ":"))
        with self.lock:
            clients = list(self.ws_clients)
        for sock, subs in clients:
            if ident_str in subs:
                try:
                    _ws_send_text(sock, frame)
                except OSError:
                    pass


def make_handler(state):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, fmt, *args):
            pass

        def _check_browser_ua(self):
            ua = self.headers.get("User-Agent", "")
            if "Chrome/" not in ua and "Safari/" not in ua and "Firefox/" not in ua:
                self.send_response(406)
                self.end_headers()
                self.wfile.write(b"Incompatible browser")
                return False
            return True

        def _is_authed(self):
            cookie = self.headers.get("Cookie", "")
            if cookie:
                with state.lock:
                    state.received_cookies.append(cookie)
            return f"session_token={state.valid_cookie}" in cookie

        def _check_origin(self):
            if not self.headers.get("Origin"):
                self.send_response(422)
                self.end_headers()
                return False
            return True

        def _read_form(self):
            length = int(self.headers.get("Content-Length", "0") or 0)
            raw = self.rfile.read(length).decode("utf-8") if length else ""
            return parse_qs(raw)

        def _send(self, code, body="", ctype="text/html; charset=utf-8", headers=None):
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            for k, v in (headers or {}).items():
                self.send_header(k, v)
            data = body.encode("utf-8") if isinstance(body, str) else body
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            if data:
                self.wfile.write(data)

        def do_GET(self):
            if not self._check_browser_ua():
                return
            parsed = urlparse(self.path)
            path = parsed.path

            if path == "/cable":
                if not self._is_authed():
                    self._send(401, "Unauthorized")
                    return
                key = self.headers.get("Sec-WebSocket-Key", "")
                accept = base64.b64encode(hashlib.sha1((key + _WS_GUID).encode("ascii")).digest()).decode("ascii")
                self.send_response(101, "Switching Protocols")
                self.send_header("Upgrade", "websocket")
                self.send_header("Connection", "Upgrade")
                self.send_header("Sec-WebSocket-Accept", accept)
                self.send_header("Sec-WebSocket-Protocol", "actioncable-v1-json")
                self.end_headers()
                subs = set()
                entry = (self.connection, subs)
                with state.lock:
                    state.ws_clients.append(entry)
                try:
                    _ws_send_text(self.connection, json.dumps({"type": "welcome"}))
                    while True:
                        raw = _ws_recv_text(self.connection)
                        if raw is None:
                            break
                        cmd = json.loads(raw)
                        ident = cmd.get("identifier")
                        if cmd.get("command") == "subscribe" and ident:
                            subs.add(ident)
                            _ws_send_text(self.connection, json.dumps({"type": "confirm_subscription", "identifier": ident}))
                        elif cmd.get("command") == "unsubscribe" and ident:
                            subs.discard(ident)
                except OSError:
                    pass
                finally:
                    with state.lock:
                        if entry in state.ws_clients:
                            state.ws_clients.remove(entry)
                return

            if not self._is_authed():
                self._send(302, "", headers={"Location": "/session/new"})
                return

            if path == "/":
                self._send(302, "", headers={"Location": "/rooms/1"})
            elif path == "/users/me/sidebar":
                if state.fail_sidebar:
                    self._send(500, "Sidebar error")
                else:
                    self._send(200, state.render_sidebar())
            elif path == "/autocompletable/users.json":
                payload = [
                    {"name": u["name"], "value": u["id"], "avatar_url": f"/users/{u['id']}/avatar", "sgid": f"sgid-{u['id']}"}
                    for u in state.users
                ]
                self._send(200, json.dumps(payload), ctype="application/json")
            elif path == "/searches":
                if state.fail_searches:
                    self._send(500, "Search error")
                    return
                q = (parse_qs(parsed.query).get("q") or [""])[0].lower()
                hits = []
                for msgs in state.messages.values():
                    for m in msgs:
                        if q in m["body"].lower():
                            hits.append(state.render_message(m))
                self._send(200, f"<html><body><div id='messages'>{''.join(hits)}</div></body></html>")
            else:
                m_at = re.match(r"^/rooms/(\d+)/@(\d+)$", path)
                m_msgs = re.match(r"^/rooms/(\d+)/messages$", path)
                m_room = re.match(r"^/rooms/(\d+)$", path)
                if m_at and int(m_at.group(1)) in state.rooms and not state.disable_at_message:
                    self._send(200, state.render_room_page(int(m_at.group(1)), around_mid=int(m_at.group(2))))
                elif m_msgs and int(m_msgs.group(1)) in state.rooms:
                    rid = int(m_msgs.group(1))
                    qs = parse_qs(parsed.query)
                    before = int((qs.get("before") or ["0"])[0] or 0)
                    older = [m for m in state.messages.get(rid, []) if (not before or m["id"] < before)]
                    if state.page_size:
                        older = older[-state.page_size :]
                    if not older:
                        self._send(204, "")
                    else:
                        self._send(200, "".join(state.render_message(m) for m in older))
                elif m_room and int(m_room.group(1)) in state.rooms:
                    self._send(200, state.render_room_page(int(m_room.group(1))))
                else:
                    self._send(404, "Not found")

        def do_POST(self):
            if not self._check_browser_ua() or not self._check_origin():
                return
            form = self._read_form()
            path = urlparse(self.path).path

            if path == "/session":
                email = (form.get("email_address") or [""])[0]
                pw = (form.get("password") or [""])[0]
                if email == "fabien@example.com" and pw == "secret":
                    self._send(
                        302,
                        "",
                        headers={
                            "Location": "/",
                            "Set-Cookie": f"session_token={state.valid_cookie}; Path=/; HttpOnly",
                        },
                    )
                else:
                    self._send(401, "Unauthorized")
                return

            if not self._is_authed():
                self._send(401, "Unauthorized")
                return

            m_msg = re.match(r"^/rooms/(\d+)/messages$", path)
            if m_msg:
                rid = int(m_msg.group(1))
                body = (form.get("message[body]") or [""])[0]
                cid = (form.get("message[client_message_id]") or [""])[0]
                with state.lock:
                    mid = state.next_msg_id
                    state.next_msg_id += 1
                    rec = {
                        "id": mid,
                        "room_id": rid,
                        "user_id": 1,
                        "author": "Fabien Penso",
                        "body": f"<p>{body}</p>",
                        "client_message_id": cid or str(uuid.uuid4()),
                        "ts_ms": int(time.time() * 1000),
                        "updated_ms": int(time.time() * 1000),
                        "boosts": [],
                    }
                    state.messages.setdefault(rid, []).append(rec)
                html = state.render_message(rec)
                turbo = f'<turbo-stream action="append" target="{state.messages_target(rid)}"><template>{html}</template></turbo-stream>'
                self._send(200, turbo, ctype="text/vnd.turbo-stream.html")
                return

            m_boost = re.match(r"^/messages/(\d+)/boosts$", path)
            if m_boost:
                mid = int(m_boost.group(1))
                emoji = (form.get("boost[content]") or [""])[0]
                with state.lock:
                    bid = state.next_boost_id
                    state.next_boost_id += 1
                    b = {"id": bid, "booster_id": 1, "content": emoji}
                    for msgs in state.messages.values():
                        for rec in msgs:
                            if rec["id"] == mid:
                                rec["boosts"].append(b)
                self._send(200, state.render_boost(mid, b))
                return

            if path in ("/rooms/opens", "/rooms/closeds"):
                name = (form.get("room[name]") or ["New Room"])[0]
                rtype = "closeds" if path.endswith("closeds") else "opens"
                with state.lock:
                    rid = state.next_room_id
                    state.next_room_id += 1
                    state.rooms[rid] = {"id": rid, "name": name, "type": rtype, "unread": False, "involvement": "mentions"}
                    state.messages[rid] = []
                self._send(302, "", headers={"Location": f"/rooms/{rid}"})
                return

            if path == "/rooms/directs":
                uids = [int(x) for x in form.get("user_ids[]", [])]
                names = [u["name"].split()[0] for u in state.users if u["id"] in uids]
                with state.lock:
                    rid = state.next_room_id
                    state.next_room_id += 1
                    state.rooms[rid] = {"id": rid, "name": " + ".join(names) or "DM", "type": "directs", "unread": False, "involvement": "everything"}
                    state.messages[rid] = []
                self._send(302, "", headers={"Location": f"/rooms/{rid}"})
                return

            self._send(404, "Not found")

        def do_PATCH(self):
            if not self._check_browser_ua() or not self._check_origin() or not self._is_authed():
                return
            form = self._read_form()
            path = urlparse(self.path).path
            m = re.match(r"^/rooms/(\d+)/messages/(\d+)$", path)
            if m:
                rid, mid = int(m.group(1)), int(m.group(2))
                body = (form.get("message[body]") or [""])[0]
                # A lapsed session redirects to sign-in without saving.
                if state.edit_signed_out:
                    self._send(302, "", headers={"Location": "/session/new"})
                    return
                with state.lock:
                    for rec in state.messages.get(rid, []):
                        if rec["id"] == mid:
                            rec["body"] = f"<p>{body}</p>"
                            rec["updated_ms"] = rec["ts_ms"] + 5000
                # Like MessagesController#update: redirect to the message (room_message_url).
                host = self.headers.get("Host", "")
                self._send(302, "", headers={"Location": f"http://{host}/rooms/{rid}/messages/{mid}"})
                return
            m_inv = re.match(r"^/rooms/(\d+)/involvement$", path)
            if m_inv:
                rid = int(m_inv.group(1))
                inv = (form.get("involvement") or ["mentions"])[0]
                if rid in state.rooms:
                    state.rooms[rid]["involvement"] = inv
                self._send(200, "ok")
                return
            self._send(404, "Not found")

        def do_DELETE(self):
            if not self._check_browser_ua() or not self._check_origin() or not self._is_authed():
                return
            path = urlparse(self.path).path
            if path == "/session":
                self._send(302, "", headers={"Location": "/session/new"})
                return
            m = re.match(r"^/rooms/(\d+)/messages/(\d+)$", path)
            if m:
                rid, mid = int(m.group(1)), int(m.group(2))
                with state.lock:
                    state.messages[rid] = [r for r in state.messages.get(rid, []) if r["id"] != mid]
                self._send(200, "")
                return
            m_b = re.match(r"^/messages/(\d+)/boosts/(\d+)$", path)
            if m_b:
                mid, bid = int(m_b.group(1)), int(m_b.group(2))
                with state.lock:
                    for msgs in state.messages.values():
                        for rec in msgs:
                            if rec["id"] == mid:
                                rec["boosts"] = [b for b in rec["boosts"] if b["id"] != bid]
                self._send(200, "")
                return
            self._send(404, "Not found")

    return Handler


