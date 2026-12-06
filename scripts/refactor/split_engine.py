"""Rendering, checking and applying the frontend split (`ADR-019`).

The split has two phases, each a step list. Phase A (``split_spec.STEPS``)
moves the files into nine crates; phase B (``split_files.STEPS``) cuts the
files of those crates to 300 lines. Every step is a pure function of the files
it gets, so a plan is rendered from a baseline commit rather than from the
working tree: ``plan`` exports the baseline, renders the steps one after
another, formats what each step wrote with rustfmt, lets cargo regenerate
``Cargo.lock`` and records the SHA-256 of every managed file. ``apply`` writes
a file only when its current content is exactly what the plan expects it to
be, ``check`` compares the working tree with the plan and exits non-zero on
any difference. ``plan`` writes outside the repository only.

A plan rendered ``--from-dir`` starts from a directory instead of a commit; it
is for developing the rules and can be checked against that directory only,
never applied.

Managed files are the workspace manifest, ``Cargo.lock``, the two driver files
that import the graph helpers, ``utiny-frontends`` and the nine crates it is
split into. Nothing else is ever written.
"""

from __future__ import annotations

import difflib
import hashlib
import io
import json
import os
import shutil
import subprocess
import tarfile
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path, PurePosixPath

import split_files as files
import split_spec as spec

SCRIPTS = (
    "rust_lex.py",
    "split_spec.py",
    "split_fixes.py",
    "split_files.py",
    "split_engine.py",
    "split_frontends.py",
)
MANAGED_FILES = (spec.ROOT_MANIFEST, "Cargo.lock", *spec.DRIVER_FILES)
MANAGED_DIRS = (spec.FRONTENDS, *spec.NEW_CRATES)
# IC-5: cargo is the only writer of the lockfile. `apply` leaves it to the next
# cargo command; `check` still compares it with the plan.
CARGO_OWNED = ("Cargo.lock",)
LOCK_COMMAND = "cargo metadata --offline --format-version 1"
MARKER = ".utiny-split-plan"
PLAN_FILE = "plan.json"
SUMMARY_FILE = "SUMMARY.md"
DEFAULT_PLAN_DIR = "/tmp/utiny-split-plan"
# Where `plan` writes when `--out` is not given, per phase.
DEFAULT_PLAN_DIRS = {"a": DEFAULT_PLAN_DIR, "b": f"{DEFAULT_PLAN_DIR}-b"}
DEFAULT_TARGET_DIR = "/tmp/utiny-split-target"
DEFAULT_BASELINE = "f7f798b"
BRANCH = "refactor/split-utiny-frontends"
# A command with `-C <repository>` names its repository. These three, when they
# come with the environment, point it at another repository, work tree or index
# instead (2026-12-06: run with GIT_DIR set, the scratch commit of a test landed
# on the branch of the repository that ran the suite), so `git` passes none on.
LOCATION_VARIABLES = ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE")
PLAN_VERSION = 2
PHASES = {"a": spec.STEPS, "b": files.STEPS}

SplitError = spec.SplitError


# ---------------------------------------------------------------------------
# Hashes and paths
# ---------------------------------------------------------------------------


