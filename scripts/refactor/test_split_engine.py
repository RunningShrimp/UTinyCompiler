"""The pure parts of the split engine: paths, operations, diffs and step selection."""

from __future__ import annotations

import contextlib
import io
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import split_engine as engine
import split_spec as spec

FRONT = "crates/utiny-frontends/src/"


class Paths(unittest.TestCase):
    def test_the_managed_files(self) -> None:
        for path in (
            "Cargo.toml",
            "Cargo.lock",
            *spec.DRIVER_FILES,
            FRONT + "lib.rs",
            "crates/utiny-stdlib/Cargo.toml",
            "crates/utiny-frontend-rust/src/lib.rs",
        ):
            self.assertTrue(engine.is_managed(path), path)
        for path in ("tests/frontend_crate_layout.rs", "crates/utiny-driver/src/lib.rs", "crates/utiny-frontends", "src/lib.rs"):
            self.assertFalse(engine.is_managed(path), path)

    def test_paths_that_could_escape_are_refused(self) -> None:
        for path in ("../x.rs", "/etc/passwd", "a/./b", "a//b", ".hidden/x.rs", "crates/.mimosa/x", "a/../b", ""):
            with self.assertRaises(engine.SplitError, msg=path):
                engine.is_managed(path)


class Operations(unittest.TestCase):
    TREE = {"Cargo.toml": "a\n", FRONT + "a.rs": "x\n"}

    def test_operations_that_change_nothing_are_dropped(self) -> None:
        ops = engine.validate_ops({"Cargo.toml": "a\n", FRONT + "a.rs": "y\n", "crates/utiny-stdlib/src/lib.rs": "z\n"}, self.TREE, "A1")
        self.assertEqual(ops, {FRONT + "a.rs": "y\n", "crates/utiny-stdlib/src/lib.rs": "z\n"})

    def test_unsafe_operations_are_refused(self) -> None:
        for ops in (
            {"tests/x.rs": "z\n"},  # not managed
            {FRONT + "b.rs": None},  # deleting what does not exist
            {FRONT + "a.rs": "y"},  # no final newline
            {FRONT + "../driver.rs": "y\n"},  # escapes the crate
        ):
            with self.assertRaises(engine.SplitError, msg=ops):
                engine.validate_ops(ops, self.TREE, "A1")

    def test_apply_ops(self) -> None:
        after = engine.apply_ops(self.TREE, {FRONT + "a.rs": None, "crates/utiny-stdlib/src/lib.rs": "z\n"})
        self.assertEqual(after, {"Cargo.toml": "a\n", "crates/utiny-stdlib/src/lib.rs": "z\n"})
        self.assertEqual(self.TREE, {"Cargo.toml": "a\n", FRONT + "a.rs": "x\n"})


class Writing(unittest.TestCase):
    def test_deletions_first_then_writes_then_pruning(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / FRONT / "go1").mkdir(parents=True)
            (root / FRONT / "go1/body.rs").write_text("a\n")
            (root / FRONT / "c0").mkdir()
            (root / FRONT / "c0.rs").write_text("c\n")
            ops = {FRONT + "go1/body.rs": None, FRONT + "c0.rs": None, "crates/utiny-stdlib/src/lib.rs": "//! new\n"}
            self.assertEqual(
                engine.write_ops(root, ops),
                ["crates/utiny-frontends/src", "crates/utiny-frontends/src/c0", "crates/utiny-frontends/src/go1"],
            )
            self.assertEqual(sorted(p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file()), ["crates/utiny-stdlib/src/lib.rs"])
            # The managed directory itself stays, empty or not; what it held is gone.
            self.assertTrue((root / "crates/utiny-frontends").is_dir())
            self.assertEqual(list((root / "crates/utiny-frontends").iterdir()), [])
            self.assertTrue((root / "crates/utiny-stdlib/src").is_dir())
            self.assertEqual(engine.read_tree(root), {"crates/utiny-stdlib/src/lib.rs": "//! new\n"})

    def test_a_file_can_give_way_to_a_directory_of_the_same_name(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / FRONT).mkdir(parents=True)
            (root / FRONT / "c0.rs").write_text("old\n")
            ops = {FRONT + "c0.rs": None, FRONT + "c0/mod.rs": "new\n"}
            engine.write_ops(root, ops)
            self.assertEqual(engine.read_tree(root), {FRONT + "c0/mod.rs": "new\n"})

    def test_writing_outside_the_managed_set_is_refused(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "tests").mkdir()
            with self.assertRaises(engine.SplitError):
                engine.write_ops(root, {"tests/x.rs": "z\n"})
            self.assertEqual(list((root / "tests").iterdir()), [])


