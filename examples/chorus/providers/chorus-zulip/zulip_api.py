"""A small client for Zulip's REST API (https://zulip.com/api/), on the
standard library alone."""

import base64
import json
import urllib.error
import urllib.parse
import urllib.request


class _NoRedirects(urllib.request.HTTPRedirectHandler):
    """Refuses redirects: urllib would carry the Authorization header (and a
    sign-in's password) to wherever the server points, another host or
    plain HTTP included."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise ZulipError(f"{req.full_url} redirects to {newurl}: give that address as the server")


_OPENER = urllib.request.build_opener(_NoRedirects)


class ZulipError(Exception):
    def __init__(self, message, code=None):
        super().__init__(message)
        self.code = code


def normalize_server(server):
    """`chat.example.com` → `https://chat.example.com`, without a trailing /."""
    server = (server or "").strip().rstrip("/")
    if server and "://" not in server:
        server = "https://" + server
    return server


class Zulip:
    # Certificates are always checked; a test server's own goes in through
    # SSL_CERT_FILE, which Python's default context reads.
    def __init__(self, server, email="", api_key=""):
        self.server = normalize_server(server)
        self.email = email
        self.api_key = api_key

    def call(self, method, path, params=None, timeout=30):
        """Calls `/api/v1/<path>` and returns its JSON, or raises ZulipError."""
        url = f"{self.server}/api/v1/{path.lstrip('/')}"
        data = None
        encoded = urllib.parse.urlencode(
            {k: (json.dumps(v) if isinstance(v, (list, dict, bool)) else v) for k, v in (params or {}).items()}
        )
        if method == "GET" and encoded:
            url += "?" + encoded
        elif encoded:
            data = encoded.encode("utf-8")
        request = urllib.request.Request(url, data=data, method=method)
        request.add_header("User-Agent", "Chorus (Moonframe)")
        if self.email and self.api_key:
            token = base64.b64encode(f"{self.email}:{self.api_key}".encode()).decode()
            request.add_header("Authorization", f"Basic {token}")
        try:
            with _OPENER.open(request, timeout=timeout) as response:
                body = response.read()
        except ZulipError:
            raise
        except urllib.error.HTTPError as exc:
            body = exc.read()
            try:
                payload = json.loads(body)
            except ValueError:
                raise ZulipError(f"{exc.code} {exc.reason}") from None
            raise ZulipError(payload.get("msg") or str(exc.code), payload.get("code")) from None
        except (urllib.error.URLError, OSError) as exc:
            raise ZulipError(f"could not reach {self.server}: {getattr(exc, 'reason', exc)}") from None
        try:
            payload = json.loads(body)
        except ValueError:
            raise ZulipError(f"{self.server} did not answer as a Zulip server") from None
        if payload.get("result") != "success":
            raise ZulipError(payload.get("msg") or "request refused", payload.get("code"))
        return payload

    # ----- the calls Chorus makes --------------------------------------

    def fetch_api_key(self, email, password):
        return self.call("POST", "fetch_api_key", {"username": email, "password": password})

    def me(self):
        return self.call("GET", "users/me")

    def register(self):
        return self.call("POST", "register", {
            "event_types": ["message", "reaction", "update_message", "delete_message", "typing",
                            "subscription", "realm_user", "stream"],
            "fetch_event_types": ["message", "subscription", "realm_user", "recent_private_conversations",
                                  "realm", "update_message_flags"],
            "apply_markdown": False,
            "client_gravatar": True,
            "include_subscribers": True,
            # Messages in general chat come with an empty topic, not its name.
            "client_capabilities": {"notification_settings_null": False, "empty_topic_name": True},
        })

    def events(self, queue_id, last_event_id):
        return self.call("GET", "events", {"queue_id": queue_id, "last_event_id": last_event_id}, timeout=120)

    def messages(self, narrow, anchor="newest", before=100):
        return self.call("GET", "messages", {
            "anchor": anchor, "num_before": before, "num_after": 0,
            "narrow": narrow, "apply_markdown": False, "client_gravatar": True,
            "allow_empty_topic_name": True,
        })["messages"]

    def send_stream(self, stream_id, topic, content):
        return self.call("POST", "messages", {"type": "stream", "to": stream_id, "topic": topic, "content": content})

    def send_direct(self, user_ids, content):
        return self.call("POST", "messages", {"type": "direct", "to": [int(u) for u in user_ids], "content": content})

    def edit(self, message_id, content):
        return self.call("PATCH", f"messages/{int(message_id)}", {"content": content})

    def delete(self, message_id):
        return self.call("DELETE", f"messages/{int(message_id)}")

    def react(self, message_id, name, code, add):
        params = {"emoji_name": name, "emoji_code": code, "reaction_type": "unicode_emoji"}
        return self.call("POST" if add else "DELETE", f"messages/{int(message_id)}/reactions", params)

    def mark_read(self, message_ids):
        if message_ids:
            self.call("POST", "messages/flags", {"messages": [int(m) for m in message_ids], "op": "add", "flag": "read"})

    def subscribe(self, name, private=False):
        return self.call("POST", "users/me/subscriptions", {
            "subscriptions": [{"name": name, "description": ""}], "invite_only": bool(private),
        })

    def unsubscribe(self, name):
        return self.call("DELETE", "users/me/subscriptions", {"subscriptions": [name]})

    def set_description(self, stream_id, description):
        return self.call("PATCH", f"streams/{int(stream_id)}", {"description": description})

    def typing(self, stream_id, topic, start):
        return self.call("POST", "typing", {
            "op": "start" if start else "stop", "type": "stream", "stream_id": int(stream_id), "topic": topic,
        })
