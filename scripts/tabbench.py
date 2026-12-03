#!/usr/bin/env python3
"""Time switching between tabs of live terminals: `just tabbench`.

Runs examples/tabbench in a window of its own, with its own folders, tmux
server and herdr-core server, so nothing of the user's is touched. The app's
driver opens ten terminal tabs, gives their shells work, and switches tabs on
a schedule; the app logs GPUI's frame statistics once a second
(`MOONFRAME_FRAME_LOG`). This lines the two up and reports each phase
against a 120 Hz frame (8.33 ms), whatever the display runs at:

- work: main-thread time from a frame's start to its submission. Over
  8.33 ms, that frame could not have made a 120 Hz refresh.
- shown: time from a change (a tab switch, new output) to the frame
  showing it on screen, display wait included.
- CPU: the app's own processor time over the phase, as % of one core.

The binary must be built with the `profiler` feature (the recipe does).
"""

import argparse
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.dont_write_bytecode = True

REPO = Path(__file__).resolve().parent.parent
FRAME_120HZ_NS = 1_000_000_000 / 120
NAMESPACE = "moonframe-tabbench"


def parse_args():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", default=str(REPO / "target/release/moonframe"))
    parser.add_argument("--tabs", type=int, default=10)
    parser.add_argument("--switch-ms", default="250,33", help="switch intervals, one phase each (ms)")
    parser.add_argument("--seconds", type=float, default=12, help="length of each switching phase")
    parser.add_argument("--idle-seconds", type=float, default=4, help="length of the idle, flood and colors phases")
    parser.add_argument("--backend", default="auto", choices=["auto", "herdr-core", "tmux", "pty"])
    parser.add_argument("--foreground", action="store_true", help="bring the window forward (default: leave focus alone)")
    parser.add_argument("--overlay", choices=["minimal", "full"], help="paint GPUI's frame-time panel in the window")
    parser.add_argument("--out", help="folder for the logs and summary.json (default: a new one in /tmp)")
    parser.add_argument("--json", action="store_true", help="print summary.json instead of the table")
    return parser.parse_args()


def isolated_env(root):
    """The environment for every process of the run: folders of its own."""
    env = dict(os.environ)
    for name in ("XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"):
        folder = root / name.lower()
        folder.mkdir(parents=True, exist_ok=True)
        env[name] = str(folder)
    tmux = root / "tmux"
    tmux.mkdir(exist_ok=True)
    env["TMUX_TMPDIR"] = str(tmux)
    return env


def link_app(binary, user, env, folder=REPO / "examples/tabbench"):
    subprocess.run(
        [binary, "--user", str(user), "app", "link", str(folder), "--yes"],
        env=env,
        check=True,
        stdout=subprocess.DEVNULL,
    )


def read_lines(path):
    if not path.exists():
        return []
    lines = []
    for line in path.read_text().splitlines():
        try:
            lines.append(json.loads(line))
        except json.JSONDecodeError:
            pass  # The last line may be half written.
    return lines


def cpu_seconds(pid):
    """The process's processor time so far, user and system."""
    out = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    if not out:
        return None
    days, _, rest = out.rpartition("-")
    parts = [float(part) for part in rest.split(":")]
    seconds = 0.0
    for part in parts:
        seconds = seconds * 60 + part
    return seconds + (int(days) * 86400 if days else 0)


def wait_for_done(app, phases_path, frames_path, timeout):
    """Waits for the driver's last phase, sampling the app's CPU time at
    each phase mark. Returns {(phase, event): cpu_seconds}."""
    cpu = {}
    seen = 0
    deadline = time.monotonic() + timeout
    warned = False
    while time.monotonic() < deadline:
        if app.poll() is not None:
            sys.exit(f"tabbench: the app exited early ({app.returncode}); see its log")
        marks = read_lines(phases_path)
        for line in marks[seen:]:
            cpu[(line["phase"], line["event"])] = cpu_seconds(app.pid)
            if line["event"] == "start":
                print(f"  {line['phase']}...", file=sys.stderr, flush=True)
        seen = len(marks)
        if any(line["phase"] == "done" for line in marks):
            # One more frame-log line, so the last phase's end is covered.
            time.sleep(1.5)
            return cpu
        if not warned and time.monotonic() > deadline - timeout + 15 and not frames_path.exists():
            print("  no frame log yet: was the app built with --features profiler?", file=sys.stderr)
            warned = True
        time.sleep(0.1)
    sys.exit("tabbench: timed out waiting for the driver; see the app's log")


