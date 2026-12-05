#!/usr/bin/env bash
# Apply one phase of the frontend split (`ADR-019`) step by step and commit each step.
#
#   scripts/refactor/run_frontends_split.sh <a|b> [--plan DIR] [--to STEP] [--gates full|check] [--no-commit]
#
# For every step of the plan up to `--to`, in order:
#   1. `split_frontends.py apply` writes the step into the working tree; it refuses a file that
#      is neither in the state the plan expects nor in the state the step produces;
#   2. cargo rewrites `Cargo.lock` (`cargo metadata --offline`), the only writer of that file;
#   3. `split_frontends.py check` compares the working tree with the plan file by file;
#   4. the gates run: `cargo build --locked --workspace`, `cargo fmt --all -- --check`,
#      `cargo clippy --locked --workspace --all-targets -- -D warnings` and, with `full`,
#      `cargo test --locked --workspace --all-targets`; the TEST-LAYOUT tests are written
#      to fail until the last step of a phase, so they run with that step only;
#   5. the files of the step are committed with the message the plan holds.
# A failing gate or check stops the run before that commit; the working tree then holds the
# step uncommitted. Fix the cause and run the same command again: a step that is committed is
# reported and skipped, one that is applied but uncommitted goes on to its gates and commit.
# Logs go to `$UTINY_SPLIT_LOGS` (default /tmp/utiny-split-apply-logs). With `--no-commit`
# the files of a step stay in the working tree, unstaged, once its gates have passed.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"

tool=scripts/refactor/split_frontends.py
usage="usage: scripts/refactor/run_frontends_split.sh <a|b> [--plan DIR] [--to STEP] [--gates full|check] [--no-commit]"

phase="${1:-}"
case "$phase" in
  a) plan=/tmp/utiny-split-plan; shift ;;
  b) plan=/tmp/utiny-split-plan-b; shift ;;
  *) echo "$usage" >&2; exit 2 ;;
esac
to=""
gates="full"
commit=yes
while [ $# -gt 0 ]; do
  option="$1"
  case "$option" in
    --no-commit) commit=no; shift; continue ;;
    --plan|--to|--gates) ;;
    *) echo "$usage" >&2; exit 2 ;;
  esac
  [ $# -ge 2 ] || { echo "$usage" >&2; exit 2; }
  case "$option" in
    --plan) plan="$2" ;;
    --to) to="$2" ;;
    --gates) gates="$2" ;;
  esac
  shift 2
done
case "$gates" in full|check) ;; *) echo "$usage" >&2; exit 2 ;; esac

# The first line is the branch the plan is for; then one line per step: its name, its
# commit message, and every file it writes or deletes.
listing="$(python3 - "$plan/plan.json" "$to" <<'EOF'
import json, sys

plan = json.load(open(sys.argv[1], encoding="utf-8"))
names = [step["name"] for step in plan["steps"]]
limit = sys.argv[2]
if limit:
    if limit not in names:
        sys.exit(f"unknown step {limit}; the plan has {names}")
    names = names[: names.index(limit) + 1]
print(plan["branch"])
for name in names:
    step = next(step for step in plan["steps"] if step["name"] == name)
    print(name, step["commit"], "Cargo.lock", *step["ops"], sep="\t")
EOF
)" || exit 2

[ "$(git rev-parse --abbrev-ref HEAD)" = "${listing%%$'\n'*}" ] || {
  echo "on branch $(git rev-parse --abbrev-ref HEAD); the plan is for ${listing%%$'\n'*}" >&2
  exit 2
}
git diff --cached --quiet || { echo "something is staged; commit or unstage it first" >&2; exit 2; }
leftovers="$(git ls-files --others | grep -F '.utiny-split-tmp' || true)"
[ -z "$leftovers" ] || { echo "files an interrupted apply left behind:" "$leftovers" >&2; exit 2; }

logs="${UTINY_SPLIT_LOGS:-/tmp/utiny-split-apply-logs}/$phase"
mkdir -p "$logs"
gate() {
  local name="$1" log="$logs/$step-$1.log"
  shift
  if ! "$@" > "$log" 2>&1; then
    echo "!! $step: $* failed; the step is in the working tree, uncommitted (log: $log)" >&2
    grep -v '^ *Compiling\|^ *Finished\|^ *Running\|^ *Doc-tests' "$log" | tail -n 30 >&2 || true
    exit 1
  fi
}

# The last step of the plan, not the last one `--to` stops at: the TEST-LAYOUT tests are left to it.
last_step="$(python3 - "$plan/plan.json" <<'EOF'
import json, sys

print(json.load(open(sys.argv[1], encoding="utf-8"))["steps"][-1]["name"])
EOF
)"
echo "phase $phase: plan $plan, gates $gates, commit $commit; logs in $logs"
reached="$phase"
while IFS= read -r line; do
  IFS=$'\t' read -r -a fields <<< "$line"
  step="${fields[0]}"
  message="${fields[1]}"
  paths=("${fields[@]:2}")
  reached="$step"
  echo "== $step"
  # Earlier steps come back as "already applied"; this step may be applied but left uncommitted
  # by an earlier run, which the gates and the commit below then take care of.
  if ! python3 "$tool" apply --plan "$plan" --to "$step" --yes > "$logs/$step-apply.log" 2>&1; then
    cat "$logs/$step-apply.log" >&2
    echo "!! $step: apply refused; nothing was written for it" >&2
    exit 1
  fi
  grep -v ': already applied' "$logs/$step-apply.log" || true
  if [ -z "$(git status --porcelain -- "${paths[@]}")" ]; then
    echo "   already committed"
    continue
  fi
  cargo metadata --offline --format-version 1 > /dev/null
  python3 "$tool" check --plan "$plan" --to "$step"
  gate build cargo build --locked --workspace
  gate fmt cargo fmt --all -- --check
  gate clippy cargo clippy --locked --workspace --all-targets -- -D warnings
  if [ "$gates" = full ]; then
    if [ "$step" = "$last_step" ]; then
      gate test cargo test --locked --workspace --all-targets --no-fail-fast
      note=""
    else
      gate test cargo test --locked --workspace --all-targets --no-fail-fast -- --skip test_layout_
      note=" (TEST-LAYOUT tests are left to the last step)"
    fi
    grep '^test result:' "$logs/$step-test.log" |
      awk -v note="$note" '{ p += $4; f += $6; n++ } END { printf "   tests: %d targets, %d passed, %d failed%s\n", n, p, f, note }'
  fi
  if [ "$commit" = yes ]; then
    git add -A -- "${paths[@]}"
    git diff --cached --quiet && { echo "!! $step: nothing to commit" >&2; exit 1; }
    git diff --cached -- Cargo.toml Cargo.lock > "$logs/$step-manifests.diff"
    printf '%s\n' "$message" > "$logs/$step-message.txt"
    git commit --quiet -F "$logs/$step-message.txt"
    echo "   committed $(git log -1 --pretty='%h %s')"
  fi
done <<< "${listing#*$'\n'}"
echo "phase $phase applied up to $reached"
