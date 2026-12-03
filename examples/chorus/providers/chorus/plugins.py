"""The chat backends plugged into Chorus (../../BACKENDS.md), and the
outbox of commands for them.

Providers cannot message each other, so the `backends` mod relays both
ways: each event a `chorus-<id>` provider publishes reaches `event`, and the
commands queued here go out in the snapshot's `outbox`, which the mod sends
on and acknowledges with `ack`.
"""

import json
import os
import secrets
import sys

from plugin_backend import PluginBackend

# The most commands waiting for the relay; older ones are dropped.
OUTBOX_LIMIT = 64

# The mod that relays for the backends; only it may speak for them.
RELAY = "backends"
RELAY_ONLY = ("backend_event", "outbox_ack", "backend_signing_in", "backend_disconnect")
# Backends built into the chorus provider; no plugged-in one takes their ids.
BUILT_IN = ("demo", "campfire", "irc")


class Plugins:
    def __init__(self, resume_file):
        self.backends = {}
        self.resume_file = resume_file
        self.epoch = secrets.token_hex(4)
        self.seq = 0
        self.items = []
        self.resume = self._read_resume()

    def _read_resume(self):
        try:
            with open(self.resume_file, encoding="utf-8") as fh:
                value = json.load(fh).get("backend")
            return value if isinstance(value, str) else None
        except (OSError, ValueError, AttributeError):
            return None

    def remember(self, backend_id):
        """The backend to sign in to again at the next launch, or None."""
        if backend_id == self.resume:
            return
        self.resume = backend_id
        try:
            os.makedirs(os.path.dirname(self.resume_file), exist_ok=True)
            with open(self.resume_file, "w", encoding="utf-8") as fh:
                json.dump({"backend": backend_id}, fh)
        except OSError:
            pass

    def get(self, backend_id):
        backend_id = str(backend_id or "")
        if not backend_id or backend_id in BUILT_IN:
            return None
        if backend_id not in self.backends:
            self.backends[backend_id] = PluginBackend(backend_id, self.queue)
        return self.backends[backend_id]

    def known(self, backend_id):
        return self.backends.get(backend_id)

    # ----- the outbox ------------------------------------------------------

    def queue(self, backend_id, message):
        self.seq += 1
        self.items.append({"seq": self.seq, "backend": backend_id, "msg": message})
        del self.items[:-OUTBOX_LIMIT]

    def ack(self, epoch, seq):
        if epoch == self.epoch and isinstance(seq, int):
            self.items = [item for item in self.items if item["seq"] > seq]

    def outbox(self):
        return {"epoch": self.epoch, "items": list(self.items)}

    # ----- events ----------------------------------------------------------

    def event(self, backend_id, event, active):
        """Applies an event from `chorus-<backend_id>`. On a backend's first
        `hello`, signs in again to the one used last, if Chorus is idle."""
        backend = self.get(backend_id)
        if backend is None:
            return False
        first = not backend.info
        changed = backend.apply(event)
        if (
            first
            and isinstance(event, dict)
            and event.get("ev") == "hello"
            and self.resume == backend.id
            and backend.saved
            and active == "demo"
        ):
            backend.restore()
        return changed

    def statuses(self):
        """Every backend that said hello, for the views, by title."""
        ready = [b for b in self.backends.values() if b.info]
        return [b.status_dict() for b in sorted(ready, key=lambda b: b.title.lower())]

    def pending(self):
        return any(b.has_pending_work() for b in self.backends.values())

    # ----- the runtime's side ---------------------------------------------

    def step(self, rt):
        """Shows each backend's notices, and switches to one once a sign-in
        the user asked for goes through (or back to Demo Mode when the
        active one signs out)."""
        changed = False
        for backend in self.backends.values():
            for text, tone in backend.notices:
                rt.set_toast(text, "accent" if tone == "accent" else "muted")
                changed = True
            backend.notices = []
            if backend.just_connected:
                backend.just_connected = False
                if rt.campfire.connected:
                    rt.campfire.disconnect(clear_saved=False)
                if rt.active_backend == "irc":
                    rt.irc.disconnect()
                previous = self.known(rt.active_backend)
                if previous is not None and previous is not backend and previous.connected:
                    # One plug-in at a time: the one left stops, so it neither
                    # syncs nor marks read a room nobody looks at any more.
                    previous.disconnect(clear_saved=False)
                rt.clear_pending_replies()
                rt.active_backend = backend.id
                self.remember(backend.id)
                rt.set_toast(f"Connected to {backend.title} ({backend._server_name()})")
                changed = True
            if backend.dropped:
                backend.dropped = False
                if rt.active_backend == backend.id:
                    rt.active_backend = "demo"
                    rt.demo_store["demo_mode"] = True
                    rt.set_toast(f"{backend.title}: {backend.error or 'signed out'} — back in Demo Mode", "muted")
                changed = True
        return changed

    def leave(self, rt):
        """Stops the active backend (its session kept) as Chorus switches
        to Demo Mode or Campfire."""
        backend = self.known(rt.active_backend)
        if backend is not None and backend.connected:
            backend.disconnect(clear_saved=False)
        self.remember(None)

    def handle(self, rt, msg, sender=""):
        """Handles the commands about backends themselves; False for the
        rest, which go to the active backend. A backend's events, the relay's
        acknowledgements and sign-in news count only from the relay mod, so
        another mod can't pass itself off as a server."""
        cmd = msg.get("cmd")
        if cmd in RELAY_ONLY and sender != RELAY:
            print(f"chorus: ignored {cmd} from {sender or 'the app'}", file=sys.stderr)
            return True
        if cmd == "backend_event":
            self.event(msg.get("backend"), msg.get("event"), rt.active_backend)
            return True
        if cmd == "outbox_ack":
            self.ack(msg.get("epoch"), msg.get("seq"))
            return True
        # Only a backend's own events make it known; commands name known ones.
        backend = self.known(msg.get("backend"))
        if backend is None:
            return False
        if cmd == "backend_signing_in":
            backend.signing_in()
        elif cmd == "backend_disconnect":
            backend.disconnect(clear_saved=bool(msg.get("forget")))
            if rt.active_backend == backend.id:
                rt.active_backend = "demo"
                rt.demo_store["demo_mode"] = True
            self.remember(None)
            rt.set_toast(f"Signed out of {backend.title} — back in Demo Mode", "muted")
        elif cmd == "switch_backend":
            if rt.active_backend not in ("demo", backend.id):
                self.leave(rt)
            if rt.campfire.connected:
                rt.campfire.disconnect(clear_saved=False)
            if rt.active_backend == "irc":
                rt.irc.disconnect()
            if backend.connected:
                rt.active_backend = backend.id
                self.remember(backend.id)
                rt.set_toast(f"Switched to {backend.title}")
            elif backend.saved:
                backend.restore()
                rt.set_toast(f"Reconnecting to {backend.title}…")
        else:
            return False
        return True
