#!/usr/bin/env python3
"""Deny edits to protected paths when invoked by a Claude Code hook."""

import argparse
import json
import os
import sys


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", default=".")
    parser.add_argument("--protected", action="append", default=[])
    args = parser.parse_args()

    raw = sys.stdin.read()
    try:
        payload = json.loads(raw) if raw.strip() else {}
    except json.JSONDecodeError:
        print("protected-path hook rejected malformed tool input", file=sys.stderr)
        return 2

    tool_input = payload.get("tool_input", payload)
    candidate = tool_input.get("path") or tool_input.get("file_path") or ""
    if not candidate:
        return 0

    root = os.path.abspath(args.root)
    resolved = os.path.abspath(os.path.join(root, candidate))
    for protected in args.protected:
        protected_path = os.path.abspath(os.path.join(root, protected))
        if resolved == protected_path or resolved.startswith(protected_path + os.sep):
            print(f"protected path: {os.path.relpath(resolved, root)}", file=sys.stderr)
            return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
