"""Every IRC network Chorus is connected to at once, one `IrcBackend` each.

Each network saves its settings to `irc/<id>.json` (mode 0600, never the
password). The pre-multi-network `irc.json` moves there on first load.
`blank` stands in for the Connect to IRC dialog while it is not about an
open network: adding another one, retrying one that failed, or signing in
to a saved one. It carries that attempt's settings and error.
"""

import hashlib
import json
import os
import re

from irc_backend import PORT_ERROR, IrcBackend, parse_server, split_channels, valid_port


# The only ids that ever name a file: what `network_id` makes, nothing a message invents.
_ID_RE = re.compile(r"^irc-[a-z0-9-]{1,40}-[0-9]{1,5}-[0-9a-f]{6}$")


def network_id(host, port):
    """A stable id per server address: host and port, plus a digest so that
    `irc.example.net` and `irc-example.net` never share one."""
    host = (host or "").strip().lower()
    slug = re.sub(r"[^a-z0-9]+", "-", host).strip("-")[:40] or "network"
    digest = hashlib.sha1(f"{host}:{port}".encode("utf-8")).hexdigest()[:6]
    return f"irc-{slug}-{port}-{digest}"


def saved_id(saved):
    return network_id(saved.get("host"), saved.get("port") or 6697)


class IrcNetworks:
    def __init__(self, folder, legacy_file=None, on_wake=None):
        self.folder = folder
        self._on_wake = on_wake
        self.nets = {}
        self.active_id = None
        self.fresh = False
        self.retry = None
        self._migrate(legacy_file)
        self.blank = IrcBackend(os.path.join(folder, ".blank.json"), on_wake=on_wake)
        self.blank.saved = self.last_saved()

    # -- saved settings -----------------------------------------------------------------------

    def _path(self, nid):
        if not isinstance(nid, str) or not _ID_RE.match(nid):
            raise ValueError(f"not a network id: {nid!r}")
        return os.path.join(self.folder, f"{nid}.json")

    def known(self, nid):
        """True for an open network or a saved one; never for a path a message made up."""
        if not isinstance(nid, str) or not _ID_RE.match(nid):
            return False
        return nid in self.nets or any(saved == nid for saved, _settings in self.offline())

    def _migrate(self, legacy_file):
        if not legacy_file or not os.path.exists(legacy_file):
            return
        try:
            with open(legacy_file, encoding="utf-8") as fh:
                data = json.load(fh)
            if isinstance(data, dict) and data.get("host"):
                os.makedirs(self.folder, exist_ok=True)
                os.replace(legacy_file, self._path(saved_id(data)))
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

    def offline(self):
        """Saved networks that are not open, as (id, settings)."""
        return [(saved_id(s), s) for s in self.saved_networks() if saved_id(s) not in self.nets]

    def last_saved(self):
        saved = self.saved_networks()
        return saved[0] if saved else {}

    def forget(self, nid):
        """Disconnect and delete a known network's settings; returns False for anything else."""
        if not self.known(nid):
            return False
        self.remove(nid, forget=True)
        try:
            os.remove(self._path(nid))
        except OSError:
            pass
        self.blank.saved = self.last_saved()
        return True

    # -- what is on screen, and what the dialog is about --------------------------------------

    @property
    def active(self):
        """The network on screen (`blank` while none is)."""
        return self.nets.get(self.active_id) or self.blank

    def form_backend(self):
        """The backend the Connect to IRC dialog shows: the open network, or `blank`
        while adding, retrying, or signing in to a saved network."""
        if self.fresh or self.retry is not None:
            return self.blank
        return self.active

    def form_defaults(self):
        """What untouched fields of the Connect to IRC dialog fall back to."""
        if self.retry is not None:
            return self.retry
        if self.fresh:
            last = self.last_saved()
            return {"nick": last.get("nick", ""), "realname": last.get("realname", ""), "tls": True}
        return self.active.saved if self.active is not self.blank else self.blank.saved

    def ask_again(self, settings, error=None):
        """Point the dialog at `settings` (a failed attempt, or a saved network
        that needs its password), keeping the open network untouched."""
        self.retry = dict(settings)
        # Saved settings keep channels as a list; a form attempt may carry "#a, #b".
        self.retry["channels"] = split_channels(self.retry.get("channels", []))
        self.blank.error = error

    def close_form(self):
        self.fresh = False
        self.retry = None

    def live(self):
        return [be for be in self.nets.values() if be.connected or be.status == "reconnecting"]

    # -- connections ---------------------------------------------------------------------------

    def connect(self, fields):
        """Open (or reopen) the network `fields` name; returns (ok, error, backend)."""
        host, port, _tls = parse_server(fields.get("server", ""), tls=fields.get("tls", True), port=fields.get("port"))
        if not host:
            self.blank.error = "Enter an IRC server, such as irc.libera.chat"
            return False, self.blank.error, None
        if not valid_port(port):
            self.blank.error = PORT_ERROR
            return False, PORT_ERROR, None
        nid = network_id(host, port)
        be = self.nets.get(nid) or IrcBackend(self._path(nid), on_wake=self._on_wake)
        ok, err = be.connect(**fields)
        if not ok:
            self.blank.error = err
            return False, err, None
        be.net_id = nid
        self.nets[nid] = be
        self.active_id = nid
        self.close_form()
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
            be.visible = rt.active_backend == "irc" and nid == self.active_id
            if not (be.connected or be.status == "reconnecting"):
                continue
            if be.step(rt):
                changed = True
            reason = be.take_failure()
            if reason:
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
