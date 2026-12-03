#!/usr/bin/env python3
"""What an app costs while nobody touches it: `just idlebench [APP...]`.

Opens each app (an example's name, or `app` for the starter) with folders of
its own, as `scripts/tabbench.py` does, lets it settle, then counts over a
measured stretch the frames it draws, those over 8.33 ms (a 120 Hz frame),
its CPU, and the slow frames, messages and views its perf log names. An idle
window should draw no frames and use next to no CPU; anything else is work
nobody sees. The binary must be built with the `profiler` feature (the recipe
does), and the window must be on screen (`--foreground`, or a VM).
"""

import argparse
import json
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))

import tabbench  # noqa: E402

REPO = tabbench.REPO
SLOW = re.compile(r"WARN.*moonframe::perf.*?: (.*)$")


def parse_args():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("apps", nargs="*", help="example names, or `app` for the starter (default: the starter)")
    parser.add_argument("--all", action="store_true", help="the starter and every example")
    parser.add_argument("--binary", default=str(REPO / "target/release/moonframe"))
    parser.add_argument("--settle", type=float, default=6, help="seconds before measuring")
    parser.add_argument("--seconds", type=float, default=10, help="seconds measured")
    parser.add_argument("--foreground", action="store_true")
    parser.add_argument("--out", help="folder for the logs and idle.json (default: a new one in /tmp)")
    return parser.parse_args()


def measure(name, args, out):
    """Runs one app idle; returns its row of the report."""
    folder = out / name
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    root = folder / "run"
    env = tabbench.isolated_env(root)
    user = root / "user"
    command = [args.binary, "--user", str(user), "--release"]
    if name != "app":
        try:
            tabbench.link_app(args.binary, user, env, REPO / "examples" / name)
        except subprocess.CalledProcessError:
            return {"app": name, "error": "could not be linked as a profile"}
        command += ["--profile", name]
    else:
        command.append(str(REPO / "app"))
    if not args.foreground:
        command.append("--background")
    frames_path = folder / "frames.jsonl"
    env["MOONFRAME_FRAME_LOG"] = str(frames_path)
    env["RUST_LOG"] = "moonframe::perf=warn,warn"
    awake = None
    if shutil.which("caffeinate"):
        awake = subprocess.Popen(["caffeinate", "-d", "-u", "-t", str(int(args.settle + args.seconds + 30))])
    with open(folder / "app.log", "w") as log:
        app = subprocess.Popen(command, env=env, stdout=log, stderr=subprocess.STDOUT, cwd=REPO)
        try:
            time.sleep(args.settle)
            start_ms, start_cpu = int(time.time() * 1000), tabbench.cpu_seconds(app.pid)
            log_start = (folder / "app.log").stat().st_size
            time.sleep(args.seconds)
            end_ms, end_cpu = int(time.time() * 1000), tabbench.cpu_seconds(app.pid)
            time.sleep(1.2)
            exited = app.poll()
        finally:
            tabbench.stop(app)
            tabbench.clean_up(env, "auto")
            if awake:
                awake.terminate()
    row = {"app": name}
    if exited is not None:
        row["error"] = f"exited ({exited}) while measured"
        return row
    frames = tabbench.read_lines(frames_path)
    span = tabbench.bounds(frames, start_ms, end_ms)
    if span is None:
        row["error"] = "no frame log: built without the profiler feature?"
        return row
    first, last = span
    seconds = (last["unix_ms"] - first["unix_ms"]) / 1000
    work = tabbench.subtract(tabbench.merged_refresh(last, "work"), tabbench.merged_refresh(first, "work"))
    drawn = sum(count for _, count in work)
    slow = []
    with open(folder / "app.log", errors="replace") as log:
        log.seek(log_start)
        for line in log:
            found = SLOW.search(re.sub(r"\x1b\[[0-9;]*m", "", line))
            if found:
                slow.append(found.group(1).strip())
    row.update({
        "seconds": round(seconds, 1),
        "frames": drawn,
        "fps": round(drawn / seconds, 1) if seconds else None,
        "over_120hz": tabbench.over(work, tabbench.FRAME_120HZ_NS),
        "work_ms": tabbench.quantiles(work),
        "cpu_pct": round(100 * (end_cpu - start_cpu) / ((end_ms - start_ms) / 1000), 1)
        if start_cpu is not None and end_cpu is not None
        else None,
        "slow": slow[:20],
        "slow_count": len(slow),
    })
    return row


def main():
    args = parse_args()
    if not Path(args.binary).exists():
        sys.exit(f"idlebench: no {args.binary}; build it with: cargo build --release -p moonframe-app --features profiler")
    names = list(args.apps) or ["app"]
    if args.all:
        names = ["app"] + sorted(path.parent.name for path in (REPO / "examples").glob("*/moonframe.toml"))
    out = Path(args.out) if args.out else Path(tempfile.mkdtemp(prefix="idlebench-"))
    out.mkdir(parents=True, exist_ok=True)
    rows = []
    for name in names:
        print(f"  {name}...", file=sys.stderr, flush=True)
        rows.append(measure(name, args, out))
        (out / "idle.json").write_text(json.dumps(rows, indent=2) + "\n")
    table = [("app", "frames", "fps", "over 8.33ms", "work p50/p99/max", "CPU", "slow")]
    for row in rows:
        if "error" in row:
            table.append((row["app"], row["error"], "", "", "", "", ""))
            continue
        work = row["work_ms"]
        table.append((
            row["app"],
            str(row["frames"]),
            str(row["fps"]),
            str(row["over_120hz"]),
            "/".join(tabbench.fmt(work[q]) for q in ("p50", "p99", "max")),
            f"{row['cpu_pct']}%" if row["cpu_pct"] is not None else "-",
            str(row["slow_count"]),
        ))
    widths = [max(len(row[column]) for row in table) for column in range(len(table[0]))]
    for index, row in enumerate(table):
        print("  ".join(cell.ljust(width) if column == 0 else cell.rjust(width) for column, (cell, width) in enumerate(zip(row, widths))))
        if index == 0:
            print("  ".join("-" * width for width in widths))
    print(f"\nIdle for {args.seconds:g} s after {args.settle:g} s to settle. Logs and idle.json in {out}")


if __name__ == "__main__":
    main()
