"""The reference renderer for cutting the files outside the frontend crates (T12).

Nothing here writes into the repository. ``plan --file <path>`` cuts one file
of the working tree with ``split_files.split_file`` and writes what the cut
should produce under a scratch directory: the expected files, formatted by
rustfmt, and a plan holding their digests. ``check --file <path>`` compares
the working tree with that plan and prints every difference. The files
themselves are written through the editor, one by one; the byte comparison is
what proves the transcription (`docs/project/INSTANCE.md` 第三十八节, item 12).

The frontend crates stay with ``split_engine.py``, which plans and applies
their steps per crate. A file here keeps its own name: the pieces go beside
it, under a directory of that name.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import tempfile
from collections.abc import Sequence
from pathlib import Path, PurePosixPath
from typing import Any

import split_crates_fixes as fixes
import split_engine as engine
import split_files as files
import split_spec as spec

# Every plan goes below this directory, in a subdirectory named after its file.
SCRATCH_ROOT = Path("/tmp/utiny-split-crates")
PLAN_FILE = "plan.json"
EXPECTED_DIR = "expected"
FRONTENDS = frozenset(crate.split("/", 2)[1] for crate in (*spec.NEW_CRATES, spec.FRONTENDS))


def key_of(path: str) -> str:
    """The name of the directory a file's plan goes to."""
    return path.removesuffix(".rs").replace("/", "__")


def checked_path(repo: Path, path: str) -> str:
    """``path`` as this tool takes it: a ``.rs`` file under ``crates/<crate>/src/``, in a crate that is not a frontend."""
    pure = PurePosixPath(path)
    parts = pure.parts
    if pure.is_absolute() or ".." in parts or "\\" in path or not path.endswith(".rs"):
        raise spec.SplitError(f"{path}: expected a relative path to a `.rs` file")
    if len(parts) < 4 or parts[0] != "crates" or parts[2] != "src":
        raise spec.SplitError(f"{path}: only a file under `crates/<crate>/src/` is cut here")
    if parts[1] in FRONTENDS:
        raise spec.SplitError(f"{path}: `{parts[1]}` is a frontend crate; `split_engine.py` renders those")
    if not (repo / pure).is_file():
        raise spec.SplitError(f"{path}: no such file in the working tree")
    return path


def crate_sources(repo: Path, path: str) -> dict[str, str]:
    """Text of every ``.rs`` file under the ``src/`` the file ``path`` belongs to."""
    source = repo / path.split("/src/", 1)[0] / "src"
    return {file.relative_to(repo).as_posix(): file.read_text(encoding="utf-8") for file in sorted(source.rglob("*.rs"))}


def _write(file: Path, text: str, inside: Path) -> None:
    """Write ``text`` to ``file``, which has to be below ``inside``.

    Both are resolved first: a scratch directory often sits behind a symbolic
    link (`/var` on macOS), and only the resolved paths compare.
    """
    if inside.resolve() not in file.resolve().parents:
        raise spec.SplitError(f"refusing to write {file}")
    file.parent.mkdir(parents=True, exist_ok=True)
    file.write_bytes(text.encode("utf-8"))


def _rustfmt(scratch: Path, targets: Sequence[str]) -> dict[str, str]:
    """What rustfmt makes of the ``.rs`` files ``targets`` under ``scratch``."""
    if not targets:
        return {}
    result = subprocess.run(
        ["/usr/bin/env", "rustfmt", "--edition", "2024", *targets], cwd=scratch, check=False, capture_output=True, text=True
    )
    if result.returncode != 0:
        raise spec.SplitError(f"rustfmt failed on {targets}:\n{result.stderr}")
    return {target: (scratch / target).read_text(encoding="utf-8") for target in targets}