def stop(app):
    if app.poll() is None:
        app.send_signal(signal.SIGTERM)
        try:
            app.wait(timeout=10)
        except subprocess.TimeoutExpired:
            app.kill()


def core_id(env):
    """The id of the herdr-core server `env` reaches (`None`: the user's).
    `hc server status` starts a server, so a run whose folders never held
    one is not asked."""
    environment = env or os.environ
    runtime = [
        Path(environment[name]) / "herdr-core"
        for name in ("XDG_RUNTIME_DIR", "XDG_STATE_HOME", "XDG_DATA_HOME")
        if name in environment
    ]
    if env is not None and not any(folder.exists() for folder in runtime):
        return None
    status = subprocess.run(["hc", "server", "status"], env=environment, capture_output=True, text=True)
    try:
        return json.loads(status.stdout)["core"]["id"]
    except (json.JSONDecodeError, KeyError, TypeError):
        return None


def clean_up(env, backend):
    """Ends the run's shells and its private herdr-core and tmux servers."""
    if shutil.which("hc") and backend in ("auto", "herdr-core"):
        listed = subprocess.run(
            ["hc", "ls", "--json", "--label", f"moonframe-app={NAMESPACE}"], env=env, capture_output=True, text=True
        )
        try:
            terminals = json.loads(listed.stdout).get("terminals", [])
        except json.JSONDecodeError:
            terminals = []
        for terminal in terminals:
            subprocess.run(["hc", "kill", terminal["address"]], env=env, capture_output=True)
        # Stop the run's server only when it is not the user's: an `hc` that
        # ignored the run's folders would otherwise park the user's shells.
        ours, theirs = core_id(env), core_id(None)
        if ours and ours != theirs:
            subprocess.run(["hc", "server", "stop"], env=env, capture_output=True)
    if shutil.which("tmux"):
        # Every server in the run's own TMUX_TMPDIR, never the user's.
        for socket in Path(env["TMUX_TMPDIR"]).glob("tmux-*/*"):
            subprocess.run(["tmux", "-S", str(socket), "kill-server"], env=env, capture_output=True)


# Histograms are [[ns, count], ...] totals since launch; a phase is the
# difference between two snapshots.


def subtract(later, earlier):
    before = {value: count for value, count in earlier}
    delta = []
    for value, count in later:
        left = count - before.get(value, 0)
        if left > 0:
            delta.append((value, left))
    return delta


def quantile(histogram, q):
    total = sum(count for _, count in histogram)
    if not total:
        return None
    rank = q * total
    seen = 0
    for value, count in histogram:
        seen += count
        if seen >= rank:
            return value
    return histogram[-1][0]


def over(histogram, limit_ns):
    return sum(count for value, count in histogram if value > limit_ns)


def merged_refresh(snapshot, key):
    """One histogram of `key` over every refresh interval the window saw."""
    totals = {}
    for frames in snapshot.get("by_refresh", []):
        for value, count in frames[key]:
            totals[value] = totals.get(value, 0) + count
    return sorted(totals.items())


def bounds(frames, start_ms, end_ms):
    """The frame-log lines just inside [start_ms, end_ms]."""
    first = next((line for line in frames if line["unix_ms"] >= start_ms), None)
    last = next((line for line in reversed(frames) if line["unix_ms"] <= end_ms), None)
    if first is None or last is None or last["unix_ms"] <= first["unix_ms"]:
        return None
    return first, last


