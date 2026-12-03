"""The library's log: every request it makes and every message it takes,
with times, to stderr (the app's log) and to `library.log` in the state
folder, which anyone can read when something doesn't work. Passwords,
tokens and Quick Connect secrets never go in it."""

import os
import sys
import threading
import time

import keep

# Past this, the log starts again (the old one kept as library.log.1).
LIMIT = 1_000_000
SECRET_KEYS = ("password", "pw", "token", "secret", "api_key", "accesstoken")

_lock = threading.Lock()


def path():
    return os.path.join(keep.state_folder(), "library.log")


def redact(value):
    """`value` with anything secret-looking replaced."""
    if isinstance(value, dict):
        return {key: "…" if key.lower() in SECRET_KEYS else redact(child) for key, child in value.items()}
    if isinstance(value, list):
        return [redact(child) for child in value]
    return value


def line(text):
    stamp = time.strftime("%Y-%m-%d %H:%M:%S")
    entry = f"{stamp} {text}"
    print(entry, file=sys.stderr, flush=True)
    with _lock:
        try:
            os.makedirs(keep.state_folder(), exist_ok=True)
            file = path()
            if os.path.exists(file) and os.path.getsize(file) > LIMIT:
                os.replace(file, file + ".1")
            with open(file, "a") as out:
                out.write(entry + "\n")
        except OSError:
            pass
