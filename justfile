default:
    @just --list

# rustfmt.toml uses unstable options, so formatting runs on nightly while
# builds, clippy and tests use the stable rust-toolchain.toml.
nightly_toolchain := "nightly-2026-06-20"

# Open the window on the built-in app folder, with ~/.config/moonframe
# over it; it reloads as either changes.
run dir="app":
    cargo run --release -p moonframe-app -- {{dir}}

# Open the example app built on the library (examples/host): its own
# binary, with Rust views and a native provider.
run-host:
    cargo run --release -p moonframe-host-example

# Load every module headlessly, ~/.config/moonframe included, and report
# problems; run after each edit.
check dir="app":
    cargo run --quiet --release -p moonframe-app -- --check {{dir}}

# The same for the built-in app alone, whatever ~/.config holds.
check-builtin dir="app":
    cargo run --quiet --release -p moonframe-app -- --check --no-user {{dir}}

# Load the example apps in examples/ headlessly, each as a profile in a
# throwaway user folder, and type-check their Luau.
check-examples:
    cargo build --quiet --release -p moonframe-app -p moonframe-host-example -p moonframe-portable-example
    scripts/check-examples.sh target/release/moonframe target/release/host-example target/release/portable-example
    just types examples

# Open the demo gallery (examples/demo): every example app as a picture; a
# click opens one as a window of its own, any number at once, each with the
# Send feedback `?` to have an agent fix it. Profiles go in a user folder of
# their own (USER), so yours stays as it is.
demo user="~/.local/share/moonframe/demo":
    #!/usr/bin/env bash
    set -euo pipefail
    user="{{user}}"
    user="${user/#\~/$HOME}"
    cargo build --quiet --release -p moonframe-app
    bin=target/release/moonframe
    if ! grep -qs "url = \"$PWD/examples/demo\"" "$user/profiles/demo/packages.toml"; then
        "$bin" --user "$user" app remove demo --force >/dev/null 2>&1 || true
        "$bin" --user "$user" app link examples/demo --yes >/dev/null
    fi
    exec "$bin" --user "$user" --profile demo

# List the example apps, or open one by name as a window of its own (`just app
# pilot`), in the user folder the gallery uses. Anything after the name goes to
# the app (`just app pilot --check`). MOONFRAME_USER names another folder.
app name="" *args:
    #!/usr/bin/env bash
    set -euo pipefail
    list() {
        for manifest in examples/*/moonframe.toml; do
            title=$(sed -n 's/^title *= *"\(.*\)".*/\1/p' "$manifest" | head -1)
            printf '  %-14s %s\n' "$(basename "$(dirname "$manifest")")" "$title"
        done
    }
    name="{{name}}"
    if [ -z "$name" ]; then
        echo "Open one with: just app NAME"
        list
        exit
    fi
    if [ ! -f "examples/$name/moonframe.toml" ]; then
        echo "No example app is called $name. These are:" >&2
        list >&2
        exit 1
    fi
    user="${MOONFRAME_USER:-$HOME/.local/share/moonframe/demo}"
    cargo build --quiet --release -p moonframe-app
    bin=target/release/moonframe
    if ! grep -qs "url = \"$PWD/examples/$name\"" "$user/profiles/$name/packages.toml"; then
        "$bin" --user "$user" app remove "$name" --force >/dev/null 2>&1 || true
        "$bin" --user "$user" app link "examples/$name" --yes >/dev/null
    fi
    exec "$bin" --user "$user" --profile "$name" {{args}}

# Open Pilot, the pi coding agent app: `just app pilot`.
pilot: (app "pilot")

# Pilot's providers end to end, on the real pi and a mock model: `cargo test`
# leaves these out, as CI has no pi.
test-pilot:
    cargo test --locked -p moonframe-pi -- --include-ignored

# The media engine (crates/moonframe-media/engine), which links FFmpeg and so
# builds on its own: `brew install ffmpeg pkg-config` first. The `media`
# provider builds it by itself in a checkout; this is for trying it.
media-engine:
    cargo build --locked --release --manifest-path crates/moonframe-media/engine/Cargo.toml

# The engine's lint and tests, on files the `ffmpeg` command makes: `cargo
# test` leaves it out, as CI has no FFmpeg.
test-media:
    cargo clippy --locked --all-targets --manifest-path crates/moonframe-media/engine/Cargo.toml -- -D warnings
    cargo test --locked --release --manifest-path crates/moonframe-media/engine/Cargo.toml
    cargo test --locked -p moonframe-media --features native -- --include-ignored

# Browse reusable patterns in their own app, alongside the app being built.
patterns:
    python3 scripts/patterns-data.py
    cargo run --quiet --release -p moonframe-app --bin moonframe-patterns --no-default-features --features patterns -- --dev

