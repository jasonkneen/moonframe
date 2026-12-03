"""HTML and Turbo Stream parsers for stock `basecamp/once-campfire` servers.

Campfire's human-user surface serves semantic Hotwire/Turbo HTML rather than
JSON (except `/autocompletable/users.json`). This module extracts structured
rooms, messages, boosts (reactions), metadata, and ActionCable Turbo Stream
frames using only Python's standard library.
"""

from html import unescape
from html.parser import HTMLParser
import re


_ROOM_HREF_RE = re.compile(r"/rooms/(\d+)(?:/@(\d+))?")
_EDIT_ROOM_RE = re.compile(r"/rooms/(opens|closeds|directs)/(\d+)/edit")
_BOOST_ID_RE = re.compile(r"^boost_(\d+)$")
# Campfire's Message#to_key is its client_message_id (a UUID; older or bot
# messages may have other strings), so every message DOM id is keyed by it:
# message_<key>, presentation_message_<key>, boosts_message_<key>. The numeric
# id is only in `data-message-id`.
MESSAGE_KEY = r"([A-Za-z0-9_-]+)"
_LIST_ROOM_RE = re.compile(r"^list_room_(\d+)$")
_TURBO_STREAM_RE = re.compile(
    r"<turbo-stream\b([^>]*)>(.*?)</turbo-stream>",
    re.IGNORECASE | re.DOTALL,
)
_TEMPLATE_RE = re.compile(
    r"<template\b[^>]*>(.*?)</template>",
    re.IGNORECASE | re.DOTALL,
)
_ATTR_RE = re.compile(r'([a-zA-Z0-9_:-]+)\s*=\s*(?:"([^"]*)"|\'([^\']*)\'|([^\s>]+))')
_VOID_TAGS = frozenset({
    "area",
    "base",
    "br",
    "col",
    "embed",
    "hr",
    "img",
    "input",
    "link",
    "meta",
    "param",
    "source",
    "track",
    "wbr",
})


def _fence_for_code(code):
    longest = 0
    for m in re.finditer(r"`+", code):
        if len(m.group(0)) > longest:
            longest = len(m.group(0))
    return "`" * max(3, longest + 1)


def _parse_attrs(raw):
    attrs = {}
    for m in _ATTR_RE.finditer(raw or ""):
        key = m.group(1).lower()
        val = m.group(2) if m.group(2) is not None else (
            m.group(3) if m.group(3) is not None else (m.group(4) or "")
        )
        attrs[key] = unescape(val)
    return attrs


def _has_class(attrs, cls_name):
    classes = (attrs.get("class") or "").split()
    return cls_name in classes


def parse_meta(html):
    """Extract page meta tags, title, and Turbo Cable stream sources."""
    info = {
        "user_id": None,
        "user_name": None,
        "room_id": None,
        "cable_url": "/cable",
        "title": None,
        "streams": [],
    }
    for m in re.finditer(r"<meta\b([^>]*)>", html, re.IGNORECASE):
        attrs = _parse_attrs(m.group(1))
        name = attrs.get("name")
        content = attrs.get("content")
        if name == "current-user-id" and content:
            info["user_id"] = content.strip()
        elif name == "current-user-name" and content:
            info["user_name"] = content.strip()
        elif name == "current-room-id" and content:
            info["room_id"] = content.strip()
        elif name == "action-cable-url" and content:
            info["cable_url"] = content.strip()

    title_m = re.search(r"<title\b[^>]*>(.*?)</title>", html, re.IGNORECASE | re.DOTALL)
    if title_m:
        info["title"] = unescape(re.sub(r"\s+", " ", title_m.group(1))).strip()

    for m in re.finditer(r"<turbo-cable-stream-source\b([^>]*)>", html, re.IGNORECASE):
        attrs = _parse_attrs(m.group(1))
        signed = attrs.get("signed-stream-name")
        channel = attrs.get("channel") or "Turbo::StreamsChannel"
        if signed:
            info["streams"].append({"channel": channel, "signed_stream_name": signed})

    return info


