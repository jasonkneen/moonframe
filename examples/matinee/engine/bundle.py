#!/usr/bin/env python3
"""Makes the engine stand on its own: copies the built binaries into
OUT/bin and every Homebrew library they load (FFmpeg, libass, and what
those load) into OUT/lib, points each at its neighbours with @rpath, and
signs them again (ad hoc). The folder then runs on a Mac without Homebrew:
a test machine, or later the app's bundle.

    python3 -B examples/matinee/engine/bundle.py TARGET_DIR OUT
"""

import os
import shutil
import subprocess
import sys

KEEP = ("/usr/lib/", "/System/")


def loads(path):
    """The libraries `path` names, as otool lists them."""
    out = subprocess.run(["otool", "-L", path], capture_output=True, text=True, check=True).stdout
    names = [line.strip().split(" (")[0] for line in out.splitlines()[1:]]
    return [name for name in names if name and not name.startswith(KEEP)]


def real(name, rpaths):
    if name.startswith("@rpath/"):
        for base in rpaths:
            candidate = os.path.join(base, name[len("@rpath/") :])
            if os.path.exists(candidate):
                return os.path.realpath(candidate)
        raise SystemExit(f"can't find {name}")
    if name.startswith("@loader_path/"):
        raise SystemExit(f"can't place {name}")
    return os.path.realpath(name)


def main():
    target, out = sys.argv[1], sys.argv[2]
    bin_dir, lib_dir = os.path.join(out, "bin"), os.path.join(out, "lib")
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(bin_dir)
    os.makedirs(lib_dir)
    binaries = []
    for name in ("matinee-engine", "grab"):
        source = os.path.join(target, "release", name)
        if os.path.exists(source):
            shutil.copy2(source, os.path.join(bin_dir, name))
            binaries.append(os.path.join(bin_dir, name))
    rpaths = ["/opt/homebrew/lib"]
    # name as written -> file in lib/
    placed = {}
    pending = list(binaries)
    while pending:
        path = pending.pop()
        for name in loads(path):
            source = real(name, rpaths + [os.path.dirname(path)])
            base = os.path.basename(source)
            if base not in placed.values():
                copy = os.path.join(lib_dir, base)
                if not os.path.exists(copy):
                    shutil.copy2(source, copy)
                    os.chmod(copy, 0o755)
                    pending.append(copy)
            placed[name] = base
    for path in binaries + [os.path.join(lib_dir, f) for f in os.listdir(lib_dir)]:
        is_lib = path.startswith(lib_dir)
        if is_lib:
            subprocess.run(["install_name_tool", "-id", "@rpath/" + os.path.basename(path), path], check=True, capture_output=True)
        for name in loads(path):
            if name in placed:
                subprocess.run(["install_name_tool", "-change", name, "@rpath/" + placed[name], path], check=True, capture_output=True)
        rpath = "@loader_path" if is_lib else "@executable_path/../lib"
        subprocess.run(["install_name_tool", "-add_rpath", rpath, path], capture_output=True)
        subprocess.run(["codesign", "--force", "--sign", "-", path], check=True, capture_output=True)
    print(f"{len(binaries)} binaries, {len(os.listdir(lib_dir))} libraries in {out}")


if __name__ == "__main__":
    main()
