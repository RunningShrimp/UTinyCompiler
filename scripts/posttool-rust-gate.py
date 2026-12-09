#!/usr/bin/env python3
"""PostToolUse gate: 300-line ratchet + rustfmt --check for edited Rust sources.

Contract (T16 · OPT-03):
- Scope: `crates/*/src/**/*.rs` and root `src/**/*.rs` only.
- Line ratchet: 300 lines unless the path is registered with a higher cap in
  tests/crate_file_layout.rs (single source of truth, parsed live).
- Formatting: `rustfmt --check --edition 2024` must pass.
- Exit 2 feeds the message back to the editor agent; exit 0 is silent.
- Budget: <1s per invocation (no cargo invocation).
"""

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import PurePosixPath

LIMIT = 300
CAPS_RE = re.compile(r'\(\s*"([^"]+\.rs)"\s*,\s*(\d+)\s*,')
EXCLUDED_ROOTS = ("tests", "target", "docs", "scripts")


def registered_caps(root: str) -> dict[str, int]:
    table = os.path.join(root, "tests", "crate_file_layout.rs")
    try:
        with open(table, "r", encoding="utf-8") as handle:
            text = handle.read()
    except OSError:
        return {}
    return {path: int(cap) for path, cap in CAPS_RE.findall(text)}


def in_scope(rel: str) -> bool:
    path = PurePosixPath(rel)
    if path.suffix != ".rs" or "src" not in path.parts:
        return False
    return path.parts[0] not in EXCLUDED_ROOTS


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", default=".")
    args = parser.parse_args()

    raw = sys.stdin.read()
    try:
        payload = json.loads(raw) if raw.strip() else {}
    except json.JSONDecodeError:
        return 0

    tool_input = payload.get("tool_input", payload)
    candidate = tool_input.get("file_path") or tool_input.get("path") or ""
    if not candidate:
        return 0

    root = os.path.abspath(args.root)
    resolved = os.path.abspath(candidate)
    if not resolved.startswith(root + os.sep):
        return 0
    rel = os.path.relpath(resolved, root)
    if not in_scope(rel) or not os.path.isfile(resolved):
        return 0

    with open(resolved, "r", encoding="utf-8", errors="replace") as handle:
        lines = sum(1 for _ in handle)

    cap = registered_caps(root).get(rel, LIMIT)
    if lines > cap:
        registered = "" if cap != LIMIT else " (unregistered, default ratchet)"
        print(
            f"{rel}: {lines} lines exceeds the {cap}-line ratchet{registered}. "
            f"Split the file along a responsibility boundary; to register a "
            f"temporary cap, add ('{rel}', <cap>, <reason>) to "
            f"tests/crate_file_layout.rs and justify it.",
            file=sys.stderr,
        )
        return 2

    fmt = subprocess.run(
        ["rustfmt", "--check", "--edition", "2024", resolved],
        capture_output=True,
        text=True,
        timeout=5,
    )
    if fmt.returncode != 0:
        first = (fmt.stdout or fmt.stderr or "").strip().splitlines()
        detail = first[0] if first else "diff"
        print(
            f"{rel}: rustfmt --check failed ({detail}). "
            f"Run `cargo fmt --all` before continuing.",
            file=sys.stderr,
        )
        return 2

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