class _MarkdownConverter(HTMLParser):
    """Convert Campfire Action Text / Lexxy HTML fragments to clean Markdown."""

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.parts = []
        self.attachments = []
        self._stack = []
        self._link_href = None
        self._link_buf = None
        self._pre_depth = 0
        self._pre_buf = None
        self._skip_depth = 0

    def handle_starttag(self, tag, attrs):
        tag = tag.lower()
        attr = dict(attrs)
        is_void = tag in _VOID_TAGS
        if self._skip_depth > 0:
            if not is_void:
                self._skip_depth += 1
            return
        if tag in ("script", "style"):
            self._skip_depth = 1
            return
        if _has_class(attr, "for-screen-reader"):
            if not is_void:
                self._skip_depth = 1
            return

        if not is_void:
            self._stack.append(tag)

        if self._pre_depth > 0:
            if tag == "pre":
                self._pre_depth += 1
            elif tag == "br" and self._pre_buf is not None:
                self._pre_buf.append("\n")
            return

        if tag in ("strong", "b"):
            self._emit("**")
        elif tag in ("em", "i"):
            self._emit("*")
        elif tag == "del" or tag == "s":
            self._emit("~~")
        elif tag == "pre":
            self._pre_depth = 1
            self._pre_buf = []
        elif tag == "code":
            self._emit("`")
        elif tag == "br":
            self._emit("\n")
        elif tag == "blockquote":
            self._emit("\n> ")
        elif tag == "li":
            self._emit("\n- ")
        elif tag == "a":
            href = (attr.get("href") or "").strip()
            if _has_class(attr, "attachment__download") or "/rails/active_storage/" in href:
                name = attr.get("download") or href.rsplit("/", 1)[-1] or "attachment"
                self.attachments.append({"name": name, "url": href, "kind": "doc"})
            self._link_href = href
            self._link_buf = []
        elif tag == "img":
            src = (attr.get("src") or "").strip()
            alt = (attr.get("alt") or "").strip()
            if src and "/rails/active_storage/" in src:
                self.attachments.append({"name": alt or "image", "url": src, "kind": "image"})
            elif alt and not alt.lower().startswith("avatar"):
                self._emit(alt)
        elif tag == "action-text-attachment":
            ctype = attr.get("content-type") or ""
            fname = attr.get("filename") or attr.get("caption") or ""
            url = attr.get("url") or ""
            if fname and "mention" not in ctype:
                kind = "image" if ctype.startswith("image/") else "doc"
                self.attachments.append({"name": fname, "url": url, "kind": kind})

    def handle_endtag(self, tag):
        tag = tag.lower()
        is_void = tag in _VOID_TAGS
        if self._skip_depth > 0:
            if not is_void:
                self._skip_depth -= 1
            return
        if is_void:
            return
        if self._stack and self._stack[-1] == tag:
            self._stack.pop()
        if self._pre_depth > 0:
            if tag == "pre":
                self._pre_depth -= 1
                if self._pre_depth == 0:
                    self._flush_pre()
            return
        if tag in ("strong", "b"):
            self._emit("**")
        elif tag in ("em", "i"):
            self._emit("*")
        elif tag in ("del", "s"):
            self._emit("~~")
        elif tag == "code":
            self._emit("`")
        elif tag in ("p", "div"):
            self._emit("\n")
        elif tag == "a" and self._link_buf is not None:
            label = "".join(self._link_buf).strip()
            href = self._link_href or ""
            self._link_buf = None
            self._link_href = None
            if href and label and label != href and not href.startswith("#"):
                self._emit(f"[{label}]({href})")
            elif label:
                self._emit(label)
            elif href:
                self._emit(href)

    def handle_data(self, data):
        if self._skip_depth > 0:
            return
        if self._pre_depth > 0 and self._pre_buf is not None:
            self._pre_buf.append(data)
        else:
            collapsed = re.sub(r"[ \t\r\n]+", " ", data)
            self._emit(collapsed)

    def _emit(self, text):
        if self._link_buf is not None:
            self._link_buf.append(text)
        else:
            self.parts.append(("text", text))

    def _flush_pre(self):
        if self._pre_buf is None:
            return
        raw_code = "".join(self._pre_buf).replace("\r\n", "\n").replace("\r", "\n")
        self._pre_buf = None
        code = raw_code.strip("\n")
        fence = _fence_for_code(code)
        block = f"{fence}\n{code}\n{fence}" if code else f"{fence}\n{fence}"
        if self._link_buf is not None:
            self._link_buf.append(f"\n{block}\n")
        else:
            self.parts.append(("pre", block))

    def result(self):
        if self._pre_buf is not None:
            self._flush_pre()
            self._pre_depth = 0
        cleaned = []
        blank = False
        text_buf = []

        def flush_text():
            nonlocal blank
            if not text_buf:
                return
            raw = "".join(text_buf)
            text_buf.clear()
            for line in raw.splitlines():
                stripped = line.strip()
                if not stripped:
                    if not blank and cleaned:
                        cleaned.append("")
                    blank = True
                else:
                    cleaned.append(stripped)
                    blank = False

        for kind, chunk in self.parts:
            if kind == "text":
                text_buf.append(chunk)
            else:
                flush_text()
                cleaned.append(chunk)
                blank = False
        flush_text()
        while cleaned and cleaned[-1] == "":
            cleaned.pop()
        text = "\n".join(cleaned)
        return text, self.attachments


