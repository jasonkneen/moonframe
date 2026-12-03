"""What the library keeps between runs: the servers (no secrets) in the
user's state folder, each server's token in the macOS keychain, and the
artwork in the app's image cache. The engine reads the same keychain item to play."""

import json
import os
import re
import subprocess
import uuid

SERVICE = "moonframe-matinee"


def state_folder():
    base = os.environ.get("XDG_STATE_HOME") or os.path.join(os.path.expanduser("~"), ".local", "state")
    return os.path.join(base, "moonframe", "matinee")


def art_folder():
    """Where artwork goes: the app's image cache, the one place besides
    the app's own folders that `ui.image` may read."""
    base = os.environ.get("XDG_CACHE_HOME") or os.path.join(os.path.expanduser("~"), ".cache")
    return os.path.join(base, "moonframe", "images", "matinee")


def make_private():
    """Folders and files an earlier version made readable by others
    become this user's alone (0700 and 0600)."""
    for folder in (state_folder(), art_folder()):
        if not os.path.isdir(folder):
            continue
        os.chmod(folder, 0o700)
        for name in os.listdir(folder):
            path = os.path.join(folder, name)
            if os.path.isfile(path):
                os.chmod(path, 0o600)


def _path():
    return os.path.join(state_folder(), "servers.json")


def load():
    """`{ "device": id, "servers": [ {id, name, address, user, user_id} ] }`."""
    try:
        with open(_path()) as file:
            kept = json.load(file)
    except (OSError, ValueError):
        kept = {}
    kept.setdefault("device", "matinee-" + uuid.uuid4().hex[:12])
    kept.setdefault("servers", [])
    return kept


def save(kept):
    os.makedirs(state_folder(), exist_ok=True)
    partial = _path() + ".partial"
    with open(partial, "w") as file:
        json.dump(kept, file, indent=1)
    os.replace(partial, _path())


def _security(command):
    """Runs one `security` command read from stdin, so a token is never in
    a process's arguments where `ps` would show it."""
    return subprocess.run(["security", "-i"], input=command + "\n", capture_output=True, text=True, timeout=10)


# What a server's id and token may hold. Both come from the server, and
# `security -i` reads commands line by line: a newline or quote in either
# would let a hostile server add a command of its own.
SERVER_ID = re.compile(r"[0-9A-Za-z-]{1,64}")
TOKEN = re.compile(r"[0-9A-Za-z]{16,128}")


def valid_server_id(server_id):
    return isinstance(server_id, str) and SERVER_ID.fullmatch(server_id) is not None


def set_token(server_id, token):
    if not valid_server_id(server_id) or not isinstance(token, str) or not TOKEN.fullmatch(token):
        raise ValueError("the server sent an id or token that isn't one")
    done = _security(f'add-generic-password -U -s {SERVICE} -a "{server_id}" -w "{token}"')
    if done.returncode != 0 or "error" in (done.stdout + done.stderr).lower():
        raise ValueError(f"the keychain refused the token: {(done.stderr or done.stdout).strip()[:200]}")


def token(server_id):
    if not valid_server_id(server_id):
        return None
    found = subprocess.run(
        ["security", "find-generic-password", "-s", SERVICE, "-a", server_id, "-w"],
        capture_output=True,
        text=True,
        timeout=10,
    )
    return found.stdout.strip() or None if found.returncode == 0 else None


def forget_token(server_id):
    if not valid_server_id(server_id):
        return
    subprocess.run(["security", "delete-generic-password", "-s", SERVICE, "-a", server_id], capture_output=True, timeout=10)