class Diffs(unittest.TestCase):
    def test_frequent_lines_do_not_hide_a_small_change(self) -> None:
        before = ["    }\n"] * 400
        after = before[:200] + ["        changed();\n"] + before[201:]
        diff = "".join(engine.unified(before, after))
        changed = sorted(line for line in diff.splitlines() if line.startswith(("+", "-")))
        self.assertEqual(changed, sorted(["-    }", "+        changed();"]))

    def test_file_diff_names_and_counts(self) -> None:
        diff, added, removed = engine.file_diff("a.rs", None, "a.rs", "x\n")
        self.assertEqual((diff, added, removed), ("--- /dev/null\n+++ a.rs\n@@ -0,0 +1,1 @@\n+x\n", 1, 0))
        self.assertEqual(engine.file_diff("a.rs", "x\n", "a.rs", None)[1:], (0, 1))
        self.assertEqual(engine.file_diff("a.rs", "x\n", "b.rs", "x\n"), ("--- a.rs\n+++ b.rs\n", 0, 0))

    def test_move_pairs(self) -> None:
        ops = {"old/a.rs": None, "new/a.rs": "x\n", "old/b.rs": None, "old/c.rs": None}
        moves = ["old/a.rs -> new/a.rs", "old/b.rs -> new/missing.rs", "old/c.rs: item -> new/c.rs"]
        self.assertEqual(engine.move_pairs(ops, moves), [("old/a.rs", "new/a.rs")])


class Selection(unittest.TestCase):
    STEPS = [
        {"name": "A1", "crates": ["crates/utiny-frontend-spi", "crates/utiny-frontends"]},
        {"name": "A2", "crates": ["crates/utiny-stdlib", "crates/utiny-frontends"]},
    ]

    def test_by_step_and_by_crate(self) -> None:
        self.assertEqual(engine.select_steps(self.STEPS, None, None), self.STEPS)
        self.assertEqual(engine.select_steps(self.STEPS, "A1", None), self.STEPS[:1])
        self.assertEqual(engine.select_steps(self.STEPS, None, "utiny-stdlib"), self.STEPS[1:])
        self.assertEqual(engine.select_steps(self.STEPS, None, "crates/utiny-frontends"), self.STEPS)
        for to, crate in (("A1", "utiny-stdlib"), ("A9", None), (None, "crates/utiny-driver"), (None, "nope")):
            with self.assertRaises(engine.SplitError, msg=(to, crate)):
                engine.select_steps(self.STEPS, to, crate)


