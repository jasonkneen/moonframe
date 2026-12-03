#!/usr/bin/env python3
"""Check capability dependency boundaries; --lint also builds each selection."""

import argparse
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def cargo(*args, capture=False):
    return subprocess.run(
        ["cargo", *args], cwd=ROOT, check=True, text=True,
        stdout=subprocess.PIPE if capture else None,
    ).stdout


def selection(feature, minimal=None):
    """Only `feature`; with none, `minimal`, as the starter has to name a renderer."""
    chosen = feature or minimal
    return ["--no-default-features", *(["--features", chosen] if chosen else [])]


def dependencies(package, feature):
    minimal = "gpui" if package == "moonframe-app" else None
    output = cargo(
        "tree", "--locked", "-p", package, *selection(feature, minimal),
        "--edges", "normal,build", "--prefix", "none", "--format", "{p}",
        capture=True,
    )
    return {line.split()[0] for line in output.splitlines() if line.strip()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lint", action="store_true")
    parser.add_argument("--release", action="store_true", help="lint with the release profile")
    parser.add_argument("--shard", default="1/1", metavar="I/N",
                        help="with --lint, build only the I-th of N equal parts of the selections")
    args = parser.parse_args()
    metadata = json.loads(cargo("metadata", "--locked", "--format-version", "1",
                                "--no-deps", capture=True))
    manifests = {package["name"]: package["features"] for package in metadata["packages"]}
    library, starter = manifests["moonframe"], manifests["moonframe-app"]
    features = set(library) - {"default"}
    # `gpui` and `rune` choose the renderer; `moonframe` is `gpui`'s dependency.
    starter_only = {"gpui", "moonframe", "pattern-capture", "patterns", "rune"}
    assert features == set(starter) - {"default"} - starter_only, "starter must forward every capability"
    rune_shared = set(manifests["moonframe-rune"]) - {"default", "ghostty", "sealed"}
    for name in features:
        expected = [f"moonframe/{name}"]
        if name in rune_shared:
            expected.append(f"moonframe-rune?/{name}")
        assert sorted(starter[name]) == sorted(expected), name
    # Off in the library, on in the starter: Ghostty needs Zig, and few apps
    # need a street map, LaTeX, live video or what long runs ask of the machine.
    opt_in = {"awake", "chat-ui", "crash", "diagram", "displays", "dock", "documents", "files", "ghostty", "guard", "hotkey", "http", "map", "math", "messaging", "notes", "pi", "planner", "procs", "projects", "restart",
              "secrets", "share", "socket", "speech", "status-item", "storage", "terminals", "tracks", "transcripts", "video", "words"}
    assert set(starter["default"]) == set(library["default"]) | opt_in | {"gpui"}

    optional = {
        # keep-sorted start
        "acp": "moonframe-acp",
        "chat": "moonframe-chat",
        "diagram": "moonframe-diagram",
        "docs": "moonframe-docs",
        "documents": "moonframe-documents",
        "forge": "moonframe-forge",
        "git": "moonframe-git",
        "notes": "moonframe-notes",
        "pi": "moonframe-pi",
        "planner": "moonframe-planner",
        "procs": "moonframe-procs",
        "projects": "moonframe-projects",
        "shell": "moonframe-shell",
        "speech": "moonframe-speech",
        "terminals": "moonframe-terminals",
        "tracks": "moonframe-edit",
        "transcripts": "moonframe-transcripts",
        "usage": "moonframe-usage",
        "wasm": "wasmtime",
        # keep-sorted end
    }
    for feature in ["", "browser", "terminal", "alacritty", "ghostty", "herdr-core",
                    "map", "markdown", "prose", "updates"]:
        for package in ["moonframe", "moonframe-app"]:
            deps = dependencies(package, feature)
            terminal = feature in {"terminal", "alacritty", "ghostty"}
            assert ("moonframe-terminal" in deps) == terminal, (package, feature, "terminal")
            assert ("portable-pty" in deps) == terminal, (package, feature, "pty")
            if sys.platform in {"darwin", "win32"}:
                assert ("lb-wry" in deps) == (feature == "browser"), (package, feature, "browser")
            if feature != "browser":
                assert "lb-wry" not in deps and "objc2-web-kit" not in deps, (package, feature, "browser")
            assert ("libghostty-vt" in deps) == (feature == "ghostty"), (package, feature, "ghostty")
            if feature != "herdr-core":
                assert ("alacritty_terminal" in deps) == (feature == "alacritty"), (package, feature, "alacritty")
            for capability, dependency in optional.items():
                assert dependency not in deps, (package, feature, capability)
            if feature in {"", "browser", "terminal", "alacritty", "ghostty", "map", "markdown",
                           "prose", "updates"}:
                # HTTP only for the updater and the map's tiles and routes.
                for dependency in ["ureq", "rustls", "ring"]:
                    assert (dependency in deps) == (feature in {"map", "updates"}), (package, feature, dependency)
        print(f"ok: dependency boundaries ({feature or 'minimal'})", flush=True)

    if args.lint:
        # One package at a time: workspace feature unification would mask
        # missing cfg gates and accidentally enabled defaults.
        index, count = (int(part) for part in args.shard.split("/"))
        assert 1 <= index <= count, f"--shard {args.shard}: want I/N with 1 <= I <= N"
        for feature in ["", *sorted(features)][index - 1::count]:
            print(f"lint: {feature or 'minimal'}", flush=True)
            cargo("clippy", "--quiet", "--locked", "-p", "moonframe-app", "-p", "moonframe",
                  *(["--release"] if args.release else []),
                  "--all-targets", *selection(feature, "moonframe-app/gpui"), "--", "-D", "warnings")


if __name__ == "__main__":
    main()
