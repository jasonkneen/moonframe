"""Pure IRC protocol helpers for Chorus's IRC backend (RFC 1459/2812 + IRCv3).

No sockets here: parsing, formatting, case mapping, ISUPPORT, CTCP, mIRC
formatting codes, and splitting long text into lines servers accept.
"""

import re

MAX_LINE_BYTES = 512
# Room a server adds when it relays our line (":nick!user@host "), used before
# the server has told us our own hostmask.
DEFAULT_SOURCE_ALLOWANCE = 100

_TAG_UNESCAPE = {":": ";", "s": " ", "\\": "\\", "r": "\r", "n": "\n"}
_TAG_ESCAPE = {";": "\\:", " ": "\\s", "\\": "\\\\", "\r": "\\r", "\n": "\\n"}


class IrcMessage:
    __slots__ = ("tags", "source", "nick", "user", "host", "command", "params")

    def __init__(self, command, params=None, tags=None, source=""):
        self.tags = tags or {}
        self.source = source or ""
        self.nick, self.user, self.host = split_source(self.source)
        self.command = command.upper()
        self.params = list(params or [])

    def param(self, idx, default=""):
        return self.params[idx] if len(self.params) > idx else default

    @property
    def trailing(self):
        return self.params[-1] if self.params else ""

    def __repr__(self):
        return f"IrcMessage({self.command!r}, {self.params!r}, source={self.source!r}, tags={self.tags!r})"


def split_source(source):
    """Split `nick!user@host` (or a bare server name) into its parts."""
    if not source:
        return "", "", ""
    nick, _, rest = source.partition("!")
    user, _, host = rest.partition("@")
    if not rest and "@" in nick:
        nick, _, host = nick.partition("@")
    return nick, user, host


def _unescape_tag(value):
    out = []
    i = 0
    while i < len(value):
        ch = value[i]
        if ch == "\\" and i + 1 < len(value):
            nxt = value[i + 1]
            out.append(_TAG_UNESCAPE.get(nxt, nxt))
            i += 2
            continue
        if ch != "\\":
            out.append(ch)
        i += 1
    return "".join(out)


def escape_tag(value):
    return "".join(_TAG_ESCAPE.get(ch, ch) for ch in str(value))


def parse_line(line):
    """Parse one IRC line (without CR/LF). Returns None for blank lines."""
    line = line.rstrip("\r\n")
    if not line.strip():
        return None
    tags = {}
    pos = 0
    if line.startswith("@"):
        end = line.find(" ")
        if end < 0:
            return None
        for item in line[1:end].split(";"):
            if not item:
                continue
            key, eq, val = item.partition("=")
            tags[key] = _unescape_tag(val) if eq else True
        pos = end + 1
        while pos < len(line) and line[pos] == " ":
            pos += 1
    source = ""
    if line.startswith(":", pos):
        end = line.find(" ", pos)
        if end < 0:
            return None
        source = line[pos + 1:end]
        pos = end + 1
    params = []
    rest = line[pos:]
    command = ""
    while rest:
        rest = rest.lstrip(" ")
        if not rest:
            break
        if command and rest.startswith(":"):
            params.append(rest[1:])
            break
        word, _, rest = rest.partition(" ")
        if not command:
            command = word
        else:
            params.append(word)
    if not command:
        return None
    return IrcMessage(command, params, tags, source)


def _clean_param(value):
    return re.sub(r"[\r\n\0]", " ", str(value))


def format_line(command, *params, tags=None):
    """Build an IRC line (without CRLF). The last param becomes trailing when needed."""
    parts = []
    if tags:
        rendered = []
        for key, val in tags.items():
            rendered.append(key if val is True or val in (None, "") else f"{key}={escape_tag(val)}")
        parts.append("@" + ";".join(rendered))
    parts.append(command.upper())
    params = [_clean_param(p) for p in params]
    for idx, p in enumerate(params):
        last = idx == len(params) - 1
        if last and (not p or " " in p or p.startswith(":")):
            parts.append(":" + p)
        else:
            parts.append(p.replace(" ", ""))
    return " ".join(parts)


# --- case mapping -------------------------------------------------------------------------------

_RFC1459 = str.maketrans("ABCDEFGHIJKLMNOPQRSTUVWXYZ[]\\~", "abcdefghijklmnopqrstuvwxyz{}|^")
_STRICT_RFC1459 = str.maketrans("ABCDEFGHIJKLMNOPQRSTUVWXYZ[]\\", "abcdefghijklmnopqrstuvwxyz{}|")
_ASCII = str.maketrans("ABCDEFGHIJKLMNOPQRSTUVWXYZ", "abcdefghijklmnopqrstuvwxyz")


def casefold(name, mapping="rfc1459"):
    """Fold a nick or channel name per the server's CASEMAPPING."""
    text = str(name or "")
    if mapping == "ascii":
        return text.translate(_ASCII)
    if mapping == "strict-rfc1459":
        return text.translate(_STRICT_RFC1459)
    if mapping in ("rfc7613", "precis"):
        return text.lower()
    return text.translate(_RFC1459)


# --- ISUPPORT -----------------------------------------------------------------------------------


def default_isupport():
    return {
        "CASEMAPPING": "rfc1459",
        "CHANTYPES": "#&",
        "PREFIX": ("ov", "@+"),
        "NETWORK": "",
        "NICKLEN": 9,
        "TOPICLEN": 0,
    }


_STRING_TOKENS = {"CHANMODES", "CHANTYPES", "NETWORK", "STATUSMSG"}


def parse_prefix_token(value):
    match = re.match(r"^\(([^)]*)\)(.*)$", value or "")
    if not match or len(match.group(1)) != len(match.group(2)):
        return None
    return match.group(1), match.group(2)