class GitEnvironment(unittest.TestCase):
    """`engine.git` acts on the repository it names, whatever the environment says about repositories."""

    @staticmethod
    def two_repositories(tmp: str) -> tuple[Path, Path]:
        """A scratch repository and, beside it, one that stands for the repository that runs the suite."""
        other = Path(tmp) / "other"
        scratch = Path(tmp) / "scratch"
        for repo in (other, scratch):
            repo.mkdir()
            engine.git(repo, "init", "-q", "-b", engine.BRANCH)
        return other, scratch

    @staticmethod
    def commit_in(scratch: Path) -> None:
        engine.git(scratch, "-c", "user.name=test", "-c", "user.email=test@example.invalid", "commit", "--allow-empty", "-q", "-m", "base")

    def test_an_inherited_git_dir_does_not_take_the_commit_of_the_scratch_repository(self) -> None:
        # The suite ran once with GIT_DIR set to a real repository (2026-12-06): this commit landed on its branch.
        with tempfile.TemporaryDirectory() as tmp:
            other, scratch = self.two_repositories(tmp)
            with mock.patch.dict(os.environ, {"GIT_DIR": str(other / ".git")}):
                self.commit_in(scratch)
            self.assertEqual(engine.git(other, "rev-list", "--all", "--count").split(), [b"0"])
            self.assertEqual(engine.git(scratch, "log", "-1", "--format=%s").strip(), b"base")

    def test_an_inherited_index_file_is_left_alone(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            other, scratch = self.two_repositories(tmp)
            index = other / ".git" / "index"
            with mock.patch.dict(os.environ, {"GIT_INDEX_FILE": str(index)}):
                self.commit_in(scratch)
            self.assertFalse(index.exists(), "the commit of the scratch repository wrote this index")
            self.assertEqual(engine.git(scratch, "log", "-1", "--format=%s").strip(), b"base")

    def test_an_inherited_work_tree_does_not_move_the_scratch_repository(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            _, scratch = self.two_repositories(tmp)
            with mock.patch.dict(os.environ, {"GIT_WORK_TREE": str(Path(tmp) / "elsewhere")}):
                top = engine.git(scratch, "rev-parse", "--show-toplevel").decode().strip()
            self.assertEqual(top, os.path.realpath(scratch))


class WorkingTree(unittest.TestCase):
    """A plan of two steps over `Cargo.toml` and `a.rs`, with a file the first step writes and the
    second one deletes."""

    BASE = {"Cargo.toml": "1", "a.rs": "3"}
    FIRST = {"Cargo.lock": "9", "Cargo.toml": "2", "a.rs": "4", "new.rs": "7"}
    SECOND = {"Cargo.toml": "8", "new.rs": None}

    @classmethod
    def setUpClass(cls) -> None:
        tree = dict(cls.BASE)
        steps = []
        for name, ops in (("A1", cls.FIRST), ("A2", cls.SECOND)):
            tree = engine.apply_ops(tree, ops)
            steps.append(
                {
                    "name": name,
                    "title": name,
                    "commit": f"{name}: done",
                    "crates": [],
                    "ops": {path: None if text is None else engine.digest(text) for path, text in ops.items()},
                    "tree": engine.hash_tree(tree),
                }
            )
        cls.plan = engine.Plan(Path("."), {"baseline": "f7f798b", "base": engine.hash_tree(cls.BASE), "steps": steps})

    def test_check_diffs(self) -> None:
        self.assertEqual(
            engine.check_diffs({"a": "1", "b": "2", "d": "4"}, {"a": "1", "c": "3", "d": "5"}),
            ["missing     b", "unexpected  c", "changed     d"],
        )
        self.assertEqual(engine.check_diffs({"a": "1"}, {"a": "1"}), [])

    def test_a_step_stays_applied_once_a_later_one_moved_its_files_on(self) -> None:
        # `Cargo.toml` is no longer what A1 wrote and `new.rs` is gone: both are A2's doing.
        after = engine.hash_tree({"Cargo.toml": "8", "a.rs": "4"})
        self.assertEqual(engine.step_state(self.plan, 0, after), ("applied", []))
        self.assertEqual(engine.step_state(self.plan, 1, after), ("applied", []))

    def test_the_state_before_a_step_and_an_interrupted_one(self) -> None:
        # Cargo.lock is cargo's to write, so it is never an operation of a step.
        self.assertEqual(engine.step_state(self.plan, 0, engine.hash_tree(self.BASE)), ("pending", ["Cargo.toml", "a.rs", "new.rs"]))
        first = engine.hash_tree({"Cargo.toml": "2", "a.rs": "4", "new.rs": "7"})
        self.assertEqual(engine.step_state(self.plan, 1, first), ("pending", ["Cargo.toml", "new.rs"]))
        # Interrupted after the first file of the step was written.
        partial = engine.hash_tree({"Cargo.toml": "8", "a.rs": "4", "new.rs": "7"})
        self.assertEqual(engine.step_state(self.plan, 1, partial), ("partial", ["new.rs"]))

    def test_a_file_in_no_state_of_the_plan_is_a_conflict(self) -> None:
        self.assertEqual(engine.step_state(self.plan, 0, engine.hash_tree({"Cargo.toml": "7", "a.rs": "3"})), ("conflict", ["Cargo.toml"]))

    def test_apply_leaves_an_applied_step_alone_and_writes_the_next(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp) / "repo"
            repo.mkdir()
            engine.git(repo, "init", "-q", "-b", engine.BRANCH)
            engine.git(repo, "-c", "user.name=test", "-c", "user.email=test@example.invalid", "commit", "--allow-empty", "-q", "-m", "base")
            engine.write_ops(repo, {"Cargo.toml": "1\n", "crates/utiny-frontends/src/lib.rs": "old\n"})
            base = engine.hash_tree(engine.read_tree(repo))
            directory = Path(tmp) / "plan"
            tree = dict(base)
            steps = []
            for name, ops in (("A1", {"Cargo.toml": "2\n", "crates/utiny-stdlib/src/lib.rs": "new\n"}), ("A2", {"Cargo.toml": "3\n"})):
                engine.write_ops(directory / name, ops)
                tree = engine.apply_ops(tree, engine.hash_tree(ops))
                steps.append({"name": name, "title": name, "commit": name, "crates": [], "ops": engine.hash_tree(ops), "tree": dict(tree)})
            plan = engine.Plan(directory, {"baseline": "f7f798b", "branch": engine.BRANCH, "base": base, "steps": steps})
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(engine.apply_steps(repo, plan, steps[:1], True), ["A1"])
                # A1 is committed by now; a step-by-step run has to leave it alone and go on with A2.
                self.assertEqual(engine.apply_steps(repo, plan, steps, True), ["A2"])
                self.assertEqual(engine.apply_steps(repo, plan, steps, True), [])
            self.assertEqual(
                engine.read_tree(repo),
                {"Cargo.toml": "3\n", "crates/utiny-frontends/src/lib.rs": "old\n", "crates/utiny-stdlib/src/lib.rs": "new\n"},
            )
            engine.write_ops(repo, {"Cargo.toml": "edited\n"})
            with contextlib.redirect_stdout(io.StringIO()), self.assertRaises(engine.SplitError) as caught:
                engine.apply_steps(repo, plan, steps, True)
            self.assertRegex(str(caught.exception), r"step A1 refuses to start: .*Cargo\.toml")


if __name__ == "__main__":
    unittest.main()
