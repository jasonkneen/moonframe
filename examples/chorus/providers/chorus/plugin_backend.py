"""A chat backend plugged into Chorus: any Moonframe provider named
`chorus-<id>` that speaks Chorus's backend protocol (../../BACKENDS.md).

The `backends` mod relays: it hands each event the provider publishes to
`apply` (as a `backend_event` command), and sends the provider the commands
this class queues in the runtime's outbox. Sign-ins go from the `backends`
mod to the provider directly, so passwords never pass through here. This
class keeps the store the views read for that backend.
"""

from plugin_state import (
    Ids,
    apply_members,
    apply_rooms,
    convert_messages,
    empty_store,
    ensure_member,
    server_name,
    typing_names,
)

# Commands that only change what the window shows; the backend never hears them.
VIEWS = ("feed", "activity", "browser", "search")
DRAWERS = (None, "members", "details", "thread")


class PluginBackend:
    """The store and state of one plugged-in backend."""

    def __init__(self, backend_id, outbox):
        self.id = backend_id
        self._outbox = outbox
        self.info = {}
        self.state = "logged_out"
        self.error = None
        self.user_id = ""
        self.account = ""
        self.server = ""
        self.detail = None
        self.saved = False
        self.want_switch = False
        self.just_connected = False
        self.dropped = False
        self.notices = []
        # The first line of a direct message being created: (request, text).
        self._pending_dm = None
        self._requests = 0
        self.ids = Ids()
        self.store = empty_store(self)

    # ----- state -----------------------------------------------------------

    @property
    def connected(self):
        return self.state in ("syncing", "live")

    @property
    def title(self):
        return str(self.info.get("title") or self.id.capitalize())

    def _server_name(self):
        return server_name(self.server) if self.server else self.title

    def status_dict(self):
        """What the views know of this backend, for menus and the dialog."""
        info = self.info
        return {
            "id": self.id,
            "title": self.title,
            "icon": info.get("icon") or "plug",
            "description": info.get("description") or "",
            "note": info.get("note") or "",
            "fields": info.get("fields") or [],
            "actions": info.get("actions") or [],
            "state": self.state,
            "connected": self.connected,
            "live": self.state == "live",
            "user_id": self.user_id,
            "account": self.account,
            "server": self.server,
            "server_name": self._server_name(),
            "detail": self.detail,
            "error": self.error,
            "has_saved_session": self.saved,
        }

    def has_pending_work(self):
        return self.state in ("connecting", "building")

    def _send(self, message):
        self._outbox(self.id, message)

    # ----- connecting ------------------------------------------------------

    def signing_in(self):
        """The `backends` mod sent the provider a sign-in: switch to this
        backend once it goes through."""
        self.state = "connecting"
        self.error = None
        self.want_switch = True
        self.store = empty_store(self)
        self._pending_dm = None

    def restore(self):
        self.signing_in()
        self._send({"op": "restore"})

    def disconnect(self, clear_saved=False):
        self.want_switch = False
        self._pending_dm = None
        self._send({"op": "logout", "forget": bool(clear_saved)})
        self.state = "logged_out"

    # ----- events ----------------------------------------------------------

    def apply(self, event):
        """Applies one event the provider published; True when it changed
        something the views show."""
        if not isinstance(event, dict):
            return False
        if event.get("ev") == "hello":
            self.info = event
            self.saved = bool(event.get("has_saved_session"))
            caps = event.get("capabilities")
            if isinstance(caps, dict):
                self.store["capabilities"].update(caps)
            return True
        return self._apply(event)

    def _apply(self, event):
        kind = event.get("ev")
        store = self.store
        if kind == "status":
            return self._apply_status(event)
        if kind == "rooms":
            apply_rooms(store, self.ids, event.get("rooms"))
            if not store.get("channel_id") or store["channel_id"] not in store["channels"]:
                first = next((c for c in store["channels"].values() if c.get("joined") and not c.get("is_dm")), None)
                first = first or next((c for c in store["channels"].values() if c.get("joined")), None)
                if first:
                    self.open(first["id"])
            return True
        if kind == "timeline":
            convert_messages(store, self.ids, str(event.get("room_id")), event.get("messages"))
            return True
        if kind == "members":
            apply_members(store, self.ids, event.get("room_id"), event.get("members"), event.get("total"))
            return True
        if kind == "typing":
            rid = self.ids.room(event.get("room_id"))
            store.setdefault("typing", {})[rid] = typing_names(store, self.ids, event.get("user_ids"))
            return True
        if kind == "opened":
            raw = str(event.get("room_id") or "")
            if raw:
                self.open(self.ids.room(raw))
                # Only the direct message this draft asked for gets it.
                pending = self._pending_dm
                if pending and event.get("request") == pending[0]:
                    self._pending_dm = None
                    self._send({"op": "send", "room_id": raw, "text": pending[1]})
            return True
        if kind == "notice":
            self.notices.append((str(event.get("text") or ""), event.get("tone") or "muted"))
            if event.get("tone") == "danger":
                # A failed request: a draft waiting on it must not go out later.
                self._pending_dm = None
            return True
        return False

    def _apply_status(self, event):
        state = event.get("state") or "error"
        was = self.state
        self.state = state
        self.error = event.get("error")
        self.detail = event.get("detail")
        if "has_saved_session" in event:
            self.saved = bool(event["has_saved_session"])
        if state == "connecting" and was != "connecting":
            # A new sign-in starts from an empty store; what a backend sends
            # from here on (members may come before it says who you are) stays.
            self.store = empty_store(self)
        if event.get("server") and event["server"] != self.server:
            self.server = event["server"]
            workspace = self.store["workspaces"][0]
            workspace["name"] = self._server_name()
            workspace["initial"] = (workspace["name"][:2] or self.id[:2]).upper()
        if event.get("user_id") and event["user_id"] != self.user_id:
            self.user_id = event["user_id"]
            self.store["self_id"] = self.ids.user(self.user_id)
            me = ensure_member(self.store, self.ids, self.user_id)
            me.update(status="online", group="Online")
        self.account = event.get("account") or self.user_id
        if state in ("syncing", "live") and self.want_switch:
            self.want_switch = False
            self.just_connected = True
        if state == "logged_out" and was in ("syncing", "live"):
            self.dropped = True
        if state == "error" and was == "connecting":
            self.want_switch = False
        return True

    # ----- commands from the window ---------------------------------------

    def open(self, rid, focus_mid=None):
        """Shows room `rid` (a short id) and asks the backend for it."""
        store = self.store
        store["channel_id"] = rid
        store["view"] = "feed"
        store["focused_message_id"] = None
        store["focused_reply_id"] = None
        if rid in store["channels"]:
            store["channels"][rid]["unread"] = False
        if focus_mid:
            store["focused_message_id"] = focus_mid
            store["focus_seq"] = int(store.get("focus_seq", 0)) + 1
        self._send({"op": "open", "room_id": self.ids.raw(rid)})

    def handle_command(self, msg, rt):
        """Handles a Chorus command while this backend is the active one."""
        cmd = msg.get("cmd")
        store = self.store
        ids = self.ids
        # `rid` and message ids are the store's short ids; the backend
        # hears its own (`room`, `ids.raw(...)`).
        rid = str(msg.get("channel_id") or store.get("channel_id") or "")
        room = ids.raw(rid)

        if cmd == "open_channel":
            if msg.get("channel_id"):
                self.open(str(msg["channel_id"]), str(msg.get("focus_message_id") or "") or None)
        elif cmd == "send_message":
            text = (msg.get("text") or "").strip()
            if text and rid:
                self._send({"op": "send", "room_id": room, "text": text})
            elif msg.get("attachments"):
                rt.set_toast(f"Sending files to {self.title} is not supported yet", "muted")
        elif cmd == "send_thread_reply":
            text = (msg.get("text") or "").strip()
            root = msg.get("thread_id") or store.get("thread_id")
            if text and rid and root:
                self._send({"op": "send", "room_id": room, "text": text, "thread_root": ids.raw(root)})
        elif cmd == "edit_message":
            text = (msg.get("text") or "").strip()
            if text and msg.get("message_id"):
                self._send({"op": "edit", "room_id": room, "event_id": ids.raw(msg["message_id"]), "text": text})
        elif cmd == "delete_message":
            if msg.get("message_id"):
                self._send({"op": "redact", "room_id": room, "event_id": ids.raw(msg["message_id"])})
        elif cmd == "toggle_reaction":
            emoji = (msg.get("emoji") or "").strip()
            # A thread reply's reaction names the root and the reply: the reply's.
            target = msg.get("reply_id") or msg.get("message_id")
            if emoji and target:
                self._send({"op": "react", "room_id": room, "event_id": ids.raw(target), "key": emoji})
        elif cmd == "create_channel":
            name = (msg.get("name") or "").strip()
            if name:
                self._send({"op": "create_room", "name": name, "private": bool(msg.get("private"))})
        elif cmd in ("confirm_picker", "quick_dm"):
            users = [ids.raw(i) for i in (msg.get("member_ids") or [])]
            if cmd == "quick_dm" and msg.get("member_id"):
                users = [ids.raw(msg["member_id"])]
            users = [u for u in users if u and u != self.user_id]
            store["picker_mode"] = None
            store["profile_id"] = None
            if users:
                self._requests += 1
                request = f"dm-{self._requests}"
                text = (msg.get("text") or "").strip()
                self._pending_dm = (request, text) if text else None
                self._send({"op": "create_dm", "user_ids": users, "request": request})
        elif cmd == "join_channel":
            if msg.get("channel_id"):
                self._send({"op": "join", "room_id": ids.raw(msg["channel_id"])})
        elif cmd == "leave_channel":
            if rid:
                self._send({"op": "leave", "room_id": room})
                if store.get("channel_id") == rid:
                    store["channel_id"] = None
        elif cmd == "update_topic":
            if rid and isinstance(msg.get("topic"), str):
                self._send({"op": "set_topic", "room_id": room, "topic": msg["topic"].strip()})
        elif cmd == "refresh_backend":
            if store.get("channel_id"):
                self.open(store["channel_id"])
        elif cmd == "open_thread":
            if msg.get("channel_id") and msg["channel_id"] != store.get("channel_id"):
                self.open(str(msg["channel_id"]))
            store["thread_id"] = msg.get("message_id")
            store["focused_reply_id"] = None
            store["drawer"] = "thread"
        elif cmd == "jump_message":
            if msg.get("message_id"):
                self.open(rid, str(msg["message_id"]))
        else:
            self._handle_view_command(cmd, msg, store)

    def _handle_view_command(self, cmd, msg, store):
        if cmd == "set_view":
            if msg.get("view", "feed") in VIEWS:
                store["view"] = msg.get("view", "feed")
        elif cmd == "set_drawer":
            drawer = msg.get("drawer")
            if drawer in DRAWERS:
                store["drawer"] = None if (drawer == store.get("drawer") and not msg.get("force")) else drawer
                if drawer == "thread" and msg.get("thread_id"):
                    store["thread_id"] = msg["thread_id"]
        elif cmd == "toggle_star":
            rid = str(msg.get("channel_id") or store.get("channel_id") or "")
            if rid in store["channels"]:
                store["channels"][rid]["starred"] = not store["channels"][rid].get("starred")
        elif cmd == "open_profile":
            if str(msg.get("member_id") or "") in store["members"]:
                store["profile_id"] = str(msg["member_id"])
        elif cmd == "close_profile":
            store["profile_id"] = None
        elif cmd == "open_picker":
            store["picker_mode"] = msg.get("mode", "new-dm")
        elif cmd == "close_picker":
            store["picker_mode"] = None
        elif cmd == "dismiss_toast":
            store["toast"] = None
        elif cmd == "clear_focus":
            store["focused_message_id"] = None
            store["focused_reply_id"] = None
        elif cmd == "toggle_also_send":
            store["also_send"] = not bool(store.get("also_send"))
        elif cmd == "search_update":
            cfg = store.setdefault("search", {"query": "", "tokens": [], "sort": "newest"})
            if isinstance(msg.get("query"), str):
                cfg["query"] = msg["query"]
            if msg.get("sort") in ("newest", "oldest", "relevant", "relevance"):
                cfg["sort"] = "relevant" if msg["sort"] == "relevance" else msg["sort"]
            if msg.get("clear"):
                cfg["query"] = ""
                cfg["tokens"] = []
        elif cmd == "search_add_token":
            tok = msg.get("token")
            cfg = store.setdefault("search", {"query": "", "tokens": [], "sort": "newest"})
            if isinstance(tok, dict) and tok.get("id") and not any(t.get("id") == tok["id"] for t in cfg["tokens"]):
                cfg["tokens"].append(tok)
        elif cmd == "search_remove_token":
            cfg = store.setdefault("search", {"query": "", "tokens": [], "sort": "newest"})
            cfg["tokens"] = [t for t in cfg.get("tokens", []) if t.get("id") != msg.get("id")]
        elif cmd == "search_jump":
            # Ids are `room:message` or `room:message:reply`, all short ids.
            parts = str(msg.get("id") or "").split(":")
            if len(parts) >= 2:
                self.open(parts[0], parts[1])
                if len(parts) >= 3:
                    # A reply: open its thread on it.
                    store["thread_id"] = parts[1]
                    store["drawer"] = "thread"
                    store["focused_reply_id"] = parts[2]
