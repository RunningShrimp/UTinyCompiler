"""The reference renderer for the files outside the frontend crates (T12).

`split_crates.py` cuts one file in memory and writes what the cut should
produce under a scratch directory, never into the repository. These check
that border, the plan it leaves, and what `check` says of a working tree.
"""

from __future__ import annotations

import contextlib
import json
import shutil
import tempfile
import unittest
from io import StringIO
from pathlib import Path
from unittest import mock

import split_crates as crates
import split_crates_fixes as fixes
import split_engine as engine
import split_files as files
import split_spec as spec
from test_layout_registration import other_crate_sources
from test_split_files import long_fn, small_fn

TOOLS = "crates/sample/src/tools.rs"
PIECES = ["crates/sample/src/tools/run_fn.rs", "crates/sample/src/tools/step_56_fn.rs"]
ROOT = "use crate::core::Span;\n\nmod run_fn;\nmod step_56_fn;\n\npub use run_fn::run;\n"
LIB = "crates/sample/src/lib.rs"
CORE = "crates/sample/src/core.rs"
LIB_PIECES = ["crates/sample/src/run_fn.rs", "crates/sample/src/step_56_fn.rs"]
LIB_ROOT = "mod core;\n\nmod run_fn;\nmod step_56_fn;\n\npub use run_fn::run;\n"


def write(repo: Path, path: str, text: str) -> None:
    target = repo / path
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(text.encode("utf-8"))


def sample_repo(repo: Path, first: str = "run", vis: str = "pub ") -> None:
    """A crate with one module over the limit: ``crates/sample/src/tools.rs``."""
    write(
        repo,
        TOOLS,
        "use crate::core::Span;\n\n" + small_fn(first, vis) + "".join(small_fn(f"step_{number}") for number in range(75)),
    )


def snapshot(root: Path) -> dict[str, bytes]:
    return {path.relative_to(root).as_posix(): path.read_bytes() for path in sorted(root.rglob("*")) if path.is_file()}


def transcribe(repo: Path, dest: Path, into: Path) -> None:
    """What the hand does with a plan: every expected file, over a copy of the repository."""
    shutil.copytree(repo, into)
    for expected in sorted((dest / "expected").rglob("*.rs")):
        target = into / expected.relative_to(dest / "expected")
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(expected.read_bytes())


class Scratch(unittest.TestCase):
    def populate(self) -> None:
        """A crate with one module over the limit: ``crates/sample/src/tools.rs``."""
        sample_repo(self.repo)

    def setUp(self) -> None:
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        base = Path(holder.name)
        self.repo, self.dest, self.base = base / "repo", base / "plan", base
        self.repo.mkdir()
        self.populate()
        self.pristine = snapshot(self.repo)

    def plan(self) -> dict:
        return json.loads((self.dest / crates.PLAN_FILE).read_text(encoding="utf-8"))

    def expected(self, path: str) -> str:
        return (self.dest / "expected" / path).read_text(encoding="utf-8")


