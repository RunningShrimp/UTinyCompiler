#!/usr/bin/env python3
"""Unit tests for scripts/posttool-rust-gate.py contract (Constitution v2.0 C7/C11).

Covers: 500-line formatted files pass (300-line ratchet repealed),
rustfmt --check enforcement, scope restriction to src/**/*.rs, and <1s budget.
"""

import json
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HOOK = ROOT / "scripts" / "posttool-rust-gate.py"


def run_hook(payload, root):
    start = time.monotonic()
    proc = subprocess.run(
        ["python3", str(HOOK), "--root", str(root)],
        input=json.dumps(payload),
        capture_output=True,
        text=True,
        timeout=10,
    )
    elapsed = time.monotonic() - start
    return proc.returncode, proc.stderr, elapsed


def make_formatted_rs(root, rel, lines):
    assert lines >= 2
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    body = ["pub fn big() {"] + [f"    let _v{i} = {i};" for i in range(lines - 2)] + ["}"]
    path.write_text("\n".join(body) + "\n", encoding="utf-8")
    return path


class TestNoLineLimit(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.addCleanup(self.tmp.cleanup)

    def payload(self, path):
        return {"tool_name": "Write", "tool_input": {"file_path": str(path)}}

    def test_500_line_formatted_file_passes(self):
        path = make_formatted_rs(self.root, "crates/demo/src/large.rs", 500)
        code, err, _ = run_hook(self.payload(path), self.root)
        self.assertEqual(code, 0, f"500-line formatted file must pass, stderr={err}")
        self.assertEqual(err, "")


class TestScope(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.addCleanup(self.tmp.cleanup)

    def test_non_src_rs_ignored(self):
        big = self.root / "crates" / "demo" / "tests" / "big.rs"
        big.parent.mkdir(parents=True, exist_ok=True)
        big.write_text("fn main( ){let x=1;}\n" * 500, encoding="utf-8")
        code, _, _ = run_hook(
            {"tool_name": "Write", "tool_input": {"file_path": str(big)}}, self.root
        )
        self.assertEqual(code, 0, "tests/*.rs is outside the gate scope")

    def test_non_rs_ignored(self):
        other = self.root / "notes.md"
        other.write_text("x" * 50_000, encoding="utf-8")
        code, _, _ = run_hook(
            {"tool_name": "Write", "tool_input": {"file_path": str(other)}}, self.root
        )
        self.assertEqual(code, 0)

    def test_missing_file_ignored(self):
        code, _, _ = run_hook(
            {"tool_name": "Write", "tool_input": {"file_path": "/nonexistent/a.rs"}},
            self.root,
        )
        self.assertEqual(code, 0)


class TestRustfmt(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.addCleanup(self.tmp.cleanup)

    def test_unformatted_file_rejected(self):
        path = self.root / "crates" / "demo" / "src" / "messy.rs"
        path.parent.mkdir(parents=True)
        path.write_text("fn main( ){let x=1;}\n", encoding="utf-8")
        code, err, _ = run_hook(
            {"tool_name": "Write", "tool_input": {"file_path": str(path)}}, self.root
        )
        self.assertEqual(code, 2, f"rustfmt drift must be rejected, stderr={err}")
        self.assertIn("cargo fmt", err)

    def test_formatted_file_passes(self):
        path = self.root / "crates" / "demo" / "src" / "tidy.rs"
        path.parent.mkdir(parents=True)
        path.write_text("fn main() {\n    let x = 1;\n}\n", encoding="utf-8")
        code, err, _ = run_hook(
            {"tool_name": "Write", "tool_input": {"file_path": str(path)}}, self.root
        )
        self.assertEqual(code, 0, f"tidy file must pass, stderr={err}")


class TestLatency(unittest.TestCase):
    def test_feedback_within_one_second(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = make_formatted_rs(root, "crates/demo/src/ok.rs", 50)
            _, _, elapsed = run_hook(
                {"tool_name": "Write", "tool_input": {"file_path": str(path)}}, root
            )
            self.assertLess(elapsed, 1.0, f"hook took {elapsed:.2f}s, budget is <1s")


if __name__ == "__main__":
    unittest.main()
