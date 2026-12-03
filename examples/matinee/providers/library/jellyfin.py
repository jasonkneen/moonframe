"""A Jellyfin server's API, as much of it as Matinee uses: sign-in (with a
password or Quick Connect), the views, Continue Watching, Next Up, the
latest of each library, a library's titles, a show's seasons and episodes,
and artwork. Standard library only."""

import http.client
import json
import re
import socket
import threading
import time
import urllib.parse

import log

CLIENT = "Matinee"
VERSION = "0.1"
TIMEOUT = 15
# Fields asked for with every item.
FIELDS = "Overview,ProductionYear,RunTimeTicks,UserData,ImageTags,BackdropImageTags,SeriesName,ParentIndexNumber,IndexNumber,SeriesId,SeasonId,ParentBackdropImageTags,ParentBackdropItemId,SeriesPrimaryImageTag,DateCreated,Genres,PremiereDate"
TICKS = 10_000_000


class Error(Exception):
    pass


class Insecure(Error):
    """The server answers only over plain HTTP, and the user hasn't said
    to sign in that way: `address` is where it answers."""

    def __init__(self, address):
        super().__init__(f"{address} answers only over plain HTTP")
        self.address = address


def address_of(text):
    """`host`, `host:port` or a full address, as `http://host:8096`."""
    text = text.strip().rstrip("/")
    if "://" not in text:
        text = "http://" + text
    parts = urllib.parse.urlsplit(text)
    if parts.port is None and parts.scheme == "http":
        text = f"{parts.scheme}://{parts.hostname}:8096{parts.path}"
    return text


def candidates(text):
    """Where to look for a server the user typed: as typed when it names a
    scheme, else HTTPS first (on the port given, or Jellyfin's 8920 and
    443), plain HTTP (the port given, or 8096) last."""
    text = text.strip().rstrip("/")
    if "://" in text:
        return [address_of(text)]
    parts = urllib.parse.urlsplit("//" + text)
    host, port, path = parts.hostname or "", parts.port, parts.path
    # An IPv6 address keeps its brackets in an address.
    if ":" in host:
        host = f"[{host}]"
    if port:
        return [f"https://{host}:{port}{path}", f"http://{host}:{port}{path}"]
    return [f"https://{host}:8920{path}", f"https://{host}{path}", f"http://{host}:8096{path}"]


def reach(text, device, allow_http=False):
    """The first of `candidates(text)` that answers as Jellyfin, and what it
    says of itself: a password then crosses HTTPS whenever the server
    offers it. Plain HTTP only when the user typed `http://` or said to
    (`allow_http`); else `Insecure`, for the app to ask."""
    failure = None
    explicit = text.strip().lower().startswith("http://")
    for address in candidates(text):
        server = Server(address, device, timeout=4)
        try:
            info = server.public_info()
        except Error as error:
            failure = error
            continue
        server.timeout = TIMEOUT
        server.forget_connection()
        if not address.startswith("https://"):
            if not (explicit or allow_http):
                raise Insecure(address)
            log.line(f"{address} answers only over plain HTTP: the password and token cross the network unencrypted")
        return server, info
    raise failure or Error(f"can't reach {text}")


def discover(wait=1.5):
    """Servers on this network that answer Jellyfin's broadcast (UDP 7359)."""
    found = {}
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
        sock.settimeout(wait)
        sock.sendto(b"who is JellyfinServer?", ("255.255.255.255", 7359))
        while True:
            data, _ = sock.recvfrom(4096)
            server = json.loads(data)
            # Anyone on the network can answer, so its scheme isn't the
            # user's choice: dropped, HTTPS is tried first and plain HTTP
            # still asks.
            address = re.sub(r"^[a-zA-Z]+://", "", server.get("Address") or "")
            found[server["Id"]] = {"id": server["Id"], "name": server.get("Name"), "address": address}
    except (OSError, ValueError, KeyError):
        pass
    finally:
        sock.close()
    return list(found.values())


class Answer:
    def __init__(self, status, body):
        self.status, self.body = status, body


