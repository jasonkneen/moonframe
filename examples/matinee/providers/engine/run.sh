#!/bin/sh
# Builds the engine (examples/matinee/engine, a Rust crate that links
# FFmpeg) when it is missing or older than its source, then becomes it.
# Without what it needs, it says so as the engine's state, which the window
# shows, and waits rather than failing again and again.
set -u
here=$(cd "$(dirname "$0")" && pwd)
crate="$here/../../engine"
target="${XDG_CACHE_HOME:-$HOME/.cache}/moonframe/matinee-engine"
binary="$target/release/matinee-engine"

# Says what is wrong as the engine's state, then waits for the app to
# close stdin, keeping stdout open: a closed output reads as a crash.
fail() {
    printf '{"state":"error","error":"%s"}\n' "$1"
    while read -r _; do :; done
    exit 0
}

# Started from the Finder, the app has a bare PATH.
PATH="$PATH:/opt/homebrew/bin:/usr/local/bin:$HOME/.cargo/bin"

[ "$(uname -s)" = Darwin ] || fail "The player needs macOS (VideoToolbox)."
if [ ! -x "$binary" ] || [ -n "$(find "$crate/src" "$crate/Cargo.toml" -newer "$binary" 2>/dev/null)" ]; then
    command -v cargo >/dev/null || fail "Building the engine needs Rust: https://rustup.rs"
    pkg-config --exists libavformat libavcodec libass 2>/dev/null ||
        fail "Building the engine needs FFmpeg and libass: brew install ffmpeg libass pkg-config"
    echo "building the engine..." >&2
    if cargo build --quiet --release --manifest-path "$crate/Cargo.toml" --target-dir "$target" >&2; then
        # Cargo leaves a binary that was already up to date alone.
        touch "$binary"
    elif [ -x "$binary" ]; then
        echo "the engine did not build; playing with the one built before" >&2
    else
        fail "The engine did not build; see the provider's log."
    fi
fi
exec "$binary"
