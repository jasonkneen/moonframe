#!/usr/bin/env python3
"""Tabbench's driver: which tab shows, and what the shells run.

It publishes `{ phase, tab, tabs, backend, note }` lines; the bench mod shows
tab `tab`. Phases, in order:

- `open`: each tab once, so every shell starts.
- `load`: the shells get their work (see WORK), typed with `hc send` on
  herdr-core or `tmux send-keys` on tmux.
- `idle`: tab 1 stays (`top`, redrawing each second) while the others work.
- `flood`, `colors`: tab 2 (`yes`), then tab 6 (a colored flood) stay on
  screen: the cost of a terminal printing as fast as it can.
- `switch-<ms>`: a tab switch every <ms>, for each interval asked.
- `done`: nothing more.

Each phase's start and end go to `$TABBENCH_OUT/phases.jsonl` with the wall
clock, for `scripts/tabbench.py` to line up with the app's frame log.

Settings come from the environment (all optional): TABBENCH_TABS (10),
TABBENCH_SWITCH_MS ("250,33"), TABBENCH_SECONDS (per switching phase, 12),
TABBENCH_IDLE_SECONDS (4), TABBENCH_BACKEND (auto), TABBENCH_NAMESPACE
(moonframe-tabbench), TABBENCH_OUT.
"""

import json
import os
import re
import shutil
import subprocess
import sys
import time

sys.dont_write_bytecode = True

TABS = max(1, min(30, int(os.environ.get("TABBENCH_TABS", "10"))))
SWITCH_MS = [int(ms) for ms in os.environ.get("TABBENCH_SWITCH_MS", "250,33").split(",") if ms.strip()]
SECONDS = float(os.environ.get("TABBENCH_SECONDS", "12"))
IDLE_SECONDS = float(os.environ.get("TABBENCH_IDLE_SECONDS", "4"))
BACKEND = os.environ.get("TABBENCH_BACKEND", "auto")
NAMESPACE = os.environ.get("TABBENCH_NAMESPACE", "moonframe-tabbench")
OUT = os.environ.get("TABBENCH_OUT")
# How long each tab shows once its shell runs, and the longest to wait for
# one: a window that is not drawing (covered, or the screen locked) starts
# none.
OPEN_SECONDS = 0.3
OPEN_WAIT_SECONDS = 8.0
# Between phases, so a frame of one is not counted in the next.
GAP_SECONDS = 1.5

# What each tab's shell runs, by tab, over `sh -c` so any login shell takes
# it: a mix an agent workspace sees. Tabs past the list stay idle shells.
WORK = [
    # A full-screen program redrawing every second.
    "top -s 1 -o cpu",
    # Output as fast as the shell prints it, as a build log or `cat` does.
    "yes 'tabbench 0123456789 abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOPQRSTUVWXYZ 0123456789'",
    # Colored listings, ten a second.
    "sh -c 'while :; do ls -laG /usr/bin | head -80; sleep 0.1; done'",
    # An agent streaming its answer.
    "sh -c 'i=0; while :; do i=$((i+1)); printf \"\\033[32m●\\033[0m step %d: reading src/module_%d.rs and thinking it over\\n\" $i $((i%97)); sleep 0.05; done'",
    # A static screen of dense text, with scrollback behind it.
    "head -c 400000 /dev/urandom | base64 | fold -w 160",
    # Colors changing on every line, as fast as it goes.
    "sh -c 'i=0; while :; do i=$((i+1)); printf \"\\033[3%dm%08d lorem ipsum dolor sit amet, consectetur adipiscing elit\\033[0m\\n\" $((i%8)) $i; done'",
    # A pager holding a full screen.
    "seq 1 200000 | less",
    # A long history, then quiet.
    "seq 1 5000",
]


def publish(**value):
    print(json.dumps(value), flush=True)


def mark(phase, event, **more):
    if not OUT:
        return
    line = {"phase": phase, "event": event, "unix_ms": int(time.time() * 1000), **more}
    with open(os.path.join(OUT, "phases.jsonl"), "a") as log:
        log.write(json.dumps(line) + "\n")


def state(phase, tab, note=""):
    publish(phase=phase, tab=tab, tabs=TABS, backend=BACKEND, note=note)


