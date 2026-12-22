#!/usr/bin/env python3
"""Brings a newer Vivi (https://github.com/Loafer19/vivi, MIT) into Moon Player.

    python3 tools/upstream_sync.py            # Vivi's newest release
    python3 tools/upstream_sync.py v0.17.0    # or a tag, branch or full commit id

Applies what changed in Vivi since the commit in tools/upstream.json to the working tree, with
git's three-way merge; nothing is committed. Start from a clean tree, solve the conflicts git
lists, then follow "Taking a newer Vivi" in CLAUDE.md.
"""

import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
STATE = os.path.join(ROOT, "tools", "upstream.json")

# What Moon Player takes from Vivi, minus what it dropped or writes itself.
TAKEN = ["Cargo.toml", "Cargo.lock", "build.rs", "deny.toml", "assets", "src", "ui", "tests", "tools", "packaging/windows",
         "docs/architecture.md", "docs/features.md", "docs/plugins-architecture.md", "docs/design/icon-map.md",
         "scripts/release-version.sh", "scripts/sample-media.sh"]
DROPPED = ["src/bin", "tests/mcp.rs", "src/settings/mcp_clients.rs",
           "packaging/windows/vivi.ico", "packaging/windows/vivi.iss", "packaging/windows/vivi.rc"]


def git(*args, check=True, **kw):
    return subprocess.run(["git", "-C", ROOT, *args], check=check, stdout=subprocess.PIPE, **kw).stdout


def main():
    if git("status", "--porcelain", "--untracked-files=no").strip():
        sys.exit("The working tree has changes: commit or stash them first.")
    with open(STATE, encoding="utf-8") as f:
        state = json.load(f)
    repo, old = state["repository"], state["commit"]
    if len(sys.argv) > 1:
        ref = sys.argv[1]
    else:
        tags = re.findall(r"refs/tags/(v\d+\.\d+\.\d+)$", git("ls-remote", "--tags", repo).decode(), re.M)
        ref = max(tags, key=lambda t: tuple(map(int, t[1:].split("."))))
    git("fetch", "--quiet", "--no-tags", "--depth=1", repo, old)
    git("fetch", "--quiet", "--no-tags", "--depth=1", repo, ref)
    new = git("rev-parse", "FETCH_HEAD^{commit}").decode().strip()
    version = re.search(r'^version = "([^"]+)"', git("show", f"{new}:Cargo.toml").decode(), re.M)[1]
    print(f"Vivi {state['version']} ({old[:9]}) -> {version} ({new[:9]})")
    if new == old:
        return

    skip = [f":(exclude){p}" for p in DROPPED]
    patch = git("diff", "--binary", "--no-renames", old, new, "--", *TAKEN, *skip)
    if patch:
        # Exit code 1: applied, with conflicts to solve.
        code = subprocess.run(["git", "-C", ROOT, "apply", "--3way", "--whitespace=nowarn"], input=patch).returncode
        if code and not git("status", "--porcelain", "--untracked-files=no").strip():
            sys.exit("Nothing was applied.")
    state.update(version=version, commit=new)
    with open(STATE, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps(state, indent=2) + "\n")

    dropped = git("diff", "--stat", old, new, "--", *DROPPED).decode()
    if dropped:
        print("\nChanged in files we dropped or renamed (packaging/windows/moon-player.*): look whether we need it.\n" + dropped)
    print("\nStill to do: conflicts (git status), VIVI_VERSION in src/plugins/packages.rs, the checks in CLAUDE.md.")


if __name__ == "__main__":
    main()