def summarize(phases, frames, cpu, load=()):
    starts = {line["phase"]: line["unix_ms"] for line in phases if line["event"] == "start"}
    ends = {line["phase"]: line for line in phases if line["event"] == "end"}
    refresh = sorted({part["refresh_ns"] for line in frames for part in line.get("by_refresh", []) if part["refresh_ns"]})
    loaded = ends.get("load", {}).get("shells")
    summary = {
        "refresh_ms": [round(ns / 1e6, 2) for ns in refresh],
        "shells_loaded": loaded,
        "load_average": [round(value, 1) for value in load],
        "phases": [],
        "warnings": [],
    }
    for name, start in starts.items():
        if name in ("load", "done") or name not in ends:
            continue
        end = ends[name]["unix_ms"]
        span = bounds(frames, start, end)
        if span is None:
            summary["phases"].append({"phase": name, "error": "shorter than the frame log's 1 s step"})
            continue
        first, last = span
        seconds = (last["unix_ms"] - first["unix_ms"]) / 1000
        work = subtract(merged_refresh(last, "work"), merged_refresh(first, "work"))
        shown = subtract(last["dirty_to_present"], first["dirty_to_present"])
        draw = subtract(last["draw"], first["draw"])
        presented = sum(count for _, count in work)
        switches = ends[name].get("switches")
        cpu_start, cpu_end = cpu.get((name, "start")), cpu.get((name, "end"))
        late = over(work, FRAME_120HZ_NS)
        summary["phases"].append({
            "phase": name,
            "seconds": round(seconds, 1),
            "switches": switches,
            "frames": presented,
            "fps": round(presented / seconds, 1) if seconds else None,
            "over_120hz": late,
            "over_120hz_pct": round(100 * late / presented, 2) if presented else None,
            "work_ms": quantiles(work),
            "shown_ms": quantiles(shown),
            "draw_ms": quantiles(draw),
            "cpu_pct": round(100 * (cpu_end - cpu_start) / ((end - start) / 1000), 1)
            if cpu_start is not None and cpu_end is not None
            else None,
        })
        # Each switch changes the window, so each needs a frame of its own,
        # up to one a refresh; far fewer mean the window was not drawing.
        refresh_hz = 1e9 / min(refresh) if refresh else 60
        expected = min(switches * seconds / ((end - start) / 1000), refresh_hz * seconds) if switches else 0
        if presented < 0.5 * expected:
            summary["warnings"].append(
                f"{name}: {presented} frames for about {switches} switches: the window was not drawing "
                "(covered, minimized or the screen locked); run with --foreground or in a VM"
            )
    cores = os.cpu_count() or 1
    if load and max(load) > cores / 2:
        summary["warnings"].append(
            f"load average reached {max(load):.1f} on {cores} cores during the run: other work skews the times"
        )
    if loaded is not None and loaded < max(1, min(8, len(starts))):
        summary["warnings"].append(f"only {loaded} shells got work: their tabs never drew, or hc/tmux is missing")
    return summary


def quantiles(histogram):
    return {
        name: None if value is None else round(value / 1e6, 2)
        for name, value in (
            ("p50", quantile(histogram, 0.5)),
            ("p95", quantile(histogram, 0.95)),
            ("p99", quantile(histogram, 0.99)),
            ("max", quantile(histogram, 1.0)),
        )
    }