def apply_isupport(isupport, params):
    """Apply an RPL_ISUPPORT (005) line: params are `nick TOKEN TOKEN ... :are supported`."""
    for token in params[1:-1]:
        if token.startswith("-"):
            isupport.pop(token[1:].upper(), None)
            continue
        key, eq, val = token.partition("=")
        key = key.upper()
        if key == "PREFIX":
            parsed = parse_prefix_token(val)
            if parsed:
                isupport["PREFIX"] = parsed
        elif key in ("NICKLEN", "TOPICLEN", "CHANNELLEN"):
            try:
                isupport[key] = int(val)
            except ValueError:
                pass
        elif key == "CASEMAPPING":
            isupport[key] = val.lower() or "rfc1459"
        elif key in _STRING_TOKENS:
            # Servers are untrusted: a bare or empty token keeps the default.
            if val:
                isupport[key] = _unescape_isupport(val)
        elif key in isupport or len(isupport) < 64:
            isupport[key] = _unescape_isupport(val) if eq else True
    return isupport


def _unescape_isupport(val):
    return re.sub(r"\\x([0-9A-Fa-f]{2})", lambda m: chr(int(m.group(1), 16)), val)


def is_channel(name, chantypes="#&"):
    return bool(name) and name[0] in (chantypes or "#&")


def split_names_entry(entry, prefix_symbols="@+"):
    """`@+nick!user@host` -> ("@+", "nick"). Handles multi-prefix and userhost-in-names."""
    i = 0
    while i < len(entry) and entry[i] in prefix_symbols:
        i += 1
    nick = entry[i:].split("!", 1)[0]
    return entry[:i], nick


def highest_prefix(prefixes, prefix_symbols="@+"):
    for sym in prefix_symbols:
        if sym in prefixes:
            return sym
    return ""


# --- CTCP and formatting ------------------------------------------------------------------------


def parse_ctcp(text):
    """`\\x01ACTION waves\\x01` -> ("ACTION", "waves"); None for plain text."""
    if not text or not text.startswith("\x01"):
        return None
    body = text[1:]
    if body.endswith("\x01"):
        body = body[:-1]
    cmd, _, arg = body.partition(" ")
    return cmd.upper(), arg


def ctcp(cmd, arg=""):
    return f"\x01{cmd}{' ' + arg if arg else ''}\x01"


_COLOR_RE = re.compile(r"\x03(\d{1,2}(,\d{1,2})?)?|\x04([0-9A-Fa-f]{6}(,[0-9A-Fa-f]{6})?)?")
_MARKS = {"\x02": "**", "\x1d": "_", "\x1e": "~~", "\x11": "`"}


def irc_to_markdown(text):
    """Turn mIRC bold/italic/strike/monospace codes into Markdown and drop colors."""
    text = _COLOR_RE.sub("", text or "")
    out = []
    open_marks = []
    for ch in text:
        if ch in _MARKS:
            mark = _MARKS[ch]
            if mark in open_marks:
                while open_marks:
                    closing = open_marks.pop()
                    out.append(closing)
                    if closing == mark:
                        break
            else:
                open_marks.append(mark)
                out.append(mark)
        elif ch == "\x0f":
            while open_marks:
                out.append(open_marks.pop())
        elif ord(ch) < 32 and ch != "\t":
            continue
        else:
            out.append(ch)
    while open_marks:
        out.append(open_marks.pop())
    return "".join(out)


def strip_formatting(text):
    return re.sub(r"[\x02\x1d\x1e\x11\x1f\x16\x0f]", "", _COLOR_RE.sub("", text or ""))


# --- encoding and splitting ---------------------------------------------------------------------


def decode_line(raw):
    """Decode a raw line: UTF-8 first, then Latin-1 (still common on IRCnet and older networks)."""
    try:
        return raw.decode("utf-8")
    except UnicodeDecodeError:
        return raw.decode("latin-1")


def _utf8_cut(data, limit):
    """Largest prefix of `data` (bytes) <= limit that does not split a UTF-8 sequence."""
    if len(data) <= limit:
        return len(data)
    cut = limit
    while cut > 0 and (data[cut] & 0xC0) == 0x80:
        cut -= 1
    return cut


def split_text(text, max_bytes):
    """Split `text` into chunks of at most `max_bytes` UTF-8 bytes, preferring spaces."""
    chunks = []
    for line in (text or "").replace("\r\n", "\n").replace("\r", "\n").split("\n"):
        if not line.strip():
            continue
        data = line.encode("utf-8")
        while len(data) > max_bytes:
            cut = _utf8_cut(data, max_bytes)
            space = data.rfind(b" ", 0, cut)
            if space > max_bytes // 2:
                cut = space
            chunks.append(data[:cut].decode("utf-8"))
            data = data[cut:].lstrip(b" ")
        if data:
            chunks.append(data.decode("utf-8"))
    return chunks


def body_budget(command, target, source_len=DEFAULT_SOURCE_ALLOWANCE, wrap=0):
    """Bytes left for the text of `COMMAND target :text` once the server relays it.

    `wrap` counts bytes added around the text, such as a CTCP ACTION's framing.
    """
    overhead = 1 + source_len + len(f" {command} {target} :".encode("utf-8")) + 2 + wrap
    return max(32, MAX_LINE_BYTES - overhead)


def mentions_nick(text, nick):
    if not nick:
        return False
    plain = strip_formatting(text).lower()
    pattern = r"(?<![\w-])" + re.escape(nick.lower()) + r"(?![\w-])"
    return re.search(pattern, plain) is not None
