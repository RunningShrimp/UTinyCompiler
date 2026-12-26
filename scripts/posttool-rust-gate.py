#!/usr/bin/env python3
"""PostToolUse gate: rustfmt --check for edited Rust sources.

Contract (Constitution v2.0 C7/C11; 300-line ratchet repealed):
- Scope: `crates/*/src/**/*.rs` and root `src/**/*.rs` only.
- Formatting: `rustfmt --check --edition 2024` must pass.
- Exit 2 feeds the message back to the editor agent; exit 0 is silent.
- Budget: <1s per invocation (no cargo invocation).
"""

import argparse
import json
import os
import subprocess
import sys
from pathlib import PurePosixPath

EXCLUDED_ROOTS = ("tests", "target", "docs", "scripts")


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