def render(repo: Path, path: str, dest: Path, fix: spec.Fix | None = None) -> dict[str, Any]:
    """Cut ``path`` of the working tree under ``repo``; leave the plan in ``dest``.

    ``dest`` comes to hold the expected files under ``expected/`` and the plan
    as ``plan.json``. It must be outside the repository and empty.
    """
    repo, dest = repo.resolve(), dest.resolve()
    path = checked_path(repo, path)
    if repo == dest or repo in dest.parents:
        raise spec.SplitError(f"{dest}: inside the repository")
    if dest.exists() and any(dest.iterdir()):
        raise spec.SplitError(f"{dest}: not empty; give another directory with --dest")
    sources = crate_sources(repo, path)
    idents = {other: files._ident_names(text) for other, text in sources.items()}
    notes = spec.Notes()
    fix = fixes.FIXES.get(path) if fix is None else fix
    ops = files.split_file(path, sources[path], fix, idents, notes, keep=True)
    if any(text is None for text in ops.values()):
        raise spec.SplitError(f"{path}: the cut would remove a file")
    written = sorted(ops)
    # rustfmt follows `mod` declarations: the module file has to sit beside its
    # pieces, and a crate root beside every file it declares, with theirs. The
    # crate's other sources are put there for rustfmt alone; the plan holds the
    # files of the cut and nothing else.
    with tempfile.TemporaryDirectory(prefix="utiny-split-crates-") as holder:
        scratch = Path(holder)
        for target, text in sources.items():
            if target != path:
                _write(scratch / target, text, scratch)
        for target in written:
            _write(scratch / target, ops[target], scratch)
        formatted = _rustfmt(scratch, [target for target in written if target.endswith(".rs")])
    expected = {target: formatted.get(target, ops[target]) for target in written}
    for target, text in expected.items():
        _write(dest / EXPECTED_DIR / target, text, dest / EXPECTED_DIR)
    lines = {target: text.count("\n") for target, text in expected.items()}
    plan = {
        "file": path,
        "input": engine.digest(sources[path]),
        "layout": "keep",
        # Where a stray `.rs` file would show: the directory the pieces go to.
        "module_dir": files.piece_dir(path),
        "before": sorted(other for other in sources if other.startswith(files.piece_dir(path))),
        "expected": {target: engine.digest(text) for target, text in expected.items()},
        "lines": lines,
        "over": {target: count for target, count in sorted(lines.items()) if count > files.LIMIT},
        "exempt": list(notes.exempt),
        "visibility": list(notes.visibility),
    }
    _write(dest / PLAN_FILE, json.dumps(plan, indent=1, sort_keys=True) + "\n", dest)
    return plan


def compare(repo: Path, dest: Path) -> list[str]:
    """How the working tree under ``repo`` differs from the plan in ``dest``; nothing when it does not.

    Besides the expected files, a `.rs` file under the directory the pieces go
    to that was not there before and is not in the plan counts as a stray.
    """
    plan_file = dest / PLAN_FILE
    if not plan_file.is_file():
        raise spec.SplitError(f"{dest}: no plan here; run `plan` first")
    plan = json.loads(plan_file.read_text(encoding="utf-8"))
    actual: dict[str, str | None] = {}
    for target in plan["expected"]:
        file = repo / target
        actual[target] = engine.digest(file.read_text(encoding="utf-8")) if file.is_file() else None
    directory = repo / plan["module_dir"]
    known = set(plan["before"]) | set(plan["expected"])
    if directory.is_dir():
        for file in sorted(directory.rglob("*.rs")):
            target = file.relative_to(repo).as_posix()
            if target not in known:
                actual[target] = engine.digest(file.read_text(encoding="utf-8"))
    return engine.check_diffs(plan["expected"], actual)


def _main(argv: Sequence[str] | None = None, scratch_root: Path | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="split_crates.py",
        description="Render what cutting a file outside the frontend crates produces. Never writes into the repository.",
    )
    parser.add_argument("action", choices=("plan", "check"))
    parser.add_argument("--file", required=True, help="a `.rs` file under `crates/<crate>/src/`")
    parser.add_argument("--repo", default=str(Path(__file__).resolve().parents[2]))
    parser.add_argument("--dest", help="where the plan goes; below the scratch directory only")
    args = parser.parse_args(argv)
    repo = Path(args.repo).resolve()
    root = (scratch_root or SCRATCH_ROOT).resolve()
    try:
        dest = Path(args.dest).resolve() if args.dest else root / key_of(checked_path(repo, args.file))
        if root != dest and root not in dest.parents:
            raise spec.SplitError(f"{dest}: not below {root}")
        if args.action == "plan":
            plan = render(repo, args.file, dest)
            print(f"plan of {plan['file']} ({plan['lines'][plan['file']]} lines after the cut) in {dest}")
            for target, count in plan["lines"].items():
                print(f"  {count:5d}  {target}")
            for target, count in plan["over"].items():
                print(f"over the limit, to register: {target}: {count} lines")
            # A note names every item it widened; the head of it says what happened.
            for note in plan["visibility"]:
                print(f"  {note[:150]}{'…' if len(note) > 150 else ''}")
            return 0
        differences = compare(repo, dest)
        for line in differences:
            print(line)
        print("no difference" if not differences else f"{len(differences)} difference(s) from the plan in {dest}")
        return 1 if differences else 0
    except spec.SplitError as error:
        print(f"split_crates: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(_main())