# Fail when docs.moonframe.dev's WASM guide is behind docs/wasm-providers.md.
wasm-guide-check:
    uv run -q website/tools/wasm-guide.py --check

# Validate patterns and their generated website/native catalogs.
patterns-check:
    python3 scripts/patterns-data.py --check
    cargo run --quiet --release -p moonframe-app --bin moonframe-patterns --no-default-features --features patterns -- --check --no-user
    just types patterns/app

# Export real native previews to the docs, using the app's own GPU scene.
pattern-shots:
    cargo build --quiet --release -p moonframe-app --bin moonframe-patterns --no-default-features --features pattern-capture
    python3 scripts/pattern-shots.py

# Build Moonframe.app (release binary, staged app, icon) in target/bundle.
bundle out="target/bundle":
    scripts/bundle-app.sh {{out}}

# Build a profile's app as a standalone release bundle (its title, id and
# icon; no Components… or Inspect Element) in target/bundle.
bundle-app profile out="target/bundle":
    scripts/bundle-app.sh {{out}} {{profile}}

# App-specific native features and only the Luau/provider dependency closure.
bundle-app-sealed profile out="target/bundle":
    scripts/bundle-app.sh "{{out}}" "{{profile}}" --sealed

# The same from an app folder with local requirements, without installing it.
bundle-sealed app out="target/bundle":
    python3 scripts/bundle_sealed.py --app "{{app}}" --out "{{out}}"

# Inspect what a sealed build keeps before compiling anything.
bundle-plan app:
    python3 scripts/bundle_sealed.py --app "{{app}}" --plan

# Dependency closure, dynamic hints, overrides and resource pruning.
test-sealed-bundles:
    PYTHONDONTWRITEBYTECODE=1 python3 scripts/test_sealed_bundle.py

# Build a profile's app and write what its GitHub release carries to DIST:
# the bundle as <Title>-<version>-<target>.zip (.tar.gz on Linux) and
# SHA256SUMS, the files Check for Updates looks for (docs/updates.md).
release-app profile dist="target/dist":
    DIST={{dist}} scripts/bundle-app.sh target/bundle {{profile}}

# Build the app and install it in /Applications, to try mods that live in
# ~/.config/moonframe against the app as users get it.
install:
    scripts/install-app.sh

# The component catalogue agents read: write the moonframe-components skill from
# app/components and crates/moonframe-core/src/catalogue/elements.md.
components dir="app":
    mkdir -p .claude/skills/moonframe-components
    cargo run --quiet --release -p moonframe-app -- --no-user --catalogue {{dir}} > target/components.md
    mv target/components.md .claude/skills/moonframe-components/SKILL.md

# Fail when the moonframe-components skill is out of date with the components.
components-check dir="app":
    cargo run --quiet --release -p moonframe-app -- --no-user --catalogue {{dir}} > target/components.md
    diff -u .claude/skills/moonframe-components/SKILL.md target/components.md

# Stage the built-in app as it ships in the bundle (Contents/Resources/app):
# wasm providers prebuilt to provider.wasm, without their sources.
stage out="target/stage/app":
    scripts/stage-app.sh {{out}}