class PlanAndCheck(Scratch):
    def test_plan_renders_under_the_destination_and_leaves_the_repository_alone(self) -> None:
        plan = crates.render(self.repo, TOOLS, self.dest)
        self.assertEqual(snapshot(self.repo), self.pristine, "the repository is not touched")
        self.assertEqual(sorted(self.pristine), [TOOLS])
        self.assertEqual(plan["file"], TOOLS)
        self.assertEqual(plan["input"], engine.digest((self.repo / TOOLS).read_text(encoding="utf-8")))
        self.assertEqual(sorted(plan["expected"]), sorted([TOOLS, *PIECES]))
        self.assertEqual(
            plan["expected"],
            {path: engine.digest(self.expected(path)) for path in plan["expected"]},
            "a digest is of the file left under expected/",
        )
        self.assertEqual(self.expected(TOOLS), ROOT)
        self.assertEqual(plan["lines"], {path: self.expected(path).count("\n") for path in plan["expected"]})
        self.assertTrue(all(count <= files.LIMIT for count in plan["lines"].values()), plan["lines"])
        self.assertEqual((plan["over"], plan["exempt"], plan["before"]), ({}, [], []))
        self.assertEqual(sorted(path.name for path in self.dest.iterdir()), ["expected", "plan.json"])

    def test_check_passes_a_faithful_transcription_and_names_everything_else(self) -> None:
        crates.render(self.repo, TOOLS, self.dest)
        # Nothing written yet: the root still holds the old text and no piece exists.
        self.assertEqual(
            crates.compare(self.repo, self.dest),
            ["changed     " + TOOLS, *(f"missing     {path}" for path in PIECES)],
        )
        done = self.base / "done"
        transcribe(self.repo, self.dest, done)
        self.assertEqual(crates.compare(done, self.dest), [])
        piece = done / PIECES[0]
        saved = piece.read_bytes()
        piece.write_bytes(saved + b"// a slip of the hand\n")
        self.assertEqual(crates.compare(done, self.dest), ["changed     " + PIECES[0]])
        piece.unlink()
        self.assertEqual(crates.compare(done, self.dest), ["missing     " + PIECES[0]])
        piece.write_bytes(saved)
        stray = done / "crates/sample/src/tools/stray.rs"
        stray.write_bytes(b"fn stray() {}\n")
        self.assertEqual(crates.compare(done, self.dest), ["unexpected  crates/sample/src/tools/stray.rs"])

    def test_a_piece_over_the_limit_is_what_the_plan_says_to_register(self) -> None:
        write(self.repo, TOOLS, long_fn("alone", 320) + small_fn("after"))
        plan = crates.render(self.repo, TOOLS, self.dest)
        piece = "crates/sample/src/tools/alone_fn.rs"
        self.assertEqual(plan["over"], {piece: 320})
        self.assertEqual(plan["exempt"], [f"{piece}: 320 lines, all its function body"])

    def test_the_table_of_compiler_driven_fixes_reaches_the_cut(self) -> None:
        sample_repo(self.repo, first="helper", vis="")
        crates.render(self.repo, TOOLS, self.dest)
        self.assertEqual(self.expected(TOOLS), "use crate::core::Span;\n\nmod helper_fn;\nmod step_56_fn;\n")
        with mock.patch.dict(fixes.FIXES, {TOOLS: spec.Fix(uses={"helper"})}):
            other = self.base / "other"
            plan = crates.render(self.repo, TOOLS, other)
            root = (other / "expected" / TOOLS).read_text(encoding="utf-8")
        self.assertEqual(root, "use crate::core::Span;\n\nmod helper_fn;\nmod step_56_fn;\n\nuse helper_fn::helper;\n")
        self.assertEqual(plan["expected"][TOOLS], engine.digest(root))

    def test_an_import_for_the_tests_only_comes_through_rustfmt_with_its_gate(self) -> None:
        tests = (
            "#[cfg(test)]\n"
            "mod tests {\n"
            "    use super::*;\n"
            "\n"
            "    #[test]\n"
            "    fn helper_is_one() {\n"
            "        assert_eq!(helper(), 1);\n"
            "    }\n"
            "}\n"
        )
        write(
            self.repo,
            TOOLS,
            "use crate::core::Span;\n\n"
            + small_fn("run", "pub ")
            + small_fn("helper")
            + "".join(small_fn(f"step_{number}") for number in range(75))
            + tests,
        )
        with mock.patch.dict(fixes.FIXES, {TOOLS: spec.Fix(test_uses={"helper"})}):
            plan = crates.render(self.repo, TOOLS, self.dest)
        # rustfmt sorts the two imports of the piece by name; the gate stays on its own.
        self.assertEqual(
            self.expected(TOOLS),
            "use crate::core::Span;\n\nmod run_fn;\nmod step_55_fn;\n\n#[cfg(test)]\nuse run_fn::helper;\npub use run_fn::run;\n\n"
            + tests,
        )
        self.assertEqual((plan["over"], plan["exempt"]), ({}, []))

    def test_what_the_table_keeps_in_the_module_file_is_what_the_plan_says_to_register(self) -> None:
        enum = "pub enum Op {\n" + "".join(f"    Variant{number},\n" for number in range(320)) + "}\n\n"
        write(
            self.repo,
            TOOLS,
            "use crate::core::Span;\n\n" + enum + small_fn("run", "pub ") + "".join(small_fn(f"step_{number}") for number in range(75)),
        )
        with mock.patch.dict(fixes.FIXES, {TOOLS: spec.Fix(stays={"Op"})}):
            plan = crates.render(self.repo, TOOLS, self.dest)
        self.assertEqual(sorted(plan["expected"]), sorted([TOOLS, *PIECES]))
        self.assertEqual(self.expected(TOOLS), ROOT + "\n" + enum.rstrip("\n") + "\n")
        self.assertEqual(plan["over"], {TOOLS: 329})
        self.assertEqual(plan["exempt"], [f"{TOOLS}: over the limit; it keeps `Op` (322 lines)"])

    def test_what_the_table_calls_a_piece_is_the_file_the_plan_names(self) -> None:
        with mock.patch.dict(fixes.FIXES, {TOOLS: spec.Fix(names={"step_56_fn": "tail"})}):
            plan = crates.render(self.repo, TOOLS, self.dest)
        # The key is the name the cut gives the piece, the value the name it gets: its file, its
        # declaration and what the module file imports from it.
        self.assertEqual(sorted(plan["expected"]), sorted([TOOLS, PIECES[0], "crates/sample/src/tools/tail.rs"]))
        self.assertEqual(self.expected(TOOLS), ROOT.replace("step_56_fn", "tail"))


