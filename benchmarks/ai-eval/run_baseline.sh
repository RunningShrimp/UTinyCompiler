#!/usr/bin/env bash
# TEST-AIEVAL-02 · 基准基线自检（T26 · OPT-13）。
# 对每个 case 断言两态：broken 态必须被 utiny check 拒绝且错误码命中 meta.expected_code；
# 应用参考补丁（broken→fixed 的 diff）后必须通过。全绿 exit 0。
set -uo pipefail
cd "$(dirname "$0")" || exit 1
ROOT=$(pwd)
UTINY=${UTINY_BIN:-$ROOT/../../target/debug/utiny}
pass=0; fail=0
for case_dir in cases/*/; do
  id=$(basename "$case_dir")
  meta_code=$(python3 -c "import json;print(json.load(open('$case_dir/meta.json'))['expected_code'])")
  work=$(mktemp -d)
  cp -r "$case_dir/broken" "$work/project"
  # 1) broken 态：必须失败且错误码命中
  out=$("$UTINY" check --manifest "$work/project/manifest.json" --error-format json 2>&1)
  if [ $? -eq 0 ]; then
    echo "FAIL $id: broken state passed check (must fail)"; fail=$((fail+1)); rm -rf "$work"; continue
  fi
  if ! echo "$out" | grep -q "\"code\":\"$meta_code\""; then
    echo "FAIL $id: expected code $meta_code, got: $(echo "$out" | grep -o '"code":"[^"]*"' | head -1)"; fail=$((fail+1)); rm -rf "$work"; continue
  fi
  # 2) 应用参考补丁：diff broken→fixed, patch -p1 剥掉 broken/ 前缀
  (cd "$case_dir" && diff -ruN broken fixed) > "$work/fix.patch"
  (cd "$work/project" && patch -p1 --quiet < "$work/fix.patch") || { echo "FAIL $id: patch did not apply"; fail=$((fail+1)); rm -rf "$work"; continue; }
  # 3) fixed 态：必须通过
  if "$UTINY" check --manifest "$work/project/manifest.json" --error-format json >/dev/null 2>&1; then
    pass=$((pass+1)); echo "PASS $id"
  else
    echo "FAIL $id: fixed state still fails check"; fail=$((fail+1))
  fi
  rm -rf "$work"
done
echo "BASELINE: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
