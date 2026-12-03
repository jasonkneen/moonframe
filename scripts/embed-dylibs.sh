#!/usr/bin/env bash
# Makes a macOS app bundle carry the dynamic libraries its executable
# links from outside the system (Homebrew's libtorrent and OpenSSL, for
# Riptide's native engine), so it runs on a Mac without them:
#
#   scripts/embed-dylibs.sh target/bundle/Riptide.app
#
# Each library, and what it links in turn, is copied to
# Contents/Frameworks and every reference is rewritten to
# @executable_path/../Frameworks; then the bundle is signed again (ad hoc,
# unless SIGN_IDENTITY names one).
set -euo pipefail

app=${1:?the .app to fix}
exe="$app/Contents/MacOS/moonframe"
frameworks="$app/Contents/Frameworks"
mkdir -p "$frameworks"

foreign() {
    otool -L "$1" | tail -n +2 | awk '{print $1}' | grep -v -E '^(/System/|/usr/lib/|@)' || true
}

# Breadth-first over what the executable and each copied library link.
queue=("$exe")
declare -a done=()
while [ ${#queue[@]} -gt 0 ]; do
    file=${queue[0]}
    queue=("${queue[@]:1}")
    for library in $(foreign "$file"); do
        name=$(basename "$library")
        target="$frameworks/$name"
        if [ ! -f "$target" ]; then
            cp "$library" "$target"
            chmod u+w "$target"
            install_name_tool -id "@executable_path/../Frameworks/$name" "$target" 2>/dev/null
            queue+=("$target")
            done+=("$name")
        fi
        install_name_tool -change "$library" "@executable_path/../Frameworks/$name" "$file" 2>/dev/null
    done
done

identity=${SIGN_IDENTITY:--}
for library in "$frameworks"/*.dylib; do
    [ -e "$library" ] && codesign --force --sign "$identity" "$library" >/dev/null 2>&1
done
codesign --force --deep --sign "$identity" "$app" >/dev/null 2>&1
left=$(for f in "$exe" "$frameworks"/*.dylib; do [ -e "$f" ] && foreign "$f"; done | sort -u)
if [ -n "$left" ]; then
    echo "still linked from outside: $left" >&2
    exit 1
fi
echo "embedded: ${done[*]:-nothing}"