class CrateRoot(Scratch):
    """A crate root keeps its name and goes on declaring the files it declared;
    rustfmt follows every declaration of the file it formats."""

    def populate(self) -> None:
        write(self.repo, CORE, "pub struct Core;\n")
        write(
            self.repo,
            LIB,
            "mod core;\n\n" + small_fn("run", "pub ") + "".join(small_fn(f"step_{number}") for number in range(75)),
        )

    def test_the_crate_reaches_rustfmt_and_only_the_cut_reaches_the_plan(self) -> None:
        plan = crates.render(self.repo, LIB, self.dest)
        self.assertEqual(snapshot(self.repo), self.pristine, "the repository is not touched")
        self.assertEqual(sorted(plan["expected"]), sorted([LIB, *LIB_PIECES]), "a file that stays is no part of the cut")
        self.assertEqual(self.expected(LIB), LIB_ROOT, "the declaration of the file that stays is kept")
        left = sorted(path.relative_to(self.dest).as_posix() for path in self.dest.rglob("*") if path.is_file())
        self.assertEqual(left, sorted([crates.PLAN_FILE, *(f"{crates.EXPECTED_DIR}/{target}" for target in (LIB, *LIB_PIECES))]))


class Refusals(Scratch):
    def test_only_a_source_file_outside_the_frontend_crates_is_cut(self) -> None:
        self.assertEqual(crates.checked_path(self.repo, TOOLS), TOOLS)
        write(self.repo, "crates/utiny-frontend-c/src/lib.rs", "pub fn f() {}\n")
        for path, message in (
            ("crates/utiny-frontend-c/src/lib.rs", "is a frontend crate"),
            ("tests/x.rs", "only a file under `crates/<crate>/src/`"),
            ("src/lib.rs", "only a file under `crates/<crate>/src/`"),
            ("crates/sample/src/tools.rs.bak", "a relative path to a `.rs` file"),
            ("../crates/sample/src/tools.rs", "a relative path to a `.rs` file"),
            ("crates/sample/src/missing.rs", "no such file"),
        ):
            with self.assertRaisesRegex(spec.SplitError, message):
                crates.checked_path(self.repo, path)

    def test_nothing_is_written_into_the_repository_or_over_an_older_plan(self) -> None:
        with self.assertRaisesRegex(spec.SplitError, "inside the repository"):
            crates.render(self.repo, TOOLS, self.repo / "plan")
        with self.assertRaisesRegex(spec.SplitError, "no such file"):
            crates.render(self.repo, "crates/sample/src/missing.rs", self.dest)
        self.assertFalse(self.dest.exists(), "a refused plan leaves nothing behind")
        self.dest.mkdir()
        (self.dest / "leftover").write_bytes(b"")
        with self.assertRaisesRegex(spec.SplitError, "not empty"):
            crates.render(self.repo, TOOLS, self.dest)
        self.assertEqual(snapshot(self.repo), self.pristine)

    def test_the_command_line_writes_only_below_the_scratch_root(self) -> None:
        root, elsewhere = self.base / "scratch", self.base / "elsewhere"
        plan = ["plan", "--file", TOOLS, "--repo", str(self.repo)]
        said = StringIO()
        with contextlib.redirect_stdout(said), contextlib.redirect_stderr(StringIO()):
            self.assertEqual(crates._main([*plan, "--dest", str(elsewhere)], scratch_root=root), 2)
            self.assertEqual(crates._main([*plan, "--dest", str(self.repo / "plan")], scratch_root=root), 2)
            self.assertEqual(crates._main(["check", *plan[1:], "--dest", str(root / "nothing")], scratch_root=root), 2)
            self.assertEqual(said.getvalue(), "", "a refusal prints nothing on stdout")
            self.assertEqual(crates._main(plan, scratch_root=root), 0)
            planned = root / crates.key_of(TOOLS)
            self.assertEqual(sorted(path.name for path in planned.iterdir()), ["expected", "plan.json"])
            self.assertEqual(crates._main(["check", *plan[1:]], scratch_root=root), 1, "nothing is transcribed yet")
            transcribe(self.repo, planned, self.base / "done")
            check = ["check", "--file", TOOLS, "--repo", str(self.base / "done"), "--dest", str(planned)]
            self.assertEqual(crates._main(check, scratch_root=root), 0)
        said_lines = said.getvalue().splitlines()
        self.assertIn("changed     " + TOOLS, said_lines, "check names what is not transcribed yet")
        self.assertLess(
            said_lines.index("changed     " + TOOLS),
            said_lines.index("no difference"),
            "and the faithful copy passes",
        )
        self.assertFalse(elsewhere.exists())
        self.assertEqual(snapshot(self.repo), self.pristine, "the command line wrote nothing into the repository")


class Fixes(unittest.TestCase):
    def test_the_table_names_source_files_outside_the_frontend_crates(self) -> None:
        sources = other_crate_sources()
        repo = Path(__file__).resolve().parents[2]
        for path in fixes.FIXES:
            self.assertIn(path, sources, "a stale entry")
            self.assertEqual(crates.checked_path(repo, path), path)


if __name__ == "__main__":
    unittest.main()
