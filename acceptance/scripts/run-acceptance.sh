#!/usr/bin/env bash
# One-shot acceptance run: build the harness, refresh the reference baseline
# when asked, run every case group and write both reports.
#
# Usage:
#   bash acceptance/scripts/run-acceptance.sh                 # run all groups
#   bash acceptance/scripts/run-acceptance.sh --group security
#   bash acceptance/scripts/run-acceptance.sh --refresh-baseline
#
# Exit code mirrors the harness: 0 all pass, 1 a case failed or was blocked,
# 2 the environment is not usable.
set -euo pipefail

repo="$(cd "$(dirname "$0")/../.." && pwd)"
harness="$repo/acceptance/harness"
reports="$repo/acceptance/reports"

refresh=0
harness_args=()
for arg in "$@"; do
  if [ "$arg" = "--refresh-baseline" ]; then
    refresh=1
  else
    harness_args+=("$arg")
  fi
done

fail() { echo "run-acceptance: $*" >&2; exit 2; }

[ -f "$repo/Cargo.toml" ] || fail "not inside the UTinyCompiler repository"
[ -d "$harness" ] || fail "missing $harness"

if [ ! -x "$repo/target/debug/utiny" ] && [ ! -x "$repo/target/release/utiny" ]; then
  echo "== 被测编译器尚未构建，先执行 cargo build --workspace =="
  (cd "$repo" && cargo build --locked --workspace)
fi

if [ "$refresh" -eq 1 ] || [ ! -f "$repo/acceptance/reference/baseline.json" ]; then
  echo "== 生成参考工具链基准 =="
  bash "$repo/acceptance/scripts/build-reference.sh"
fi

echo "== 构建验收执行器 =="
(cd "$harness" && cargo build --quiet)

mkdir -p "$reports"
stamp="$(date +%Y%m%d-%H%M%S)"
markdown="$reports/acceptance-$stamp.md"
json="$reports/acceptance-$stamp.json"

echo "== 执行验收 =="
set +e
# bash 3.2 treats an empty array as unbound under `set -u`; expand safely.
if [ ${#harness_args[@]} -eq 0 ]; then
  (cd "$harness" && cargo run --quiet -- --markdown "$markdown" --json "$json")
else
  (cd "$harness" && cargo run --quiet -- \
    --markdown "$markdown" --json "$json" "${harness_args[@]}")
fi
status=$?
set -e

echo
echo "报告已写入:"
echo "  $markdown"
echo "  $json"
exit "$status"
