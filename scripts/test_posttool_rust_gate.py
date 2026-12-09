#!/usr/bin/env python3
"""Unit tests for scripts/posttool-rust-gate.py contract (T16 · OPT-03).

Covers: 300-line ratchet (registered caps honored), rustfmt --check
enforcement, scope restriction to src/**/*.rs, and <1s execution shape.
"""

import json
import os
import subprocess
import tempfile
import textwrap
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HOOK = ROOT / "scripts" / "posttool-rust-gate.py"

CAPS_TABLE = textwrap.dedent("""\
    // synthetic registry for hook unit tests
    const REGISTERED: &[(&str, usize, &str)] = &[
        ("crates/demo/src/big_registered.rs", 400, "legacy module pending split"),
    ];
""")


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


def make_rs(root, rel, lines, body="fn main() {}"):
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    text = "\n".join([body] * lines) + "\n"
    path.write_text(text, encoding="utf-8")
    return path


class TestLineRatchet(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        (self.root / "tests").mkdir()
        (self.root / "tests" / "crate_file_layout.rs").write_text(CAPS_TABLE, encoding="utf-8")
        self.addCleanup(self.tmp.cleanup)

    def payload(self, rel):
        return {"tool_name": "Write", "tool_input": {"file_path": str(root_rel(self.root, rel))}}

    def test_over_300_lines_rejected(self):
        make_rs(self.root, "crates/demo/src/big.rs", 305)
        code, err, _ = run_hook(self.payload("crates/demo/src/big.rs"), self.root)
        self.assertEqual(code, 2, f"305-line file must be rejected, stderr={err}")
        self.assertIn("300", err)
        self.assertIn("crates/demo/src/big.rs", err)

    def test_within_300_lines_passes(self):
        make_rs(self.root, "crates/demo/src/ok.rs", 120)
        code, err, _ = run_hook(self.payload("crates/demo/src/ok.rs"), self.root)
        self.assertEqual(code, 0, f"120-line file must pass, stderr={err}")

    def test_registered_cap_honored(self):
        make_rs(self.root, "crates/demo/src/big_registered.rs", 380)
        code, err, _ = run_hook(self.payload("crates/demo/src/big_registered.rs"), self.root)
        self.assertEqual(code, 0, f"registered cap 400 must allow 380 lines, stderr={err}")

    def test_registered_cap_exceeded_rejected(self):
        make_rs(self.root, "crates/demo/src/big_registered.rs", 401)
        code, err, _ = run_hook(self.payload("crates/demo/src/big_registered.rs"), self.root)
        self.assertEqual(code, 2)
        self.assertIn("400", err)

    def test_missing_caps_table_falls_back_to_300(self):
        (self.root / "tests" / "crate_file_layout.rs").unlink()
        make_rs(self.root, "crates/demo/src/big.rs", 305)
        code, _, _ = run_hook(self.payload("crates/demo/src/big.rs"), self.root)
        self.assertEqual(code, 2)


class TestScope(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.addCleanup(self.tmp.cleanup)

    def test_non_src_rs_ignored(self):
        big = make_rs(self.root, "crates/demo/tests/big.rs", 500)
        code, _, _ = run_hook(
            {"tool_name": "Write", "tool_input": {"file_path": str(big)}}, self.root)
        self.assertEqual(code, 0, "tests/*.rs is outside the ratchet scope")

    def test_non_rs_ignored(self):
        other = self.root / "notes.md"
        other.write_text("x" * 50_000, encoding="utf-8")
        code, _, _ = run_hook(
            {"tool_name": "Write", "tool_input": {"file_path": str(other)}}, self.root)
        self.assertEqual(code, 0)

    def test_missing_file_ignored(self):
        code, _, _ = run_hook(
            {"tool_name": "Write", "tool_input": {"file_path": "/nonexistent/a.rs"}},
            self.root)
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
            {"tool_name": "Write", "tool_input": {"file_path": str(path)}}, self.root)
        self.assertEqual(code, 2, f"rustfmt drift must be rejected, stderr={err}")
        self.assertIn("cargo fmt", err)

    def test_formatted_file_passes(self):
        path = self.root / "crates" / "demo" / "src" / "tidy.rs"
        path.parent.mkdir(parents=True)
        path.write_text("fn main() {\n    let x = 1;\n}\n", encoding="utf-8")
        code, err, _ = run_hook(
            {"tool_name": "Write", "tool_input": {"file_path": str(path)}}, self.root)
        self.assertEqual(code, 0, f"tidy file must pass, stderr={err}")


class TestLatency(unittest.TestCase):
    def test_feedback_within_one_second(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = make_rs(root, "crates/demo/src/ok.rs", 50)
            _, _, elapsed = run_hook(
                {"tool_name": "Write", "tool_input": {"file_path": str(path)}}, root)
            self.assertLess(elapsed, 1.0, f"hook took {elapsed:.2f}s, budget is <1s")


def root_rel(root, rel):
    return os.path.join(str(root), rel)


if __name__ == "__main__":
    unittest.main()