def print_table(summary, out):
    refresh = ", ".join(f"{ms} ms" for ms in summary["refresh_ms"]) or "unknown"
    print(f"\nDisplay refresh seen: {refresh}. Each frame judged against 8.33 ms (120 Hz).")
    load = ", ".join(str(value) for value in summary["load_average"]) or "-"
    print(f"Shells given work: {summary['shells_loaded']}. Load average at start and end: {load}.\n")
    rows = [("phase", "switches", "frames", "fps", "over 8.33ms", "work p50/p99/max", "shown p50/p99/max", "CPU")]
    for phase in summary["phases"]:
        if "error" in phase:
            rows.append((phase["phase"], phase["error"], "", "", "", "", "", ""))
            continue
        work, shown = phase["work_ms"], phase["shown_ms"]
        rows.append((
            phase["phase"],
            str(phase["switches"] or "-"),
            str(phase["frames"]),
            str(phase["fps"]),
            f"{phase['over_120hz']} ({phase['over_120hz_pct']}%)" if phase["frames"] else "-",
            "/".join(fmt(work[q]) for q in ("p50", "p99", "max")),
            "/".join(fmt(shown[q]) for q in ("p50", "p99", "max")),
            f"{phase['cpu_pct']}%" if phase["cpu_pct"] is not None else "-",
        ))
    widths = [max(len(row[column]) for row in rows) for column in range(len(rows[0]))]
    for index, row in enumerate(rows):
        print("  ".join(cell.ljust(width) if column == 0 else cell.rjust(width) for column, (cell, width) in enumerate(zip(row, widths))))
        if index == 0:
            print("  ".join("-" * width for width in widths))
    print("\nTimes in ms. work: a frame's main-thread time; shown: a change to its frame on screen.")
    for warning in summary["warnings"]:
        print(f"warning: {warning}")
    print(f"Logs and summary.json in {out}")


def fmt(value):
    return "-" if value is None else f"{value:.1f}"


def main():
    args = parse_args()
    binary = Path(args.binary)
    if not binary.exists():
        sys.exit(f"tabbench: no {binary}; build it with: cargo build --release -p moonframe-app --features profiler")
    out = Path(args.out) if args.out else Path(tempfile.mkdtemp(prefix="tabbench-"))
    out.mkdir(parents=True, exist_ok=True)
    for stale in ("phases.jsonl", "frames.jsonl"):
        (out / stale).unlink(missing_ok=True)
    root = out / "run"
    env = isolated_env(root)
    user = root / "user"
    link_app(str(binary), user, env)

    env.update({
        "MOONFRAME_FRAME_LOG": str(out / "frames.jsonl"),
        "TABBENCH_OUT": str(out),
        "TABBENCH_TABS": str(args.tabs),
        "TABBENCH_SWITCH_MS": args.switch_ms,
        "TABBENCH_SECONDS": str(args.seconds),
        "TABBENCH_IDLE_SECONDS": str(args.idle_seconds),
        "TABBENCH_BACKEND": args.backend,
        "TABBENCH_NAMESPACE": NAMESPACE,
    })
    if args.overlay:
        env["MOONFRAME_FRAME_OVERLAY"] = args.overlay
    command = [str(binary), "--user", str(user), "--profile", "tabbench", "--release"]
    if not args.foreground:
        command.append("--background")
    switching = len([ms for ms in args.switch_ms.split(",") if ms.strip()])
    timeout = 60 + args.tabs * 1.5 + 3 * (args.idle_seconds + 2) + switching * (args.seconds + 3)
    print(f"tabbench: {args.tabs} tabs, switching every {args.switch_ms} ms; logs in {out}", file=sys.stderr)
    # A window draws no frames while the screen saver runs or the display
    # sleeps: hold both off, declaring the user active, for the run.
    awake = None
    if shutil.which("caffeinate"):
        awake = subprocess.Popen(["caffeinate", "-d", "-u", "-t", str(int(timeout))])
    load = [os.getloadavg()[0]]
    with open(out / "app.log", "w") as log:
        app = subprocess.Popen(command, env=env, stdout=log, stderr=subprocess.STDOUT, cwd=REPO)
        try:
            cpu = wait_for_done(app, out / "phases.jsonl", out / "frames.jsonl", timeout)
            load.append(os.getloadavg()[0])
        finally:
            stop(app)
            clean_up(env, args.backend)
            if awake:
                awake.terminate()

    frames = read_lines(out / "frames.jsonl")
    if not frames:
        sys.exit("tabbench: the app wrote no frame log: build it with --features profiler")
    summary = summarize(read_lines(out / "phases.jsonl"), frames, cpu, load)
    (out / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    if args.json:
        print(json.dumps(summary, indent=2))
    else:
        print_table(summary, out)


if __name__ == "__main__":
    main()