def digest(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def hash_tree(tree: Mapping[str, str]) -> dict[str, str]:
    return {path: digest(text) for path, text in sorted(tree.items())}


def _plain(path: str) -> None:
    """Refuse everything but a relative path inside the repository."""
    pure = PurePosixPath(path)
    if pure.is_absolute() or not pure.parts or ".." in pure.parts or path != pure.as_posix():
        raise SplitError(f"not a plain repository path: {path!r}")
    if any(part.startswith(".") for part in pure.parts[:-1]):
        raise SplitError(f"path through a hidden directory: {path!r}")


def is_managed(path: str) -> bool:
    _plain(path)
    return path in MANAGED_FILES or any(path.startswith(f"{name}/") for name in MANAGED_DIRS)


def _inside(directory: Path, path: Path) -> bool:
    directory = directory.resolve()
    resolved = path.resolve()
    return resolved == directory or directory in resolved.parents


# ---------------------------------------------------------------------------
# Reading trees
# ---------------------------------------------------------------------------


def read_tree(root: Path) -> dict[str, str]:
    """Text of the managed files under ``root`` (a working tree or an export)."""
    names = list(MANAGED_FILES)
    for name in MANAGED_DIRS:
        directory = root / name
        if directory.is_symlink():
            raise SplitError(f"{name} is a symlink; the split handles plain files only")
        if directory.is_dir():
            found = sorted(p for p in directory.rglob("*") if not p.is_dir())
            names.extend(
                p.relative_to(root).as_posix()
                for p in found
                if not any(part.startswith(".") for part in p.relative_to(root).parts)
            )
        elif directory.exists():
            raise SplitError(f"{name} is not a directory")
    tree: dict[str, str] = {}
    for name in names:
        file = root / name
        if file.is_symlink():
            raise SplitError(f"{name} is a symlink; the split handles plain files only")
        if file.is_file():
            tree[name] = file.read_bytes().decode("utf-8")
    return tree


def git(repo: Path, *args: str) -> bytes:
    environment = {name: value for name, value in os.environ.items() if name not in LOCATION_VARIABLES}
    result = subprocess.run(["git", "-C", str(repo), *args], check=False, capture_output=True, env=environment)
    if result.returncode != 0:
        raise SplitError(f"git {' '.join(args)} failed:\n{result.stderr.decode(errors='replace')}")
    return result.stdout


def commit_of(repo: Path, revision: str) -> str:
    return git(repo, "rev-parse", "--verify", f"{revision}^{{commit}}").decode().strip()


def tree_at(repo: Path, commit: str) -> dict[str, str]:
    """The managed files as they are in ``commit``."""
    listed = git(repo, "ls-tree", "-r", "--name-only", commit, "--", *MANAGED_DIRS, *MANAGED_FILES)
    names = [name for name in listed.decode("utf-8").splitlines() if name]
    if not names:
        return {}
    archive = tarfile.open(fileobj=io.BytesIO(git(repo, "archive", commit, "--", *names)))
    tree: dict[str, str] = {}
    for member in archive.getmembers():
        if member.isfile():
            stream = archive.extractfile(member)
            assert stream is not None
            tree[member.name] = stream.read().decode("utf-8")
    missing = set(names) - set(tree)
    if missing:
        raise SplitError(f"git archive left out {sorted(missing)}")
    return tree


def export_commit(repo: Path, commit: str, dest: Path) -> None:
    """Unpack the whole tree of ``commit`` into the new directory ``dest``."""
    archive = tarfile.open(fileobj=io.BytesIO(git(repo, "archive", commit)))
    archive.extractall(dest, filter="data")


def script_hashes(repo: Path) -> dict[str, str]:
    return {name: digest((repo / "scripts" / "refactor" / name).read_text(encoding="utf-8")) for name in SCRIPTS}


# ---------------------------------------------------------------------------
# Rendering
# ---------------------------------------------------------------------------


def validate_ops(ops: Mapping[str, str | None], tree: Mapping[str, str], step: str) -> dict[str, str | None]:
    """The operations that change something, checked and in path order."""
    changed: dict[str, str | None] = {}
    for path, text in ops.items():
        if not is_managed(path):
            raise SplitError(f"step {step}: {path} is not a managed file")
        if text is not None and not text.endswith("\n"):
            raise SplitError(f"step {step}: {path} would be written without a final newline")
        if text is None and path not in tree:
            raise SplitError(f"step {step}: {path} cannot be deleted, it does not exist")
        if text == tree.get(path):
            continue
        changed[path] = text
    return dict(sorted(changed.items()))


def apply_ops(tree: Mapping[str, str], ops: Mapping[str, str | None]) -> dict[str, str]:
    after = dict(tree)
    for path, text in ops.items():
        if text is None:
            del after[path]
        else:
            after[path] = text
    return after


@dataclass
class Rendered:
    step: spec.Step
    ops: dict[str, str | None]
    notes: spec.Notes
    tree: dict[str, str]


def render_steps(base: Mapping[str, str], steps: Sequence[spec.Step] | None = None) -> list[Rendered]:
    """Render every step in memory, each one from the unformatted output of the
    one before (``build_plan`` formats in between; this is for tests)."""
    tree = dict(base)
    rendered: list[Rendered] = []
    for step in spec.STEPS if steps is None else steps:
        notes = spec.Notes()
        ops = validate_ops(step.render(dict(tree), notes), tree, step.name)
        tree = apply_ops(tree, ops)
        rendered.append(Rendered(step, ops, notes, dict(tree)))
    return rendered


def prune_dirs(directory: Path) -> list[str]:
    """Remove the empty directories inside the managed directories."""
    removed: list[str] = []
    for name in MANAGED_DIRS:
        root = directory / name
        if not root.is_dir():
            continue
        # One pass is not enough: a directory only becomes empty once its own
        # empty subdirectories are gone, so repeat until none is left.
        while empty := [
            Path(dirpath)
            for dirpath, subdirs, files in os.walk(root, topdown=False)
            if Path(dirpath) != root and not subdirs and not files
        ]:
            for here in empty:
                here.rmdir()
                removed.append(here.relative_to(directory).as_posix())
    return sorted(removed)


def write_ops(directory: Path, ops: Mapping[str, str | None]) -> list[str]:
    """Apply ``ops`` to the tree under ``directory``: deletions first, so that
    ``foo.rs`` can give way to ``foo/``. Returns the pruned directories."""
    for path in ops:
        if not is_managed(path) or not _inside(directory, directory / path):
            raise SplitError(f"refusing to write {path!r}")
    for path, text in sorted(ops.items()):
        if text is None:
            (directory / path).unlink()
    for path, text in sorted(ops.items()):
        if text is not None:
            target = directory / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(text.encode("utf-8"))
    return prune_dirs(directory)


def rustfmt(directory: Path, paths: Sequence[str]) -> dict[str, str]:
    """Format the ``.rs`` files in ``paths`` in place and return their text.

    rustfmt follows ``mod`` declarations, so a file this step did not write may
    be visited as well: it has to come back byte for byte, otherwise rustfmt
    disagrees with the way the baseline was formatted.
    """
    files = [path for path in paths if path.endswith(".rs")]
    if not files:
        return {}
    before = read_tree(directory)
    result = subprocess.run(
        ["rustfmt", "--edition", "2024", *files], cwd=directory, check=False, capture_output=True, text=True
    )
    if result.returncode != 0:
        raise SplitError(f"rustfmt failed on {files}:\n{result.stderr}")
    after = read_tree(directory)
    written = set(files)
    for path in sorted(set(before) | set(after)):
        if path not in written and before.get(path) != after.get(path):
            raise SplitError(f"rustfmt changed {path}, which this step did not write")
    return {path: after[path] for path in files}


def regenerate_lock(directory: Path, target_dir: Path) -> str:
    """``Cargo.lock`` of the workspace under ``directory``, written by cargo."""
    env = dict(os.environ, CARGO_TARGET_DIR=str(target_dir))
    result = subprocess.run(
        ["cargo", "metadata", "--offline", "--format-version", "1"],
        cwd=directory,
        env=env,
        check=False,
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        raise SplitError(f"{LOCK_COMMAND} failed in {directory}:\n{result.stderr}")
    return (directory / "Cargo.lock").read_text(encoding="utf-8")


# ---------------------------------------------------------------------------
# The plan
# ---------------------------------------------------------------------------


def unified(before: Sequence[str], after: Sequence[str], context: int = 3) -> list[str]:
    """Hunks of a unified diff. difflib's own differs from a plain diff on large
    files: it drops the frequent lines from the matching, which turns a moved
    file into one big replacement."""
    lines: list[str] = []
    matcher = difflib.SequenceMatcher(None, before, after, autojunk=False)
    for group in matcher.get_grouped_opcodes(context):
        first, last = group[0], group[-1]

        def start(index: int, length: int) -> int:
            # Like diff: an empty range starts at 0, or at the line before it.
            return index if length == 0 else index + 1

        old_count, new_count = last[2] - first[1], last[4] - first[3]
        lines.append(f"@@ -{start(first[1], old_count)},{old_count} +{start(first[3], new_count)},{new_count} @@\n")
        for tag, a1, a2, b1, b2 in group:
            if tag == "equal":
                lines.extend(f" {line}" for line in before[a1:a2])
                continue
            if tag != "insert":
                lines.extend(f"-{line}" for line in before[a1:a2])
            if tag != "delete":
                lines.extend(f"+{line}" for line in after[b1:b2])
    return lines


def file_diff(old_path: str, before: str | None, new_path: str, after: str | None) -> tuple[str, int, int]:
    """Unified diff plus the number of added and removed lines."""
    lines = [
        f"--- {old_path if before is not None else '/dev/null'}\n",
        f"+++ {new_path if after is not None else '/dev/null'}\n",
        *unified((before or "").splitlines(keepends=True), (after or "").splitlines(keepends=True)),
    ]
    added = sum(1 for line in lines[2:] if line.startswith("+"))
    removed = sum(1 for line in lines[2:] if line.startswith("-"))
    return "".join(lines), added, removed


def move_pairs(ops: Mapping[str, str | None], moves: Sequence[str]) -> list[tuple[str, str]]:
    """``old -> new`` pairs of ``moves`` in which a deleted file becomes a written one."""
    pairs = []
    for entry in moves:
        if " -> " not in entry:
            continue
        old, new = (part.strip() for part in entry.split(" -> ", 1))
        if ops.get(old, "") is None and ops.get(new) is not None:
            pairs.append((old, new))
    return pairs


def _tool_version(command: Sequence[str]) -> str:
    result = subprocess.run([*command], check=False, capture_output=True, text=True)
    return (result.stdout or result.stderr).strip()


def build_plan(
    repo: Path,
    out: Path,
    baseline: str = DEFAULT_BASELINE,
    overlays: Sequence[str] = (),
    target_dir: Path = Path(DEFAULT_TARGET_DIR),
    replace: bool = False,
    phase: str = "a",
    from_dir: Path | None = None,
) -> dict:
    """Render every step of ``phase`` into the new directory ``out``.

    The plan directory holds the exported baseline (``base/``), one full tree
    per step (``<step>/``), a diff per step, ``plan.json`` and ``SUMMARY.md``.
    ``overlays`` are repository files that are not managed (an untracked test,
    say); each is copied into every tree so that the trees can be tested.
    ``from_dir`` renders from a directory instead of the ``baseline`` commit.
    """
    repo = repo.resolve()
    out = out.resolve()
    if _inside(repo, out):
        raise SplitError("the plan directory must be outside the repository")
    if phase not in PHASES:
        raise SplitError(f"unknown phase {phase!r}; the phases are {', '.join(sorted(PHASES))}")
    if out.exists():
        if not replace or not (out / MARKER).is_file():
            raise SplitError(f"{out} exists; pass --replace to render over an existing plan")
        shutil.rmtree(out)
    source = from_dir.resolve() if from_dir is not None else None
    if source is not None:
        if _inside(repo, source):
            raise SplitError("--from-dir must be a directory outside the repository")
        if not (source / "Cargo.toml").is_file():
            raise SplitError(f"{source} is not a workspace")
        commit = None
    else:
        commit = commit_of(repo, baseline)
    scripts = script_hashes(repo)
    overlay: dict[str, str] = {}
    for path in overlays:
        if is_managed(path):
            raise SplitError(f"{path} is managed by the split and cannot be overlaid")
        origin = repo / path
        if not origin.is_file():
            raise SplitError(f"overlay {path}: not a file in the working tree")
        overlay[path] = origin.read_bytes().decode("utf-8")

    out.mkdir(parents=True)
    origin_text = f"baseline {commit}" if commit else f"the directory {source}"
    (out / MARKER).write_text(f"utiny frontend split plan, phase {phase}, {origin_text}\n", encoding="utf-8")
    base_dir = out / "base"
    if source is None:
        export_commit(repo, commit, base_dir)
    else:
        shutil.copytree(source, base_dir, ignore=shutil.ignore_patterns("target", ".git"))
    for path, text in overlay.items():
        (base_dir / path).parent.mkdir(parents=True, exist_ok=True)
        (base_dir / path).write_bytes(text.encode("utf-8"))

    base = read_tree(base_dir) if source is not None else tree_at(repo, commit)
    tree = dict(base)
    previous = base_dir
    steps: list[dict] = []
    summary: list[str] = [
        "# Frontend split plan",
        "",
        f"- Phase: {phase}",
        f"- Baseline: `{commit}` on branch `{BRANCH}`"
        if commit
        else f"- Baseline: the directory `{source}` (uncommitted; this plan can be checked, not applied)",
        f"- Plan directory: `{out}` (one full tree per step, `{PLAN_FILE}` holds the hashes)",
        f"- Overlay (copied into every tree for testing, never applied): "
        + (", ".join(f"`{path}`" for path in overlay) or "none"),
        "",
    ]
    for step in PHASES[phase]:
        notes = spec.Notes()
        ops = validate_ops(step.render(dict(tree), notes), tree, step.name)
        for path in CARGO_OWNED:
            ops.pop(path, None)
        step_dir = out / step.name
        shutil.copytree(previous, step_dir)
        write_ops(step_dir, ops)
        ops.update(rustfmt(step_dir, [path for path, text in ops.items() if text is not None]))
        lock = regenerate_lock(step_dir, target_dir)
        if lock != tree.get("Cargo.lock"):
            ops["Cargo.lock"] = lock
        ops = dict(sorted(ops.items()))

        diff: list[str] = []
        # path -> (what happens to it, lines added, lines removed)
        changes: dict[str, tuple[str, int, int]] = {}
        pairs = move_pairs(ops, notes.moves)
        moved = {new: old for old, new in pairs}
        for path, text in ops.items():
            if path in {old for old, _ in pairs}:
                continue  # told together with the file it becomes
            source = moved.get(path, path)
            text_diff, added, removed = file_diff(source, tree.get(source), path, text)
            diff.append(text_diff)
            if path in CARGO_OWNED:
                what = "regenerated by cargo"
            elif path in moved:
                what = f"moved from `{source}`"
            else:
                what = "written" if text is not None else "deleted"
            changes[path] = (what, added, removed)
        (out / f"{step.name}.diff").write_text("".join(diff), encoding="utf-8")

        tree = apply_ops(tree, ops)
        steps.append(
            {
                "name": step.name,
                "title": step.title,
                "commit": step.commit,
                "crates": list(step.crates),
                "ops": {path: None if text is None else digest(text) for path, text in ops.items()},
                "tree": hash_tree(tree),
            }
        )
        summary.extend(_summary_step(step, ops, notes, changes))
        previous = step_dir

    data = {
        "version": PLAN_VERSION,
        "phase": phase,
        "baseline": commit,
        "branch": BRANCH,
        "scripts": scripts,
        "tools": {"rustfmt": _tool_version(("rustfmt", "--version")), "cargo": _tool_version(("cargo", "--version"))},
        "base": hash_tree(base),
        "overlay": hash_tree(overlay),
        "steps": steps,
    }
    (out / PLAN_FILE).write_text(json.dumps(data, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    (out / SUMMARY_FILE).write_text("\n".join(summary) + "\n", encoding="utf-8")
    return data


def _summary_step(step: spec.Step, ops: Mapping[str, str | None], notes: spec.Notes, changes: Mapping[str, tuple[str, int, int]]) -> list[str]:
    lines = [
        f"## {step.name} — {step.title}",
        "",
        f"Commit: `{step.commit}`  ",
        f"Crates: {', '.join(f'`{crate}`' for crate in step.crates)}",
        "",
    ]

    def row(path: str) -> str:
        what, added, removed = changes[path]
        size = "" if ops[path] is None else f", {len(ops[path].splitlines())} lines"
        return f"- `{path}` ({what}{size}; +{added} -{removed})"

    pairs = move_pairs(ops, notes.moves)
    moved = {path for old, new in pairs for path in (old, new)}
    # Phase B lists a cut file once, with its pieces, instead of every piece as written.
    cut: dict[str, list[str]] = {}
    for piece, origin in notes.pieces.items():
        cut.setdefault(origin, []).append(piece)
    listed = set(notes.pieces) | set(notes.resources)
    lines.extend([f"### Moves ({len(pairs)})", ""])
    lines.extend(f"- `{old}` → `{new}` (+{changes[new][1]} -{changes[new][2]})" for old, new in pairs)
    groups: list[tuple[str, list[str]]] = [
        (
            title,
            [path for path in ops if path not in moved and path not in listed and match(changes[path][0])],
        )
        for title, match in (
            ("Written", lambda what: what == "written"),
            ("Deleted", lambda what: what == "deleted"),
            ("Cargo.lock", lambda what: what == "regenerated by cargo"),
        )
    ]
    if notes.pieces:
        lines.extend(["", f"### Files cut ({len(cut)})", ""])
        for origin, members in cut.items():
            names = ", ".join(f"`{PurePosixPath(member).stem}`" for member in members)
            over = sum(1 for member in members if any(entry.startswith(f"{member}:") for entry in notes.exempt))
            tail = f"; {over} over the limit" if over else ""
            lines.append(f"- `{origin}` → `{notes.cuts[origin]}` + {len(members)} pieces ({names}){tail}")
        lines.extend(["", f"### Files over the limit ({len(notes.exempt)})", ""])
        lines.extend(f"- {entry}" for entry in notes.exempt)
        lines.extend(["", f"### Resources ({len(notes.resources)})", ""])
        lines.extend(f"- `{path}`" for path in notes.resources)
    for title, paths in groups:
        lines.extend(["", f"### {title} ({len(paths)})", ""])
        lines.extend(row(path) for path in paths)
    for title, entries in (
        ("Visibility", notes.visibility),
        ("Imports nothing uses any more", notes.dropped),
        ("`crate::` paths kept", notes.kept),
    ):
        lines.extend(["", f"### {title} ({len(entries)})", ""])
        lines.extend(f"- {entry}" for entry in entries)
    lines.append("")
    return lines


@dataclass
class Plan:
    directory: Path
    data: dict

    @property
    def steps(self) -> list[dict]:
        return self.data["steps"]

    @property
    def names(self) -> list[str]:
        return [step["name"] for step in self.steps]

    def before(self, index: int) -> dict[str, str]:
        """Hashes of the managed files as step ``index`` expects to find them."""
        return self.data["base"] if index == 0 else self.steps[index - 1]["tree"]

    def content(self, index: int, path: str) -> str:
        """The file ``path`` as step ``index`` leaves it."""
        return (self.directory / self.steps[index]["name"] / path).read_bytes().decode("utf-8")


def load_plan(directory: Path) -> Plan:
    marker = directory / MARKER
    if not marker.is_file():
        raise SplitError(f"{directory} is not a plan directory ({MARKER} is missing)")
    data = json.loads((directory / PLAN_FILE).read_text(encoding="utf-8"))
    if data.get("version") != PLAN_VERSION:
        raise SplitError(f"{directory} holds plan version {data.get('version')}, this tool writes {PLAN_VERSION}")
    phase = data.get("phase", "a")
    if phase not in PHASES:
        raise SplitError(f"{directory} holds a plan of the unknown phase {phase!r}")
    if [step["name"] for step in data["steps"]] != [step.name for step in PHASES[phase]]:
        raise SplitError(f"{directory} was rendered from another step list; run `plan` again")
    return Plan(directory, data)


def verify_scripts(repo: Path, plan: Plan) -> None:
    """The rules must be the ones the plan was rendered with."""
    current = script_hashes(repo)
    changed = sorted(name for name in SCRIPTS if current[name] != plan.data["scripts"].get(name))
    if changed:
        raise SplitError(f"{changed} changed since the plan was rendered; run `plan --replace` first")


def select_steps(steps: Sequence[dict], to: str | None, crate: str | None) -> list[dict]:
    """The steps up to ``to`` (all of them by default) that touch ``crate``."""
    names = [step["name"] for step in steps]
    if to is not None and to not in names:
        raise SplitError(f"unknown step {to!r}; the plan has {names}")
    if crate is not None:
        crate = crate if crate.startswith("crates/") else f"crates/{crate}"
        if crate not in spec.DEPENDENCIES and crate != spec.FRONTENDS:
            raise SplitError(f"unknown crate {crate!r}")
    selected = [
        step
        for step in steps
        if (to is None or names.index(step["name"]) <= names.index(to)) and (crate is None or crate in step["crates"])
    ]
    if not selected:
        raise SplitError("no step matches")
    return selected


def step_state(plan: Plan, index: int, workspace: Mapping[str, str]) -> tuple[str, list[str]]:
    """Where the working tree stands towards step ``index``, and the files that step has left to
    write or delete.

    ``applied``: every file of the step has the content this step or a later one gives it, so
    the step stays applied when a later one moves its files on (a step-by-step run, one
    commit each); ``pending``: the step has not started and every file is as it expects to
    find it; ``partial``: the step was interrupted after some files were written;
    ``conflict``: a file is in none of these states, and that file is the one listed.
    A file a later step deleted is as this step expects to find it *and* as that later step
    leaves it; it goes with the other files of the step. ``Cargo.lock`` is never listed:
    cargo writes it.
    """
    step = plan.steps[index]
    before = plan.before(index)
    later = [other["tree"] for other in plan.steps[index:]]
    paths = [path for path in step["ops"] if path not in CARGO_OWNED]
    as_expected: set[str] = set()  # as the step expects to find the file, and no later state of it
    both: set[str] = set()  # as the step expects it, and also as a later step leaves it
    found_written = False
    for path in paths:
        current = workspace.get(path)
        untouched = current == before.get(path)
        written = any(current == tree.get(path) for tree in later)
        if untouched and written:
            both.add(path)
        elif untouched:
            as_expected.add(path)
        elif written:
            found_written = True
        else:
            return "conflict", [path]
    if not as_expected:
        return "applied", []
    todo = [path for path in paths if path in as_expected or path in both]
    return ("partial" if found_written else "pending"), todo


def check_diffs(expected: Mapping[str, str], actual: Mapping[str, str]) -> list[str]:
    """Human-readable differences between two hashed trees."""
    lines = []
    for path in sorted(set(expected) | set(actual)):
        want, have = expected.get(path), actual.get(path)
        if want == have:
            continue
        if have is None:
            lines.append(f"missing     {path}")
        elif want is None:
            lines.append(f"unexpected  {path}")
        else:
            lines.append(f"changed     {path}")
    return lines


def apply_steps(repo: Path, plan: Plan, selected: Sequence[dict], yes: bool) -> list[str]:
    """Write the selected steps into the working tree, in order. A step whose
    files are not in the state the plan expects is refused before anything is
    written. Returns the names of the steps written."""
    repo = repo.resolve()
    if plan.data.get("baseline") is None:
        raise SplitError("this plan was rendered from a directory, not from a commit; it can be checked, not applied")
    branch = git(repo, "rev-parse", "--abbrev-ref", "HEAD").decode().strip()
    written: list[str] = []
    for step in selected:
        index = plan.names.index(step["name"])
        state, todo = step_state(plan, index, hash_tree(read_tree(repo)))
        if state == "conflict":
            raise SplitError(
                f"step {step['name']} refuses to start: {todo[0]} is neither in the state the plan "
                "expects nor in the state a step of the plan gives it"
            )
        if not todo:
            print(f"{step['name']}: already applied ({len(step['ops'])} files)")
            continue
        files = len([path for path in step["ops"] if path not in CARGO_OWNED])
        print(
            f"{step['name']}: {step['title']}\n  {len(todo)} files to write or delete, "
            f"{files - len(todo)} already in place\n  commit message: {step['commit']}"
        )
        if not yes:
            answer = input("apply this step? [y/N] ").strip().lower()
            if answer not in ("y", "yes"):
                print("stopped; nothing was written for this step")
                break
        for path in todo:
            target = repo / path
            if not is_managed(path) or not _inside(repo, target) or target.is_symlink():
                raise SplitError(f"refusing to write {path!r}")
            if step["ops"][path] is None:
                target.unlink()
                continue
            content = plan.content(index, path)
            if digest(content) != step["ops"][path]:
                raise SplitError(f"{plan.directory / step['name'] / path} no longer matches the plan")
            target.parent.mkdir(parents=True, exist_ok=True)
            temporary = target.with_name(f"{target.name}.utiny-split-tmp")
            temporary.write_bytes(content.encode("utf-8"))
            os.replace(temporary, target)
        prune_dirs(repo)
        print(f"  written; Cargo.lock is left to cargo ({LOCK_COMMAND}), then run `check --to {step['name']}`")
        written.append(step["name"])
    return written