class Server:
    def __init__(self, address, device, token=None, user_id=None, timeout=TIMEOUT):
        self.address = address_of(address)
        self.timeout = timeout
        self.device = device
        self.token = token
        self.user_id = user_id
        # One kept-alive connection per thread: a far server costs a round
        # trip for each new connection.
        self._connections = threading.local()

    def _connection(self):
        connection = getattr(self._connections, "connection", None)
        if connection is None:
            parts = urllib.parse.urlsplit(self.address)
            kind = http.client.HTTPSConnection if parts.scheme == "https" else http.client.HTTPConnection
            connection = kind(parts.hostname, parts.port, timeout=self.timeout)
            self._connections.connection = connection
        return connection

    def forget_connection(self):
        connection = getattr(self._connections, "connection", None)
        if connection is not None:
            connection.close()
        self._connections.connection = None

    def fetch(self, method, path, body=None, headers=None):
        """Sends a request over this thread's connection, opening it again
        once if the server closed it while idle."""
        prefix = urllib.parse.urlsplit(self.address).path.rstrip("/")
        for attempt in (1, 2):
            connection = self._connection()
            try:
                connection.request(method, prefix + path, body=body, headers=headers or {})
                response = connection.getresponse()
                return Answer(response.status, response.read())
            except (http.client.HTTPException, OSError):
                self.forget_connection()
                if attempt == 2:
                    raise
        raise OSError("unreachable")

    def authorization(self):
        value = f'MediaBrowser Client="{CLIENT}", Device="Mac", DeviceId="{self.device}", Version="{VERSION}"'
        if self.token:
            value += f', Token="{self.token}"'
        return value

    def call(self, method, path, params=None, body=None):
        target = path
        if params:
            target += "?" + urllib.parse.urlencode({k: v for k, v in params.items() if v is not None})
        data = None if body is None else json.dumps(body).encode()
        headers = {"Authorization": self.authorization()}
        if data is not None:
            headers["Content-Type"] = "application/json"
        began = time.monotonic()
        shown = f"{method} {self.address}{path}"
        try:
            answer = self.fetch(method, target, data, headers)
        except OSError as error:
            log.line(f"{shown} -> failed after {time.monotonic() - began:.2f}s: {error!r}")
            raise Error(f"can't reach {self.address}: {error}") from error
        took = time.monotonic() - began
        if answer.status >= 400:
            detail = answer.body[:300].decode(errors="replace").strip()
            log.line(f"{shown} -> {answer.status} in {took:.2f}s: {detail}")
            if answer.status == 401 and path.startswith("/Users/AuthenticateByName"):
                raise Error("wrong user or password")
            if answer.status == 401 and path.startswith("/QuickConnect"):
                raise Error("Quick Connect is off on this server, or the code expired")
            if answer.status == 401:
                raise Error("signed out: sign in again")
            raise Error(f"{self.address} answered {answer.status}{': ' + detail if detail else ''}")
        log.line(f"{shown} -> {answer.status} in {took:.2f}s, {len(answer.body)} bytes")
        try:
            return json.loads(answer.body) if answer.body else None
        except ValueError as error:
            log.line(f"{shown}: not JSON: {answer.body[:200]!r}")
            raise Error(f"{self.address} isn't answering as Jellyfin does") from error

    def public_info(self):
        return self.call("GET", "/System/Info/Public")

    def _signed_in(self, answer):
        self.token = answer["AccessToken"]
        self.user_id = answer["User"]["Id"]
        return answer["User"]["Name"]

    def sign_in(self, user, password):
        return self._signed_in(self.call("POST", "/Users/AuthenticateByName", body={"Username": user, "Pw": password}))

    def quick_connect(self):
        """A code to approve in another signed-in client, and its secret."""
        answer = self.call("POST", "/QuickConnect/Initiate")
        return answer["Code"], answer["Secret"]

    def quick_connect_done(self, secret):
        """The user's name once the code was approved, else `None`."""
        state = self.call("GET", "/QuickConnect/Connect", {"secret": secret})
        if not state.get("Authenticated"):
            return None
        return self._signed_in(self.call("POST", "/Users/AuthenticateWithQuickConnect", body={"Secret": secret}))

    def views(self):
        return self.call("GET", "/UserViews", {"userId": self.user_id})["Items"]

    def resume(self, limit=12):
        return self.call("GET", "/UserItems/Resume", {"userId": self.user_id, "limit": limit, "mediaTypes": "Video", "fields": FIELDS})["Items"]

    def next_up(self, limit=12):
        return self.call("GET", "/Shows/NextUp", {"userId": self.user_id, "limit": limit, "fields": FIELDS})["Items"]

    def latest(self, parent, limit=16):
        return self.call("GET", "/Items/Latest", {"userId": self.user_id, "parentId": parent, "limit": limit, "fields": FIELDS})

    def titles(self, parent, page=1000):
        """Every title of a library, a page at a time until the server's
        total is covered."""
        items, total = [], None
        while total is None or len(items) < total:
            answer = self.call(
                "GET",
                "/Items",
                {
                    "userId": self.user_id,
                    "parentId": parent,
                    "recursive": "true",
                    "includeItemTypes": "Movie,Series",
                    "sortBy": "SortName",
                    "startIndex": len(items),
                    "limit": page,
                    "fields": FIELDS,
                },
            )
            found = answer.get("Items") or []
            total = answer.get("TotalRecordCount", len(items) + len(found))
            items += found
            if not found:
                break
        return items

    def next_up_for(self, series):
        """The episode to watch next in a show, if any."""
        return self.call("GET", "/Shows/NextUp", {"userId": self.user_id, "seriesId": series, "limit": 1, "fields": FIELDS})["Items"]

    def recently(self, sort, filters=None, limit=60):
        """Episodes and films by `sort` (DatePlayed, DateCreated), newest
        first: what a week's board shows."""
        return self.call(
            "GET",
            "/Items",
            {
                "userId": self.user_id,
                "recursive": "true",
                "includeItemTypes": "Episode,Movie",
                "sortBy": sort,
                "sortOrder": "Descending",
                "filters": filters,
                "limit": limit,
                "fields": FIELDS,
            },
        )["Items"]

    def upcoming(self, limit=60):
        """Episodes of the shows in the library that air soon."""
        return self.call("GET", "/Shows/Upcoming", {"userId": self.user_id, "limit": limit, "fields": FIELDS})["Items"]

    def item(self, item):
        return self.call("GET", f"/Items/{item}", {"userId": self.user_id, "fields": FIELDS})

    def seasons(self, series):
        return self.call("GET", f"/Shows/{series}/Seasons", {"userId": self.user_id, "fields": FIELDS})["Items"]

    def episodes(self, series, season):
        return self.call("GET", f"/Shows/{series}/Episodes", {"userId": self.user_id, "seasonId": season, "fields": FIELDS})["Items"]

    def mark_played(self, item, played):
        self.call("POST" if played else "DELETE", f"/UserPlayedItems/{item}", {"userId": self.user_id})

    def image(self, item, kind, tag, width):
        """The bytes of an item's image, resized by the server."""
        query = urllib.parse.urlencode({"tag": tag, "maxWidth": width, "quality": 90})
        answer = self.fetch("GET", f"/Items/{item}/Images/{kind}?{query}", headers={"Authorization": self.authorization()})
        if answer.status != 200:
            raise Error(f"artwork answered {answer.status}")
        return answer.body
