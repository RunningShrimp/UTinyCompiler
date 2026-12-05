#!/usr/bin/env python3
"""Split `crates/utiny-frontends` (`ADR-019`): render a plan, apply it, check it.

    python3 scripts/refactor/split_frontends.py plan   [--phase a|b] [--out DIR] [--from-dir DIR]
                                                         [--baseline COMMIT] [--overlay PATH]... [--replace]
    python3 scripts/refactor/split_frontends.py status [--plan DIR]
    python3 scripts/refactor/split_frontends.py apply  [--plan DIR] [--to STEP] [--crate CRATE] [--yes]
    python3 scripts/refactor/split_frontends.py check  [--plan DIR] [--to STEP] [--crate CRATE]

`plan` renders every step from the baseline commit and writes only under
`--out` (default /tmp/utiny-split-plan for phase a, /tmp/utiny-split-plan-b
for phase b): one full tree per step, a diff per step, `plan.json` with the
SHA-256 of every file and `SUMMARY.md`. Phase a moves the files into nine
crates; phase b cuts the files of those crates to 300 lines and is rendered
from the commit phase a ends with (or, with `--from-dir`, from a directory
outside the repository, which gives a plan that can be checked but not
applied). `apply` writes a step into the working tree only after checking
that each of its files is in the state the plan expects; `check` exits with
1 when the working tree differs from the plan. `--crate` limits `apply` and
`check` to the steps that touch one crate; `--to` limits them to the steps
up to and including one step.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

import split_engine as engine

REPO = Path(__file__).resolve().parents[2]


def command_plan(args: argparse.Namespace) -> int:
    out = Path(args.out) if args.out else Path(engine.DEFAULT_PLAN_DIRS[args.phase])
    data = engine.build_plan(
        REPO, out, args.baseline, args.overlay, Path(args.target_dir), args.replace, args.phase, args.from_dir
    )
    origin = data["baseline"][:12] if data["baseline"] else f"the directory {args.from_dir}"
    print(f"plan {out} (phase {data['phase']}) rendered from {origin} with {data['tools']['rustfmt']}")
    for step in data["steps"]:
        writes = sum(1 for text in step["ops"].values() if text is not None)
        print(f"  {step['name']}  {writes} written, {len(step['ops']) - writes} deleted  {step['title']}")
    print(f"details: {out / engine.SUMMARY_FILE}, one diff per step next to it")
    return 0


def command_status(args: argparse.Namespace) -> int:
    plan = engine.load_plan(Path(args.plan))
    workspace = engine.hash_tree(engine.read_tree(REPO))
    waiting = False  # a step after one that is not applied yet
    for index, step in enumerate(plan.steps):
        state, todo = engine.step_state(plan, index, workspace)
        if waiting:
            state = "waiting"
        elif state != "applied":
            waiting = True
        total = len([path for path in step["ops"] if path not in engine.CARGO_OWNED])
        done = "-" if state == "waiting" else total - len(todo)
        print(f"{step['name']}  {state:<8} {done}/{total} files  {step['commit']}")
    return 0


def command_apply(args: argparse.Namespace) -> int:
    plan = engine.load_plan(Path(args.plan))
    engine.verify_scripts(REPO, plan)
    branch = engine.git(REPO, "rev-parse", "--abbrev-ref", "HEAD").decode().strip()
    if branch != plan.data["branch"] and not args.any_branch:
        raise engine.SplitError(
            f"on branch {branch!r}; the plan is for {plan.data['branch']!r} (or pass --any-branch)"
        )
    selected = engine.select_steps(plan.steps, args.to, args.crate)
    written = engine.apply_steps(REPO, plan, selected, args.yes)
    if not written:
        print("nothing to apply")
    return 0


def command_check(args: argparse.Namespace) -> int:
    plan = engine.load_plan(Path(args.plan))
    engine.verify_scripts(REPO, plan)
    selected = engine.select_steps(plan.steps, args.to, args.crate)
    target = plan.names.index(selected[-1]["name"])
    step = plan.steps[target]
    diffs = engine.check_diffs(step["tree"], engine.hash_tree(engine.read_tree(REPO)))
    if diffs:
        print(f"working tree differs from step {step['name']} of the plan ({len(diffs)} files):")
        print("\n".join(f"  {line}" for line in diffs))
        if any(line.endswith("Cargo.lock") for line in diffs):
            print(f"  Cargo.lock is written by cargo only: {engine.LOCK_COMMAND}")
        return 1
    print(f"OK: working tree matches step {step['name']} of the plan ({len(step['tree'])} files)")
    return 0


def parser() -> argparse.ArgumentParser:
    root = argparse.ArgumentParser(description=__doc__.split("\n\n", 1)[1].split("\n\n", 1)[0])
    commands = root.add_subparsers(dest="command", required=True)

    plan = commands.add_parser("plan", help="render every step from the baseline into a directory outside the repository")
    plan.add_argument(
        "--phase",
        choices=sorted(engine.PHASES),
        default="a",
        help="a: move the files into crates; b: cut those files to 300 lines (default: %(default)s)",
    )
    plan.add_argument(
        "--out",
        default=None,
        help="plan directory (default: /tmp/utiny-split-plan for phase a, /tmp/utiny-split-plan-b for phase b)",
    )
    plan.add_argument("--baseline", default=engine.DEFAULT_BASELINE, help="commit to render from (default: %(default)s)")
    plan.add_argument(
        "--from-dir",
        type=Path,
        default=None,
        metavar="DIR",
        help="render from a workspace directory outside the repository instead of the baseline commit; "
        "such a plan can be checked against that directory, not applied",
    )
    plan.add_argument(
        "--overlay",
        action="append",
        default=[],
        metavar="PATH",
        help="repository file to copy into every tree for testing, e.g. an untracked test (repeatable)",
    )
    plan.add_argument("--replace", action="store_true", help="render over an existing plan directory")
    plan.add_argument("--target-dir", default=engine.DEFAULT_TARGET_DIR, help="cargo target directory (default: %(default)s)")
    plan.set_defaults(run=command_plan)

    for name, run in (("status", command_status), ("apply", command_apply), ("check", command_check)):
        command = commands.add_parser(name)
        command.add_argument("--plan", default=engine.DEFAULT_PLAN_DIR, help="plan directory (default: %(default)s)")
        if name != "status":
            command.add_argument("--to", metavar="STEP", help="stop after this step (default: the last step)")
            command.add_argument("--crate", metavar="CRATE", help="only the steps that touch this crate")
        if name == "apply":
            command.add_argument("--yes", action="store_true", help="do not ask before each step")
            command.add_argument("--any-branch", action="store_true", help="do not check the branch")
        command.set_defaults(run=run)
    return root


def main(argv: list[str] | None = None) -> int:
    args = parser().parse_args(argv)
    try:
        return args.run(args)
    except engine.SplitError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    except KeyboardInterrupt:
        print("interrupted", file=sys.stderr)
        return 130


if __name__ == "__main__":
    sys.exit(main())
