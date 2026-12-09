#!/usr/bin/env python3
"""Unit tests for scripts/pretool-protect.py contract (T16 · OPT-03).

Covers: Cargo.toml path blocking, high-risk Bash command blocking,
safe-command pass-through, and the settings.json wiring contract.
"""

import json
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HOOK = ROOT / "scripts" / "pretool-protect.py"
SETTINGS = ROOT / ".claude" / "settings.json"


def run_hook(payload, *extra_args):
    proc = subprocess.run(
        ["python3", str(HOOK), "--root", str(ROOT), *extra_args],
        input=json.dumps(payload),
        capture_output=True,
        text=True,
        timeout=10,
    )
    return proc.returncode, proc.stderr


class TestPathProtection(unittest.TestCase):
    def test_edit_cargo_toml_blocked(self):
        code, err = run_hook({"tool_input": {"file_path": "Cargo.toml"}},
                             "--protected", "Cargo.toml")
        self.assertEqual(code, 2, f"Cargo.toml edit must be blocked, stderr={err}")
        self.assertIn("Cargo.toml", err)

    def test_edit_env_blocked(self):
        code, _ = run_hook({"tool_input": {"file_path": ".env"}},
                           "--protected", ".env", "--protected", "Cargo.toml")
        self.assertEqual(code, 2)

    def test_edit_regular_source_allowed(self):
        code, _ = run_hook(
            {"tool_input": {"file_path": "crates/utiny-core/src/lib.rs"}},
            "--protected", "Cargo.toml")
        self.assertEqual(code, 0)


class TestBashBlocking(unittest.TestCase):
    DESTRUCTIVE = [
        "git reset --hard HEAD~1",
        "git clean -fd",
        "git checkout -- crates/utiny-core/src/lib.rs",
        "git push --force origin main",
        "cargo add serde",
        "cargo rm serde",
        "pnpm add left-pad",
        "npm install left-pad",
        "cargo add serde && cargo build",
    ]

    def test_high_risk_bash_blocked(self):
        for cmd in self.DESTRUCTIVE:
            code, err = run_hook({"tool_name": "Bash", "tool_input": {"command": cmd}},
                                 "--protected", "Cargo.toml")
            self.assertEqual(code, 2, f"must block: {cmd!r}, stderr={err}")
            self.assertTrue(err.strip(), f"block reason required for {cmd!r}")

    def test_safe_bash_allowed(self):
        for cmd in [
            "cargo test --locked --workspace --all-targets",
            "git status --short",
            "cargo build --locked --workspace",
            "bash scripts/self-check.sh",
            "git add src/main.rs && git commit -m 'x'",
        ]:
            code, err = run_hook({"tool_name": "Bash", "tool_input": {"command": cmd}},
                                 "--protected", "Cargo.toml")
            self.assertEqual(code, 0, f"must allow: {cmd!r}, stderr={err}")


class TestSettingsWiring(unittest.TestCase):
    def test_settings_json_contract(self):
        data = json.loads(SETTINGS.read_text(encoding="utf-8"))
        hooks = data.get("hooks", {})
        pre = hooks.get("PreToolUse", [])
        matchers = " ".join(entry.get("matcher", "") for entry in pre)
        commands = " ".join(
            h.get("command", "") for entry in pre for h in entry.get("hooks", []))
        self.assertIn("Bash", matchers, "PreToolUse must cover Bash")
        self.assertIn("Edit", matchers, "PreToolUse must cover Edit")
        self.assertIn("Cargo.toml", commands, "pretool hook must protect Cargo.toml")
        post = hooks.get("PostToolUse", [])
        post_commands = " ".join(
            h.get("command", "") for entry in post for h in entry.get("hooks", []))
        self.assertIn("posttool-rust-gate.py", post_commands,
                      "PostToolUse must wire the rust gate")
        post_matchers = " ".join(entry.get("matcher", "") for entry in post)
        self.assertIn("Edit", post_matchers)


if __name__ == "__main__":
    unittest.main()
