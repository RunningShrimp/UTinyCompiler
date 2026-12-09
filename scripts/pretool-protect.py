#!/usr/bin/env python3
"""Deny edits to protected paths and high-risk Bash commands (Claude Code hook).

Contract (T16 · OPT-03):
- Edit/Write payloads: block writes under --protected paths (.env, Cargo.toml,
  Cargo.lock). Exit 2 blocks the tool call.
- Bash payloads: block destructive git commands and dependency mutations
  (R5: third-party dependencies require human approval). Exit 2 blocks.
- Everything else exits 0.
"""

import argparse
import json
import os
import sys

BLOCKED_COMMAND_PATTERNS = {
    "git reset --hard": "discards uncommitted work",
    "git clean -f": "deletes untracked files",
    "git checkout --": "discards uncommitted file changes",
    "git restore .": "discards uncommitted file changes",
    "git push --force": "rewrites remote history",
    "git push -f ": "rewrites remote history",
    "cargo add ": "R5: third-party dependency changes need human approval",
    "cargo rm ": "R5: dependency changes need human approval",
    "cargo remove ": "R5: dependency changes need human approval",
    "pnpm add ": "R5: third-party dependency changes need human approval",
    "pnpm remove ": "R5: dependency changes need human approval",
    "yarn add ": "R5: third-party dependency changes need human approval",
    "yarn remove ": "R5: dependency changes need human approval",
    "npm install ": "R5: third-party dependency changes need human approval",
    "npm i ": "R5: third-party dependency changes need human approval",
}


def check_bash(command: str) -> str | None:
    for pattern, reason in BLOCKED_COMMAND_PATTERNS.items():
        if pattern in command:
            return f"blocked pattern {pattern!r}: {reason}"
    return None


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
    command = tool_input.get("command")
    if command is not None:
        verdict = check_bash(command)
        if verdict is not None:
            print(verdict, file=sys.stderr)
            return 2
        return 0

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