# Build and lint every wasm provider in app/providers, as the app would
# (`just providers "examples/*"` for the example apps').
providers dir="app":
    #!/usr/bin/env bash
    set -euo pipefail
    for manifest in {{dir}}/providers/*/Cargo.toml; do
        [ -e "$manifest" ] || continue
        echo "provider: $(basename "$(dirname "$manifest")")"
        # A provider carries its own copy of the interface, to build wherever
        # its app is copied; it must stay the one the host implements.
        local="$(dirname "$manifest")/wit/provider.wit"
        if [ -e "$local" ] && ! cmp -s "$local" wit/provider.wit; then
            echo "$local differs from wit/provider.wit; copy it again" >&2
            exit 1
        fi
        cargo clippy --quiet --release --target wasm32-wasip2 --manifest-path "$manifest" --target-dir target/providers -- -D warnings
        cargo build --quiet --release --target wasm32-wasip2 --manifest-path "$manifest" --target-dir target/providers
    done

# Build and lint the example apps' wasm providers.
providers-examples:
    just providers "examples/*"
    cargo clippy --quiet --release --target wasm32-wasip2 --manifest-path examples/capability-provider/Cargo.toml --target-dir target/providers -- -D warnings
    cargo build --quiet --release --target wasm32-wasip2 --manifest-path examples/capability-provider/Cargo.toml --target-dir target/providers
    cargo clippy --quiet --release --target wasm32-wasip2 --manifest-path examples/http-provider/Cargo.toml --target-dir target/providers -- -D warnings
    cargo build --quiet --release --target wasm32-wasip2 --manifest-path examples/http-provider/Cargo.toml --target-dir target/providers
    cargo check --quiet --target wasm32-wasip2 --manifest-path crates/moonframe-provider/Cargo.toml --features stateful --target-dir target/providers
    # examples/portable's provider, as the wasm build its `focus` folder runs.
    just providers examples/portable/app
    just providers examples/portable/bench
    # The same SDK crates compiled in, as `Portable` links them.
    cargo clippy --quiet --manifest-path examples/capability-provider/Cargo.toml --target-dir target/providers -- -D warnings
    cargo clippy --quiet --manifest-path examples/http-provider/Cargo.toml --target-dir target/providers -- -D warnings
    cargo clippy --quiet --all-targets --manifest-path examples/portable/app/providers/focus/Cargo.toml --target-dir target/providers -- -D warnings
    cargo test --quiet --manifest-path examples/portable/app/providers/focus/Cargo.toml --target-dir target/providers
    # The help desk's output against its published.json, natively.
    cargo test --quiet --manifest-path examples/helpdesk/providers/desk/Cargo.toml --target-dir target/providers
    cargo clippy --quiet --all-targets --manifest-path examples/portable/bench/providers/digest/Cargo.toml --target-dir target/providers -- -D warnings
    cargo test --quiet --manifest-path examples/portable/bench/providers/digest/Cargo.toml --target-dir target/providers
    cargo test --quiet --manifest-path crates/moonframe-provider/Cargo.toml --target-dir target/providers

# Download the pinned luau-lsp that `just types` uses (into target/tools).
setup-luau:
    scripts/setup-luau-lsp.sh

# Type each component's `use "name"` in types/moonframe.d.luau from its Props.
component-types:
    python3 -I scripts/component-types.py

# Fail when types/moonframe.d.luau's component types are out of date.
component-types-check:
    python3 -I scripts/component-types.py --check

# Type each provider's `app.<name>` and `send "provider:<name>"` in
# types/moonframe.d.luau from its types.luau.
provider-types:
    python3 -I scripts/provider-types.py

# Fail when types/moonframe.d.luau's provider types are out of date, or a
# provider's published.json does not match its types.luau.
provider-types-check:
    python3 -I scripts/test_provider_types.py
    python3 -I scripts/provider-types.py --check

# Check the T3 process provider against a local HTTP fixture.
test-t3:
    python3 -I scripts/test_t3_provider.py

# Type-check the app's Luau against types/moonframe.d.luau in strict mode;
# an app with its own typed providers, against those types too.
types dir="app":
    #!/usr/bin/env bash
    set -euo pipefail
    lsp=$(scripts/setup-luau-lsp.sh)
    python3 -I scripts/luau-types.py "$lsp" "{{dir}}"
    echo "ok: types in {{dir}}"

# Capture a running window to a PNG (macOS); pass the PID of the one you started.
screenshot out="target/screenshot.png" pid="":
    scripts/screenshot.sh {{out}} {{pid}}

# The starter drawn with Rune instead of GPUI, from the same Luau.
rune *args:
    cargo run --release -p moonframe-app --no-default-features --features rune -- {{args}}

# Every component's live demo on Rune, in a window of its own.
rune-gallery:
    MOONFRAME_RUNE_GALLERY=1 cargo run --release -p moonframe-app --no-default-features --features rune

# List the example apps, or open one on Rune as a window of its own (`just
# rune-app cadence`), each a profile in the user folder the gallery uses.
# Anything after the name goes to the app (`just rune-app cadence --check`).
# MOONFRAME_USER names another folder.
rune-app name="" *args:
    #!/usr/bin/env bash
    set -euo pipefail
    list() {
        for manifest in examples/*/moonframe.toml; do
            title=$(sed -n 's/^title *= *"\(.*\)".*/\1/p' "$manifest" | head -1)
            printf '  %-14s %s\n' "$(basename "$(dirname "$manifest")")" "$title"
        done
    }
    name="{{name}}"
    if [ -z "$name" ]; then
        echo "Open one with: just rune-app NAME"
        list
        exit
    fi
    if [ ! -f "examples/$name/moonframe.toml" ]; then
        echo "No example app is called $name. These are:" >&2
        list >&2
        exit 1
    fi
    user="${MOONFRAME_USER:-$HOME/.local/share/moonframe/demo}"
    cargo build --quiet --release -p moonframe-app --no-default-features --features rune
    bin="${CARGO_TARGET_DIR:-target}/release/moonframe"
    if ! grep -qs "url = \"$PWD/examples/$name\"" "$user/profiles/$name/packages.toml"; then
        "$bin" --user "$user" app remove "$name" --force >/dev/null 2>&1 || true
        "$bin" --user "$user" app link "examples/$name" --yes >/dev/null
    fi
    exec "$bin" --user "$user" --profile "$name" {{args}}

# Lint and test the Rune build, prove it links no GPUI, and load every built-in
# module and example app on it.
rune-check:
    scripts/check-rune.sh

