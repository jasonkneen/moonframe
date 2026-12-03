#!/usr/bin/env python3
"""Starts Chorus's Matrix backend, `chorus-matrix` (Rust, matrix-rust-sdk,
in examples/chorus/matrix), as the `chorus-matrix` provider.

When the program is built and current, this hands the provider over to it.
Otherwise it answers for it (`hello`, signed out) until someone signs in,
then builds it with cargo into ~/.cache/moonframe/chorus-matrix (a few
minutes, once) and passes the lines through. `CHORUS_MATRIX_BIN` runs a
build of your own instead.
"""

import json
import os
import re
import shutil
import subprocess
import sys
import threading

HERE = os.path.dirname(os.path.abspath(__file__))
CRATE = os.path.normpath(os.path.join(HERE, "..", "..", "matrix"))
_cache = os.environ.get("XDG_CACHE_HOME", "")
CACHE = (_cache if _cache.startswith("/") else os.path.expanduser("~/.cache")) + "/moonframe/chorus-matrix"
BUILT = os.path.join(CACHE, "target", "release", "chorus-matrix")
_data = os.environ.get("XDG_DATA_HOME", "")
_profile = re.sub(r"[^A-Za-z0-9_-]", "-", os.environ.get("MOONFRAME_PROFILE", "chorus"))
DATA = (_data if _data.startswith("/") else os.path.expanduser("~/.local/share")) + f"/moonframe/{_profile}/matrix"
RELAY = "backends"


def say(event):
    sys.stdout.write(json.dumps(event, ensure_ascii=False) + "\n")
    sys.stdout.flush()


def cargo():
    found = shutil.which("cargo")
    home = os.path.expanduser("~/.cargo/bin/cargo")
    return found or (home if os.access(home, os.X_OK) else None)


def newest_source():
    newest = 0.0
    for root, _dirs, files in os.walk(os.path.join(CRATE, "src")):
        for name in files:
            newest = max(newest, os.path.getmtime(os.path.join(root, name)))
    for name in ("Cargo.toml", "Cargo.lock", os.path.join("..", "providers", "chorus-matrix", "hello.json")):
        path = os.path.join(CRATE, name)
        if os.path.exists(path):
            newest = max(newest, os.path.getmtime(path))
    return newest


def ready_binary():
    """The program to run now, or None when it must be built first."""
    explicit = os.environ.get("CHORUS_MATRIX_BIN", "").strip()
    if explicit:
        return explicit
    if os.access(BUILT, os.X_OK):
        has_crate = os.path.exists(os.path.join(CRATE, "Cargo.toml"))
        if not (has_crate and cargo() and newest_source() > os.path.getmtime(BUILT)):
            return BUILT
    on_path = shutil.which("chorus-matrix")
    if on_path and not os.path.exists(os.path.join(CRATE, "Cargo.toml")):
        return on_path
    return None


def hello():
    with open(os.path.join(HERE, "hello.json"), encoding="utf-8") as fh:
        event = json.load(fh)
    event["ev"] = "hello"
    event["has_saved_session"] = os.path.exists(os.path.join(DATA, "session.json"))
    return event


def status(state, error=None):
    return {
        "ev": "status",
        "state": state,
        "error": error,
        "has_saved_session": os.path.exists(os.path.join(DATA, "session.json")),
    }


def build():
    """Builds the program; returns an error, or None once built."""
    tool = cargo()
    if tool is None:
        return "chorus-matrix is not built and no cargo was found; install Rust, or set CHORUS_MATRIX_BIN"
    os.makedirs(CACHE, exist_ok=True)
    cmd = [tool, "build", "--release", "--quiet", "--manifest-path", os.path.join(CRATE, "Cargo.toml"),
           "--target-dir", os.path.join(CACHE, "target")]
    try:
        done = subprocess.run(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=1800)
    except (OSError, subprocess.TimeoutExpired) as exc:
        return f"building chorus-matrix failed: {exc}"
    if done.returncode != 0:
        last = done.stderr.decode("utf-8", "replace").strip().splitlines()[-1:]
        return "building chorus-matrix failed: " + (last[0] if last else "see cargo")
    return None


def relay(child):
    for line in child.stdout:
        sys.stdout.buffer.write(line)
        sys.stdout.buffer.flush()


def command_of(line):
    try:
        value = json.loads(line)
    except ValueError:
        return None
    if not isinstance(value, dict) or value.get("from") != RELAY or not isinstance(value.get("message"), dict):
        return None
    return value["message"]


def main():
    os.makedirs(DATA, mode=0o700, exist_ok=True)
    binary = ready_binary()
    if binary:
        os.execv(binary, [binary, "--data", DATA])

    # Not built yet: answer for the program until a sign-in needs it.
    say(hello())
    say(status("logged_out"))
    child = None
    for line in sys.stdin.buffer:
        if child is not None:
            child.stdin.write(line)
            child.stdin.flush()
            continue
        message = command_of(line)
        op = message.get("op") if message else None
        if op == "hello":
            say(hello())
            say(status("logged_out"))
        elif op in ("login", "restore"):
            say(status("building"))
            error = build()
            if error:
                say(status("error", error))
                continue
            binary = ready_binary() or BUILT
            child = subprocess.Popen([binary, "--data", DATA], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
            threading.Thread(target=relay, args=(child,), daemon=True).start()
            child.stdin.write(line)
            child.stdin.flush()
    if child is not None:
        child.stdin.close()
        child.wait(timeout=5)


if __name__ == "__main__":
    main()
