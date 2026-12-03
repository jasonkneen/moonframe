"""Pure-stdlib HTTP client for stock `basecamp/once-campfire` servers.

Talks to an unmodified Campfire Rails instance using a normal browser
User-Agent (required by `AllowBrowser`), Origin/Sec-Fetch-Site headers
(required by `protect_from_forgery using: :header_only`), and a cookie jar
storing Campfire's signed `session_token` cookie.
"""

from http.cookiejar import Cookie, CookieJar
import json
import re
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode, urljoin, urlparse
from urllib.request import HTTPCookieProcessor, HTTPRedirectHandler, Request, build_opener
import uuid

from campfire_parse import (
    parse_messages,
    parse_meta,
    parse_room_page,
    parse_sidebar,
    parse_turbo_streams,
)


USER_AGENT = (
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) "
    "AppleWebKit/537.36 (KHTML, like Gecko) "
    "Chrome/131.0.0.0 Safari/537.36"
)


class CampfireError(Exception):
    def __init__(self, message, status=None):
        super().__init__(message)
        self.status = status


class _NoRedirectHandler(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def normalize_base_url(url):
    raw = (url or "").strip().rstrip("/")
    if not raw:
        raise CampfireError("Server URL is required")
    if "://" not in raw:
        raw = "https://" + raw
    parsed = urlparse(raw)
    if parsed.scheme not in ("http", "https") or not parsed.netloc:
        raise CampfireError(f"Invalid server URL: {url}")
    return raw


class CampfireClient:
    """Stateful HTTP session against a single `once-campfire` server."""

    def __init__(self, base_url, timeout=15.0):
        self.base_url = normalize_base_url(base_url)
        parsed = urlparse(self.base_url)
        self.origin = f"{parsed.scheme}://{parsed.netloc}"
        self.host = parsed.hostname or ""
        self.timeout = timeout
        self.cookies = CookieJar()
        self._opener = build_opener(HTTPCookieProcessor(self.cookies))
        self._no_redirect = build_opener(
            HTTPCookieProcessor(self.cookies),
            _NoRedirectHandler(),
        )

    def set_session_cookie(self, token):
        """Seed `session_token` directly (e.g. restored from disk or env)."""
        token = (token or "").strip()
        if not token:
            return
        parsed = urlparse(self.base_url)
        cookie = Cookie(
            version=0,
            name="session_token",
            value=token,
            port=None,
            port_specified=False,
            domain=parsed.hostname or "",
            domain_specified=False,
            domain_initial_dot=False,
            path="/",
            path_specified=True,
            secure=(parsed.scheme == "https"),
            expires=None,
            discard=False,
            comment=None,
            comment_url=None,
            rest={"HttpOnly": None},
            rfc2109=False,
        )
        self.cookies.set_cookie(cookie)

    def get_session_cookie(self):
        for c in self.cookies:
            if c.name == "session_token":
                return c.value
        return None

    def cookie_header(self):
        pairs = [f"{c.name}={c.value}" for c in self.cookies]
        return "; ".join(pairs)

    def cable_ws_url(self, cable_path="/cable"):
        full = urljoin(self.base_url + "/", cable_path.lstrip("/"))
        parsed = urlparse(full)
        ws_scheme = "wss" if parsed.scheme == "https" else "ws"
        path = parsed.path or "/cable"
        if parsed.query:
            path = f"{path}?{parsed.query}"
        return f"{ws_scheme}://{parsed.netloc}{path}"

    def _request(self, method, path, data=None, accept=None, follow_redirects=True):
        url = urljoin(self.base_url + "/", path.lstrip("/"))
        headers = {
            "User-Agent": USER_AGENT,
            "Origin": self.origin,
            "Referer": self.base_url + "/",
        }
        if method in ("POST", "PATCH", "PUT", "DELETE"):
            headers["Sec-Fetch-Site"] = "same-origin"
            headers["Sec-Fetch-Mode"] = "cors"
        if accept:
            headers["Accept"] = accept
        body = None
        if data is not None:
            body = urlencode(data, doseq=True).encode("utf-8")
            headers["Content-Type"] = "application/x-www-form-urlencoded; charset=utf-8"

        req = Request(url, data=body, headers=headers, method=method)
        opener = self._opener if follow_redirects else self._no_redirect
        try:
            with opener.open(req, timeout=self.timeout) as resp:
                raw = resp.read().decode("utf-8", errors="replace")
                return resp.status, dict(resp.headers.items()), raw, resp.geturl()
        except HTTPError as exc:
            raw = ""
            try:
                raw = exc.read().decode("utf-8", errors="replace")
            except OSError:
                pass
            finally:
                try:
                    exc.close()
                except OSError:
                    pass
            if not follow_redirects and exc.code in (301, 302, 303, 307, 308):
                return exc.code, dict(exc.headers.items()), raw, exc.geturl()
            raise CampfireError(f"HTTP {exc.code} on {method} {path}", status=exc.code) from exc
        except URLError as exc:
            raise CampfireError(f"Could not reach {self.base_url}: {exc.reason}") from exc
        except OSError as exc:
            raise CampfireError(f"Network error contacting {self.base_url}: {exc}") from exc

    def login(self, email, password):
        """Authenticate via `POST /session` and verify session cookie."""
        try:
            status, headers, _body, _final = self._request(
                "POST",
                "/session",
                data={"email_address": email, "password": password},
                accept="text/html,application/xhtml+xml",
                follow_redirects=False,
            )
        except CampfireError as exc:
            if exc.status == 401:
                raise CampfireError("Invalid email address or password", status=401) from exc
            if exc.status == 429:
                raise CampfireError("Too many login attempts — wait a moment and retry", status=429) from exc
            raise
        if status == 401:
            raise CampfireError("Invalid email address or password", status=401)
        if status == 429:
            raise CampfireError("Too many login attempts — wait a moment and retry", status=429)
        if status not in (200, 302, 303):
            raise CampfireError(f"Unexpected sign-in response (HTTP {status})", status=status)
        if not self.get_session_cookie():
            raise CampfireError("Sign-in did not return a session_token cookie", status=401)
        return self.fetch_home()

    def logout(self):
        try:
            self._request("DELETE", "/session", follow_redirects=False)
        except CampfireError:
            pass

    def fetch_home(self):
        """Fetch `/` (follows redirect to last room) and return parsed room + meta."""
        status, _hdrs, html, final_url = self._request(
            "GET",
            "/",
            accept="text/html,application/xhtml+xml",
            follow_redirects=True,
        )
        if "/session/new" in final_url or status == 401:
            raise CampfireError("Session expired or unauthorized", status=401)
        meta = parse_meta(html)
        if not meta.get("user_id"):
            raise CampfireError("Not signed in (missing current-user-id metadata)", status=401)
        return parse_room_page(html)

    def fetch_sidebar(self):
        """Fetch `/users/me/sidebar` and parse shared & direct rooms."""
        _status, _hdrs, html, final_url = self._request(
            "GET",
            "/users/me/sidebar",
            accept="text/html,application/xhtml+xml",
            follow_redirects=True,
        )
        if "/session/new" in final_url:
            raise CampfireError("Session expired", status=401)
        return parse_sidebar(html)

    def fetch_users(self):
        """Fetch `/autocompletable/users.json` (native Campfire JSON endpoint)."""
        _status, _hdrs, raw, _url = self._request(
            "GET",
            "/autocompletable/users.json",
            accept="application/json",
            follow_redirects=True,
        )
        try:
            data = json.loads(raw)
        except ValueError as exc:
            raise CampfireError("Server did not return JSON for user directory") from exc
        if not isinstance(data, list):
            return []
        return data

    def fetch_room(self, room_id, message_id=None):
        """Fetch `GET /rooms/:id` (or `/rooms/:id/@:message_id`) and parse room + messages."""
        if message_id:
            try:
                _status, _hdrs, html, final_url = self._request(
                    "GET",
                    f"/rooms/{room_id}/@{message_id}",
                    accept="text/html,application/xhtml+xml",
                    follow_redirects=True,
                )
                if "/session/new" in final_url:
                    raise CampfireError("Session expired", status=401)
                return parse_room_page(html)
            except CampfireError as exc:
                if exc.status != 404:
                    raise
        _status, _hdrs, html, final_url = self._request(
            "GET",
            f"/rooms/{room_id}",
            accept="text/html,application/xhtml+xml",
            follow_redirects=True,
        )
        if "/session/new" in final_url:
            raise CampfireError("Session expired", status=401)
        return parse_room_page(html)

    def fetch_messages(self, room_id, before=None, after=None):
        """Fetch a page of messages from `GET /rooms/:id/messages`."""
        params = {}
        if before:
            params["before"] = str(before)
        elif after:
            params["after"] = str(after)
        path = f"/rooms/{room_id}/messages"
        if params:
            path += "?" + urlencode(params)
        status, _hdrs, html, _url = self._request(
            "GET",
            path,
            accept="text/html",
            follow_redirects=True,
        )
        if status == 204 or not html.strip():
            return []
        return parse_messages(html)

    def send_message(self, room_id, body, client_message_id=None):
        """Send a message via `POST /rooms/:id/messages`. Returns parsed message if echoed."""
        cid = client_message_id or str(uuid.uuid4())
        _status, _hdrs, html, _url = self._request(
            "POST",
            f"/rooms/{room_id}/messages",
            data={
                "message[body]": body,
                "message[client_message_id]": cid,
            },
            accept="text/vnd.turbo-stream.html, text/html",
            follow_redirects=True,
        )
        for frame in parse_turbo_streams(html):
            msgs = parse_messages(frame["html"])
            if msgs:
                return msgs[0]
        msgs = parse_messages(html)
        return msgs[0] if msgs else None

    def edit_message(self, room_id, message_id, body):
        """Edit an existing message via `PATCH /rooms/:id/messages/:id`.

        Campfire answers the HTML form with a 302 to the message
        (`room_message_url`), which urllib refuses to follow for PATCH. Only
        a redirect back into the room counts as saved: one to `/session/new`
        (signed out) or anywhere else means the edit was not stored. The
        host is not compared: behind a proxy Campfire may name its own.
        """
        status, headers, _body, _url = self._request(
            "PATCH",
            f"/rooms/{room_id}/messages/{message_id}",
            data={"message[body]": body},
            accept="text/html, application/json",
            follow_redirects=False,
        )
        if status not in (301, 302, 303, 307, 308):
            return
        location = headers.get("Location") or headers.get("location") or ""
        target = urlparse(urljoin(self.base_url + "/", location))
        if target.path.startswith("/session"):
            raise CampfireError("Signed out of Campfire; sign in again to edit", status=401)
        if not target.path.startswith(f"/rooms/{room_id}/"):
            raise CampfireError(f"Edit was not saved (redirected to {target.path or location})", status=status)

    def delete_message(self, room_id, message_id):
        """Delete a message via `DELETE /rooms/:id/messages/:id`."""
        self._request(
            "DELETE",
            f"/rooms/{room_id}/messages/{message_id}",
            accept="text/vnd.turbo-stream.html, text/html",
            follow_redirects=True,
        )

    def add_boost(self, message_id, emoji):
        """Add an emoji boost via `POST /messages/:id/boosts`."""
        _status, _hdrs, html, _url = self._request(
            "POST",
            f"/messages/{message_id}/boosts",
            data={"boost[content]": emoji},
            accept="text/html",
            follow_redirects=True,
        )
        return html

    def remove_boost(self, message_id, boost_id):
        """Remove a boost via `DELETE /messages/:id/boosts/:boost_id`."""
        self._request(
            "DELETE",
            f"/messages/{message_id}/boosts/{boost_id}",
            accept="text/vnd.turbo-stream.html, text/html",
            follow_redirects=True,
        )

    def set_involvement(self, room_id, level):
        """Update room notification level (`everything`, `mentions`, `nothing`, `invisible`)."""
        self._request(
            "PATCH",
            f"/rooms/{room_id}/involvement",
            data={"involvement": level},
            accept="text/html",
            follow_redirects=True,
        )

    def create_room(self, name, private=False, user_ids=None):
        """Create an open or closed room and return the new room ID (if redirected)."""
        endpoint = "/rooms/closeds" if private else "/rooms/opens"
        data = [("room[name]", name)]
        for uid in (user_ids or []):
            data.append(("user_ids[]", str(uid)))
        status, headers, _body, final_url = self._request(
            "POST",
            endpoint,
            data=data,
            accept="text/html",
            follow_redirects=False,
        )
        loc = headers.get("Location") or headers.get("location") or final_url
        m = re.search(r"/rooms/(\d+)", loc or "")
        return m.group(1) if m else None

    def create_direct(self, user_ids):
        """Find or create a direct room via `POST /rooms/directs`. Returns room ID."""
        data = [("user_ids[]", str(uid)) for uid in user_ids]
        _status, headers, _body, final_url = self._request(
            "POST",
            "/rooms/directs",
            data=data,
            accept="text/html",
            follow_redirects=False,
        )
        loc = headers.get("Location") or headers.get("location") or final_url
        m = re.search(r"/rooms/(\d+)", loc or "")
        return m.group(1) if m else None

    def search(self, query):
        """Search messages via `GET /searches?q=...` and parse matching messages."""
        path = "/searches?" + urlencode({"q": query})
        _status, _hdrs, html, _url = self._request(
            "GET",
            path,
            accept="text/html",
            follow_redirects=True,
        )
        return parse_messages(html)
