"""Every IRC network Chorus is connected to at once, one `IrcBackend` each.

Each network saves its settings to `irc/<id>.json` (mode 0600, never the
password). The pre-multi-network `irc.json` moves there on first load.
`blank` stands in while no network is open: it carries the last error and
the defaults the Connect to IRC dialog starts from.
"""

import json
import os
import re

from irc_backend import IrcBackend, parse_server


def network_id(host):
    return "irc-" + (re.sub(r"[^a-z0-9]+", "-", (host or "").lower()).strip("-") or "network")


class IrcNetworks:
    def __init__(self, folder, legacy_file=None, on_wake=None):
        self.folder = folder
        self._on_wake = on_wake
        self.nets = {}
        self.active_id = None
        self.fresh = False
        self._migrate(legacy_file)
        self.blank = IrcBackend(os.path.join(folder, ".blank.json"), on_wake=on_wake)
        self.blank.saved = self.last_saved()

    # -- saved settings -----------------------------------------------------------------------

    def _path(self, nid):
        return os.path.join(self.folder, f"{nid}.json")

    def _migrate(self, legacy_file):
        if not legacy_file or not os.path.exists(legacy_file):
            return
        try:
            with open(legacy_file, encoding="utf-8") as fh:
                data = json.load(fh)
            if isinstance(data, dict) and data.get("host"):
                os.makedirs(self.folder, exist_ok=True)
                os.replace(legacy_file, self._path(network_id(data["host"])))
        except (OSError, ValueError):
            pass

    def saved_networks(self):
        """Saved settings, most recently used first."""
        out = []
        try:
            names = [n for n in os.listdir(self.folder) if n.endswith(".json") and not n.startswith(".")]
        except OSError:
            return out
        for name in names:
            path = os.path.join(self.folder, name)
            try:
                with open(path, encoding="utf-8") as fh:
                    data = json.load(fh)
                if isinstance(data, dict) and data.get("host"):
                    out.append((os.path.getmtime(path), data))
            except (OSError, ValueError):
                continue
        return [data for _mtime, data in sorted(out, key=lambda item: -item[0])]

    def last_saved(self):
        saved = self.saved_networks()
        return saved[0] if saved else {}

    # -- the open network ---------------------------------------------------------------------

    @property
    def active(self):
        """The network on screen; `blank` while none is, or while adding a new one."""
        if self.fresh:
            return self.blank
        return self.nets.get(self.active_id) or self.blank

    def live(self):
        return [be for be in self.nets.values() if be.connected or be.status == "reconnecting"]

    def form_defaults(self):
        """What untouched fields of the Connect to IRC dialog fall back to."""
        if self.fresh:
            last = self.last_saved()
            return {"nick": last.get("nick", ""), "realname": last.get("realname", ""), "tls": True}
        return self.active.saved if self.active is not self.blank else self.blank.saved

    def connect(self, fields):
        """Open (or reopen) the network `fields` name; returns (ok, error, backend)."""
        host, _port, _tls = parse_server(fields.get("server", ""), tls=fields.get("tls", True), port=fields.get("port"))
        if not host:
            return False, "Enter an IRC server, such as irc.libera.chat", None
        nid = network_id(host)
        be = self.nets.get(nid) or IrcBackend(self._path(nid), on_wake=self._on_wake)
        ok, err = be.connect(**fields)
        if not ok:
            self.blank.error = err
            return False, err, None
        be.net_id = nid
        self.nets[nid] = be
        self.active_id = nid
        self.fresh = False
        return True, None, be

    def remove(self, nid, forget=False):
        be = self.nets.pop(nid, None)
        if be is None:
            return
        be.disconnect(forget=forget)
        self.blank.saved = self.last_saved()
        if self.active_id == nid:
            self.active_id = next(iter(self.nets), None)

    def step(self, rt):
        """Step every network; returns (changed, failures) where failures are (id, reason, backend)."""
        changed = False
        failures = []
        for nid, be in list(self.nets.items()):
            be.visible = rt.active_backend == "irc" and nid == self.active_id and not self.fresh
            if not (be.connected or be.status == "reconnecting"):
                continue
            if be.step(rt):
                changed = True
            reason = be.take_failure()
            if reason:
                self.blank.error = reason
                self.nets.pop(nid, None)
                if self.active_id == nid:
                    self.active_id = next(iter(self.nets), None)
                failures.append((nid, reason, be))
                changed = True
        return changed, failures

    def has_pending_work(self):
        return any(be.has_pending_work() for be in self.nets.values())

    def close(self):
        for be in self.nets.values():
            be.disconnect()