# Capture one component's preview page to a PNG from a background instance
# that never takes focus and is stopped afterwards (macOS).
component-shot name out="" dir="app":
    scripts/component-shot.sh {{name}} {{ if out == "" { "target/components/" + name + ".png" } else { out } }} {{dir}}

# check, render (headless PNGs, light and dark), page (--open in Sheprd),
# open or close a live Mockups tab; `just mockup help` says more.
# Draw UI ideas from one Luau file with the app's own components
mockup *args:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --quiet --release -p moonframe-app --features capture
    bin="$(cd "${CARGO_TARGET_DIR:-target}" && pwd)/release/moonframe"
    # FILE and --out are read from where `just` was run, not from here.
    cd {{quote(invocation_directory())}}
    exec "$bin" mockup {{args}}

# Format Rust (nightly rustfmt) and TOML (taplo).
format:
    cargo +{{nightly_toolchain}} fmt --all
    cargo +{{nightly_toolchain}} fmt --manifest-path crates/moonframe-media/engine/Cargo.toml
    taplo fmt

# Check Rust and TOML formatting without writing.
format-check:
    cargo +{{nightly_toolchain}} fmt --all -- --check
    cargo +{{nightly_toolchain}} fmt --manifest-path crates/moonframe-media/engine/Cargo.toml -- --check
    taplo fmt --check

# Fail when a source file (Rust, Python, shell, Swift, Luau) is over 1,000
# lines; split it by responsibility instead (AGENTS.md).
check-file-size:
    scripts/check-file-size.sh

# Fail when a `keep-sorted start`/`end` region is out of order (AGENTS.md).
check-sorted:
    PYTHONDONTWRITEBYTECODE=1 python3 scripts/test_check_sorted.py
    python3 scripts/check-sorted.py

# Fail when architectural or security invariants regress (GATED sync, temp files, URL parsing).
check-invariants:
    PYTHONDONTWRITEBYTECODE=1 python3 scripts/test_check_invariants.py
    python3 scripts/check-invariants.py

# Model-check every TLA+ spec in specs/tla/ with TLC (requires tla2tools.jar or `tlc`).
check-tla:
    scripts/check-tla.sh

# Sort every `keep-sorted start`/`end` region in place.
sort:
    python3 scripts/check-sorted.py --fix

# Verify Cargo.lock is in sync with workspace manifests.
lockfile-check:
    cargo fetch --locked

lint: lockfile-check
    cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
    cargo clippy --locked -p moonframe-providers -p moonframe --no-default-features --features moonframe/alacritty --all-targets -- -D warnings
    cargo clippy --locked -p moonframe-app --no-default-features --features moonframe/sealed --all-targets -- -D warnings

test:
    cargo test --locked --workspace
    cargo test --locked --workspace --all-features
    cargo test --locked -p moonframe --no-default-features --features sealed --lib

# Play conformance/, the cases MoonSwift draws too (docs/moonswift-compat.md);
# `just conformance bless` fills each `expect` left null from what Moonframe draws.
conformance mode="":
    CONFORMANCE_BLESS={{ if mode == "bless" { "1" } else { "" } }} cargo test --locked -p moonframe-core --lib tests::conformance

# Audit the GitHub workflows (zizmor, actionlint) and the dependency graph
# (cargo-deny: advisories, licenses, sources) as CI does.
audit:
    zizmor .github/
    actionlint
    cargo deny check advisories bans licenses sources

# Build this Mac's apps with a [release] table, unsigned, as package.yml does.
package-apps out="target/dist":
    cargo build --locked --release -p moonframe-app
    scripts/release/package-apps.sh {{out}} target/release/moonframe

# Build this Mac's release packages, unsigned, as .github/workflows/package.yml
# does: the app and its disk image in target/dist.
package-macos out="target/dist":
    scripts/release/link-rust-llvm.sh
    cargo build --locked --release -p moonframe-app
    scripts/release/package-macos.sh {{out}} target/release/moonframe

# Publish main's HEAD as v<version in Cargo.toml> (bump it first) through the
# Release workflow, which waits for CI on that commit; see docs/releasing.md.
release:
    #!/usr/bin/env bash
    set -euo pipefail
    git fetch --quiet origin main
    sha=$(git rev-parse origin/main)
    version=$(scripts/release/version.sh)
    test "$(git rev-parse HEAD)" = "$sha" || { echo "check out origin/main ($sha) first" >&2; exit 1; }
    test -z "$(git status --porcelain)" || { echo "the working tree is not clean" >&2; exit 1; }
    echo "Releasing v$version from $sha"
    gh workflow run release.yml --ref main -f expected_sha="$sha"

ci: format-check check-file-size check-sorted check-invariants lint test test-t3 rune-check test-sealed-bundles component-types-check provider-types-check types providers providers-examples check-builtin components-check check-examples patterns-check wasm-guide-check