def html_to_markdown(html):
    """Return `(markdown_text, attachments)` from a Campfire HTML fragment."""
    conv = _MarkdownConverter()
    conv.feed(html or "")
    conv.close()
    return conv.result()


class _SidebarParser(HTMLParser):
    """Parse `/users/me/sidebar` into shared and direct room entries."""

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.shared = []
        self.direct = []
        self._section = None
        self._section_depth = 0
        self._current_a = None
        self._a_depth = 0
        self._sr_depth = 0
        self._text = []

    def handle_starttag(self, tag, attrs):
        tag = tag.lower()
        if tag in _VOID_TAGS:
            return
        attr = dict(attrs)
        el_id = attr.get("id") or ""
        if el_id == "shared_rooms":
            self._section = "shared"
            self._section_depth = 1
            return
        if el_id == "direct_rooms":
            self._section = "direct"
            self._section_depth = 1
            return

        if self._section:
            self._section_depth += 1

        if self._current_a is not None:
            self._a_depth += 1
            if _has_class(attr, "for-screen-reader"):
                self._sr_depth += 1
            return

        if tag == "a" and self._section in ("shared", "direct"):
            href = attr.get("href") or ""
            m_href = _ROOM_HREF_RE.search(href)
            m_id = _LIST_ROOM_RE.match(el_id)
            rid = (m_href.group(1) if m_href else None) or (m_id.group(1) if m_id else None)
            if rid:
                self._current_a = {
                    "id": str(rid),
                    "name": (attr.get("data-sorted-list-name") or "").strip(),
                    "unread": _has_class(attr, "unread"),
                    "is_dm": self._section == "direct" or _has_class(attr, "direct"),
                }
                self._a_depth = 1
                self._sr_depth = 0
                self._text = []

    def handle_endtag(self, tag):
        tag = tag.lower()
        if tag in _VOID_TAGS:
            return
        if self._current_a is not None:
            if self._sr_depth > 0:
                self._sr_depth -= 1
            self._a_depth = 0 if tag == "a" else max(0, self._a_depth - 1)
            if self._a_depth == 0:
                text_name = re.sub(r"\s+", " ", "".join(self._text)).strip()
                if not self._current_a["name"]:
                    self._current_a["name"] = text_name or f"Room {self._current_a['id']}"
                if self._current_a["is_dm"]:
                    self.direct.append(self._current_a)
                else:
                    self.shared.append(self._current_a)
                self._current_a = None
                self._sr_depth = 0
                self._text = []

        if self._section:
            self._section_depth -= 1
            if self._section_depth <= 0:
                self._section = None
                self._section_depth = 0

    def handle_data(self, data):
        if self._current_a is not None and self._sr_depth == 0:
            self._text.append(data)


