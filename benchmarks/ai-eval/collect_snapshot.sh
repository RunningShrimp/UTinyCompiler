#!/usr/bin/env bash
# TEST-SNAPSHOT-01 · 质量趋势快照采集（T26 · OPT-13）。
# 追加一行 JSONL 到 docs/verification/quality-snapshots.jsonl：
# sha / tests_total / tests_failed / line_coverage / oversize_count /
# cold_build_secs / warm_build_secs / incremental_cache_hit_rate。
# 采集项无现成通道时写 "UNKNOWN"（AGENTS.md R6），不伪造数字。
set -uo pipefail
cd "$(dirname "$0")/../.." || exit 1
OUT="docs/verification/quality-snapshots.jsonl"
mkdir -p docs/verification

sha=$(git rev-parse --short HEAD)
ts=$(date -u +%Y-%m-%dT%H:%M:%SZ)

# 1) 全量测试总数（复用 self-check 的 cargo test 全量面）
test_line=$(cargo test --locked --workspace --all-targets 2>/dev/null | grep "^test result:" | awk '{p+=$4; f+=$6} END {print p, f}')
tests_total=$(echo "$test_line" | awk '{print $1}')
tests_failed=$(echo "$test_line" | awk '{print $2}')

# 2) 行覆盖率（llvm-cov summary 的 TOTAL 行）
cov=$(cargo llvm-cov --locked --all-features --workspace --summary-only 2>/dev/null \
  | grep -E "^\s*TOTAL" | awk '{for(i=1;i<=NF;i++) if($i ~ /%$/) {print $i; exit}}' | tr -d '%')
cov=${cov:-UNKNOWN}

# 3) 300 行豁免登记数（crate_file_oversize 表条目数）
oversize=$(grep -c '), //' tests/crate_file_oversize.rs 2>/dev/null)
oversize=${oversize:-0}

# 4) 冷/暖构建耗时：touch CLI 入口后的全链 rebuild 为 cold，紧随的 no-op rebuild 为 warm
python3 -c "import pathlib; p=pathlib.Path('crates/utiny-cli/src/main.rs'); p.write_text(p.read_text())"
cold_start=$(date +%s)
cargo build --locked --workspace >/dev/null 2>&1
cold_end=$(date +%s)
cold_build_secs=$((cold_end - cold_start))

warm_start=$(date +%s)
cargo build --locked --workspace >/dev/null 2>&1
warm_end=$(date +%s)
warm_build_secs=$((warm_end - warm_start))

# 5) 增量缓存命中率：无现成 CLI 采集通道，R6 标 UNKNOWN
cache_rate="UNKNOWN"

line=$(python3 - "$ts" "$sha" "$tests_total" "$tests_failed" "$cov" "$oversize" "$cold_build_secs" "$warm_build_secs" "$cache_rate" <<'PY'
import json, sys
row = {
    "ts": sys.argv[1], "sha": sys.argv[2],
    "tests_total": int(sys.argv[3]), "tests_failed": int(sys.argv[4]),
    "line_coverage": sys.argv[5], "oversize_count": int(sys.argv[6]),
    "cold_build_secs": int(sys.argv[7]), "warm_build_secs": int(sys.argv[8]),
    "incremental_cache_hit_rate": sys.argv[9],
}
print(json.dumps(row, ensure_ascii=False))
PY
)
echo "$line" >> "$OUT"
echo "SNAPSHOT-APPENDED: $line"