def run(args):
    try:
        done = subprocess.run(args, capture_output=True, text=True, timeout=10)
    except (OSError, subprocess.TimeoutExpired) as error:
        print(f"tabbench: {args[0]}: {error}", file=sys.stderr)
        return None
    return done.stdout if done.returncode == 0 else None


def herdr_shells():
    """The bench's terminals on herdr-core, by tab number."""
    if not shutil.which("hc"):
        return {}
    listed = run(["hc", "ls", "--json", "--label", f"moonframe-app={NAMESPACE}"])
    if not listed:
        return {}
    shells = {}
    for terminal in json.loads(listed).get("terminals", []):
        got = run(["hc", "get", terminal["address"], "--json"])
        if not got:
            continue
        key = json.loads(got).get("labels", {}).get("moonframe", "")
        found = re.search(r"#t(\d+)/", key)
        if found:
            shells[int(found.group(1))] = ("hc", terminal["address"])
    return shells


def tmux_shells():
    """The bench's terminals on its tmux server, by tab number."""
    if not shutil.which("tmux"):
        return {}
    listed = run(["tmux", "-L", NAMESPACE, "ls", "-F", "#{session_name}"])
    shells = {}
    for name in (listed or "").split():
        found = re.search(r"_t(\d+)\+", name)
        if found:
            shells[int(found.group(1))] = ("tmux", name)
    return shells


def find_shells():
    shells = {}
    if BACKEND in ("auto", "herdr-core"):
        shells = herdr_shells()
    if not shells and BACKEND in ("auto", "tmux"):
        shells = tmux_shells()
    return shells


def type_into(shell, line):
    kind, target = shell
    if kind == "hc":
        run(["hc", "send", target, line])
    else:
        run(["tmux", "-L", NAMESPACE, "send-keys", "-t", f"={target}", line, "Enter"])


def hold(phase, tab, seconds, note=""):
    state(phase, tab, note)
    time.sleep(seconds)


def switching(interval_ms, seconds):
    phase = f"switch-{interval_ms}ms"
    mark(phase, "start")
    started = time.monotonic()
    switches = 0
    tab = 1
    while time.monotonic() - started < seconds:
        tab = tab % TABS + 1
        switches += 1
        state(phase, tab, f"{switches} switches")
        # Sleep to the next slot, not for the interval: publishing takes time.
        next_at = started + switches * interval_ms / 1000
        time.sleep(max(0.0, next_at - time.monotonic()))
    mark(phase, "end", switches=switches)
    hold(phase, tab, GAP_SECONDS, f"{switches} switches")


def main():
    if OUT:
        os.makedirs(OUT, exist_ok=True)
    # Each tab until its shell runs: a shell starts as its tab is first
    # drawn, and shows in herdr-core or tmux a moment later.
    mark("open", "start")
    shells = {}
    for tab in range(1, TABS + 1):
        state("open", tab, f"starting shell {tab}")
        waited = 0.0
        while BACKEND != "pty" and tab not in shells and waited < OPEN_WAIT_SECONDS:
            time.sleep(0.25)
            waited += 0.25
            shells = find_shells()
        time.sleep(OPEN_SECONDS)
    mark("open", "end")
    shells = find_shells() if BACKEND != "pty" else {}
    mark("load", "start")
    for tab, shell in sorted(shells.items()):
        if tab <= len(WORK):
            type_into(shell, WORK[tab - 1])
    mark("load", "end", shells=len(shells))
    note = f"{len(shells)} of {TABS} shells loaded"
    if len(shells) < TABS:
        print(f"tabbench: only {len(shells)} of {TABS} shells found to load", file=sys.stderr)
    hold("load", 1, 2.0, note)

    for phase, tab in (("idle", 1), ("flood", 2), ("colors", 6)):
        if tab > TABS:
            continue
        mark(phase, "start")
        hold(phase, tab, IDLE_SECONDS, note)
        mark(phase, "end")
        hold(phase, tab, GAP_SECONDS, note)

    for interval_ms in SWITCH_MS:
        switching(interval_ms, SECONDS)

    mark("done", "start")
    state("done", 1, note)
    # A process provider that exits counts as failed: stay until stdin closes.
    for _ in sys.stdin:
        pass


if __name__ == "__main__":
    main()