def parse_sidebar(html):
    """Parse `/users/me/sidebar` HTML into `{"shared": [...], "direct": [...], "streams": [...]}`."""
    parser = _SidebarParser()
    parser.feed(html or "")
    parser.close()
    meta = parse_meta(html or "")
    return {
        "shared": parser.shared,
        "direct": parser.direct,
        "streams": meta["streams"],
    }


def _extract_balanced_div(html, start_idx):
    """Return `(inner_html, end_idx)` for the `<div ...>` starting at `start_idx`."""
    open_end = html.find(">", start_idx)
    if open_end < 0:
        return "", len(html)
    depth = 1
    pos = open_end + 1
    tag_re = re.compile(r"<(/?)div\b[^>]*>", re.IGNORECASE)
    for m in tag_re.finditer(html, pos):
        if m.group(1) == "/":
            depth -= 1
            if depth == 0:
                return html[open_end + 1 : m.start()], m.end()
        else:
            depth += 1
    return html[open_end + 1 :], len(html)


def parse_boost(fragment):
    """Parse one or more `<div id="boost_<id>" ...>` blocks from an HTML fragment."""
    boosts = []
    for m in re.finditer(r'<div\b[^>]*\bid\s*=\s*["\']boost_(\d+)["\'][^>]*>', fragment or "", re.IGNORECASE):
        attrs = _parse_attrs(m.group(0))
        inner, _ = _extract_balanced_div(fragment, m.start())
        content_m = re.search(
            r'<span\b[^>]*data-boost-delete-target\s*=\s*["\']content["\'][^>]*>(.*?)</span>',
            inner,
            re.IGNORECASE | re.DOTALL,
        )
        content = ""
        if content_m:
            content = unescape(re.sub(r"<[^>]+>", "", content_m.group(1))).strip()
        booster_id = (attrs.get("data-boost-delete-booster-id-value") or "").strip()
        boosts.append({
            "id": str(m.group(1)),
            "booster_id": booster_id,
            "content": content,
        })
    return boosts


def parse_messages(html):
    """Extract all rendered Campfire messages from an HTML page or fragment."""
    messages = []
    seen = set()
    pattern = re.compile(
        r'<div\b[^>]*\bid\s*=\s*["\']message_' + MESSAGE_KEY + r'["\'][^>]*>',
        re.IGNORECASE,
    )
    for m in pattern.finditer(html or ""):
        key = str(m.group(1))
        attrs = _parse_attrs(m.group(0))
        mid = str(attrs.get("data-message-id") or "").strip()
        if not mid:
            continue
        if mid in seen:
            continue
        seen.add(mid)
        inner, _ = _extract_balanced_div(html, m.start())

        author_m = re.search(
            r'<strong\b[^>]*data-reply-target\s*=\s*["\']author["\'][^>]*>(.*?)</strong>',
            inner,
            re.IGNORECASE | re.DOTALL,
        )
        author_name = (
            unescape(re.sub(r"<[^>]+>", "", author_m.group(1))).strip()
            if author_m else "Unknown"
        )

        room_id = None
        room_name = None
        room_span_m = re.search(
            r'<span\b[^>]*class\s*=\s*["\'][^"\']*message__room[^"\']*["\'][^>]*>(.*?)</span>',
            inner,
            re.IGNORECASE | re.DOTALL,
        )
        if room_span_m:
            href_m = _ROOM_HREF_RE.search(room_span_m.group(1))
            if href_m:
                room_id = href_m.group(1)
            room_name = unescape(re.sub(r"<[^>]+>", "", room_span_m.group(1))).strip()

        if not room_id:
            perm_m = _ROOM_HREF_RE.search(inner)
            if perm_m:
                room_id = perm_m.group(1)

        body = ""
        attachments = []
        pres_m = re.search(
            rf'<div\b[^>]*\bid\s*=\s*["\']presentation_message_{re.escape(key)}["\'][^>]*>',
            inner,
            re.IGNORECASE,
        )
        if pres_m:
            pres_inner, _ = _extract_balanced_div(inner, pres_m.start())
            body, attachments = html_to_markdown(pres_inner)

        boosts = []
        boosts_m = re.search(
            rf'<div\b[^>]*\bid\s*=\s*["\']boosts_message_{re.escape(key)}["\'][^>]*>',
            inner,
            re.IGNORECASE,
        )
        if boosts_m:
            boosts_inner, _ = _extract_balanced_div(inner, boosts_m.start())
            boosts = parse_boost(boosts_inner)

        ts_ms = _to_int(attrs.get("data-message-timestamp"))
        upd_ms = _to_int(attrs.get("data-message-updated-at"))
        messages.append({
            "id": mid,
            "author_id": str(attrs.get("data-user-id") or ""),
            "author_name": author_name,
            "client_message_id": key,
            "ts_ms": ts_ms,
            "updated_at_ms": upd_ms,
            "edited": bool(upd_ms and ts_ms and upd_ms - ts_ms > 2000),
            "body": body,
            "attachments": attachments,
            "boosts": boosts,
            "room_id": str(room_id) if room_id else None,
            "room_name": room_name,
        })
    return messages


def parse_room_page(html):
    """Parse `GET /rooms/:id` HTML into room metadata, stream token, and messages."""
    meta = parse_meta(html or "")
    kind = "public"
    room_id = meta.get("room_id")
    edit_m = _EDIT_ROOM_RE.search(html or "")
    if edit_m:
        ns, eid = edit_m.group(1), edit_m.group(2)
        if not room_id:
            room_id = eid
        if ns == "closeds":
            kind = "private"
        elif ns == "directs":
            kind = "dm"
        else:
            kind = "public"

    room_name = meta.get("title") or ""
    h1_m = re.search(r'<h1\b[^>]*class\s*=\s*["\'][^"\']*room__contents[^"\']*["\'][^>]*>(.*?)</h1>', html or "", re.IGNORECASE | re.DOTALL)
    if h1_m:
        cleaned = re.sub(r'<span\b[^>]*for-screen-reader[^>]*>.*?</span>', "", h1_m.group(1), flags=re.IGNORECASE | re.DOTALL)
        text = unescape(re.sub(r"<[^>]+>", "", cleaned)).strip()
        if text:
            room_name = text

    involvement = "mentions"
    inv_m = re.search(r'involvement["\']?\s*[:=]\s*["\'](everything|mentions|nothing|invisible)["\']', html or "", re.IGNORECASE)
    if inv_m:
        involvement = inv_m.group(1).lower()

    signed_stream = None
    for s in meta["streams"]:
        if s["channel"] == "RoomMessagesChannel":
            signed_stream = s["signed_stream_name"]
            break

    return {
        "meta": meta,
        "room_id": str(room_id) if room_id else None,
        "name": room_name,
        "kind": kind,
        "involvement": involvement,
        "signed_stream_name": signed_stream,
        "messages": parse_messages(html or ""),
    }


def parse_turbo_streams(html):
    """Parse `<turbo-stream action="..." target="..."><template>...</template></turbo-stream>`."""
    frames = []
    for m in _TURBO_STREAM_RE.finditer(html or ""):
        attrs = _parse_attrs(m.group(1))
        body = m.group(2)
        tmpl_m = _TEMPLATE_RE.search(body)
        inner = tmpl_m.group(1) if tmpl_m else body
        frames.append({
            "action": (attrs.get("action") or "").lower(),
            "target": attrs.get("target") or "",
            "html": inner,
        })
    return frames


def parse_presentation_fragment(html):
    """Parse `<div id="presentation_message_<key>">...</div>` from a replace turbo-stream."""
    m = re.search(r'<div\b[^>]*\bid\s*=\s*["\']presentation_message_' + MESSAGE_KEY + r'["\'][^>]*>', html or "", re.IGNORECASE)
    if m:
        inner, _ = _extract_balanced_div(html, m.start())
        body, attachments = html_to_markdown(inner)
        return str(m.group(1)), body, attachments
    body, attachments = html_to_markdown(html or "")
    return None, body, attachments


def _to_int(val):
    try:
        return int(val)
    except (TypeError, ValueError):
        return 0
