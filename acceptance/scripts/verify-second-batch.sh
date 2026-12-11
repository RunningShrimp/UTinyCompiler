#!/usr/bin/env bash
# 第二批开源项目的传统工具链验证。
#
# 目标不是找缺陷，而是确认每个项目都能在 clang / clang++ / go / rustc /
# python3 上**真实编译并运行**，把结果写成可重跑的文档基线。
#
# 与 measure-lang-fixtures.sh 的区别：
#   measure-lang-fixtures.sh  跑 `utiny check`，测被测编译器能走多远
#   verify-second-batch.sh    跑参考工具链，确认项目本身健康可作基准
#
# 用法：
#   bash acceptance/scripts/verify-second-batch.sh
#   bash acceptance/scripts/verify-second-batch.sh --json out.json
set -uo pipefail

repo="$(cd "$(dirname "$0")/../.." && pwd)"
fx="$repo/acceptance/lang-fixtures"
work="${TMPDIR:-/tmp}/utiny-verify-batch2"
rm -rf "$work"
mkdir -p "$work"

json_out=""
if [ "${1:-}" = "--json" ] && [ -n "${2:-}" ]; then
  json_out="$2"
fi

pass=0
fail=0
rows=()

# 行数据用 Tab 分隔暂存，JSON 在收尾时交给 python3 序列化——手拼转义不可靠，
# detail 里带引号（如 JSON dump 输出）就会产出非法 JSON。
record() { # name language profile lines status detail
  rows+=("$(printf '%s\t%s\t%s\t%s\t%s\t%s' "$1" "$2" "$3" "$4" "$5" "$6")")
  if [ "$5" = "PASS" ]; then
    pass=$((pass + 1))
    printf '%-18s %-8s %7s  %s  %s\n' "$1" "$2" "$4" "$5" "$6"
  else
    fail=$((fail + 1))
    printf '%-18s %-8s %7s  %s  %s\n' "$1" "$2" "$4" "$5" "$6"
  fi
}

lines_of() {
  find "$1" -type f \( -name '*.c' -o -name '*.h' -o -name '*.hpp' -o -name '*.cc' \
    -o -name '*.go' -o -name '*.rs' -o -name '*.py' \) -print0 \
    | xargs -0 wc -l 2>/dev/null | tail -1 | awk '{print $1}'
}

printf '%-18s %-8s %7s  %-6s %s\n' 夹具 语言 行数 状态 详情
printf '%s\n' "------------------------------------------------------------------------"

# ---------- C: lz4 ----------
d="$fx/c-lz4"
if (
  cd "$work" && rm -rf lz4 && mkdir lz4 && cd lz4
  clang -std=c11 -O2 -I "$d/src" -c "$d/src/lz4.c" -o lz4.o &&
  clang -std=c11 -O2 -I "$d/src" -c "$d/src/lz4hc.c" -o lz4hc.o &&
  clang -std=c11 -O2 -I "$d/src" -c "$d/src/xxhash.c" -o xxhash.o &&
  ar rcs liblz4.a lz4.o lz4hc.o xxhash.o &&
  cat > probe.c <<'EOF'
#include <stdio.h>
#include <string.h>
#include "lz4.h"
int main(void) {
    char src[256];
    memset(src, 'a', sizeof(src));
    char dst[512], back[256];
    int n = LZ4_compress_default(src, dst, (int)sizeof(src), (int)sizeof(dst));
    if (n <= 0) return 1;
    int m = LZ4_decompress_safe(dst, back, n, (int)sizeof(back));
    if (m != (int)sizeof(src) || memcmp(src, back, sizeof(src)) != 0) return 2;
    printf("lz4 roundtrip ok: %d -> %d -> %d\n", (int)sizeof(src), n, m);
    return 0;
}
EOF
  clang -std=c11 -O2 -I "$d/src" probe.c liblz4.a -o probe && ./probe
) >"$work/lz4.log" 2>&1; then
  record c-lz4 C c11/0.3 "$(lines_of "$d")" PASS "$(tail -1 "$work/lz4.log")"
else
  record c-lz4 C c11/0.3 "$(lines_of "$d")" FAIL "$(tail -1 "$work/lz4.log")"
fi

# ---------- C: xxhash ----------
d="$fx/c-xxhash"
if (
  cd "$work" && rm -rf xxh && mkdir xxh && cd xxh
  clang -std=c11 -O2 -I "$d/src" -c "$d/src/xxhash.c" -o xxhash.o &&
  cat > probe.c <<'EOF'
#include <stdio.h>
#include "xxhash.h"
int main(void) {
    const char *msg = "the quick brown fox";
    unsigned long long h64 = XXH64(msg, 21, 0);
    unsigned int h32 = XXH32(msg, 21, 0);
    printf("xxhash ok: XXH64=%llu XXH32=%u\n", h64, h32);
    return (h64 == 0 || h32 == 0) ? 1 : 0;
}
EOF
  clang -std=c11 -O2 -I "$d/src" probe.c xxhash.o -o probe && ./probe
) >"$work/xxh.log" 2>&1; then
  record c-xxhash C c11/0.3 "$(lines_of "$d")" PASS "$(tail -1 "$work/xxh.log")"
else
  record c-xxhash C c11/0.3 "$(lines_of "$d")" FAIL "$(tail -1 "$work/xxh.log")"
fi

# ---------- C++: nlohmann/json ----------
d="$fx/cpp-nlohmann"
if (
  cd "$work" && rm -rf nj && mkdir nj && cd nj
  cat > probe.cpp <<'EOF'
#include <cstdio>
#include <nlohmann/json.hpp>
int main() {
    auto j = nlohmann::json::parse(R"({"a":1,"b":[2,3],"c":{"d":4}})");
    int sum = j["a"].get<int>() + j["b"][0].get<int>() + j["b"][1].get<int>()
            + j["c"]["d"].get<int>();
    std::string dumped = j.dump();
    if (sum != 10 || dumped.empty()) return 1;
    std::printf("nlohmann ok: sum=%d dump=%s\n", sum, dumped.c_str());
    return 0;
}
EOF
  clang++ -std=c++20 -O2 -I "$d/include" probe.cpp -o probe && ./probe
) >"$work/nj.log" 2>&1; then
  record cpp-nlohmann C++ cpp20/0.1 "$(lines_of "$d")" PASS "$(tail -1 "$work/nj.log")"
else
  record cpp-nlohmann C++ cpp20/0.1 "$(lines_of "$d")" FAIL "$(tail -1 "$work/nj.log")"
fi

# ---------- Go: google/uuid ----------
d="$fx/go-uuid"
if (
  cd "$work" && rm -rf gu && mkdir gu && cd gu
  cat > go.mod <<EOF
module probe/uuidmod

go 1.18

require github.com/google/uuid v1.6.0

replace github.com/google/uuid => $d
EOF
  cat > main.go <<'EOF'
package main

/*
#include <stdint.h>
*/
import "C"

import "github.com/google/uuid"

//export GoUuidSum
func GoUuidSum(seed *C.char) C.longlong {
	u := uuid.NewSHA1(uuid.NameSpaceDNS, []byte(C.GoString(seed)))
	var sum int64
	for _, b := range u[:8] {
		sum += int64(b)
	}
	return C.longlong(sum)
}

func main() {}
EOF
  CGO_ENABLED=1 GOFLAGS=-mod=mod go build -buildmode=c-archive -o libuuid.a . &&
  cat > probe.c <<'EOF'
#include <stdio.h>
extern long long GoUuidSum(char *seed);
int main(void) {
    long long v = GoUuidSum("example.com");
    if (v <= 0) return 1;
    printf("uuid ok: sum=%lld\n", v);
    return 0;
}
EOF
  clang -std=c11 -O2 probe.c libuuid.a -lpthread -o probe && ./probe
) >"$work/gu.log" 2>&1; then
  record go-uuid Go go1/0.3 "$(lines_of "$d")" PASS "$(tail -1 "$work/gu.log")"
else
  record go-uuid Go go1/0.3 "$(lines_of "$d")" FAIL "$(tail -1 "$work/gu.log")"
fi

# ---------- Rust: anyhow ----------
d="$fx/rust-anyhow"
if (
  cd "$work" && rm -rf ah && mkdir ah && cd ah
  rustc --edition 2018 --crate-type=rlib --crate-name anyhow -O \
    -o libanyhow.rlib "$d/src/lib.rs" 2>/dev/null &&
  cat > probe.rs <<'EOF'
use anyhow::{Context, Result};

fn inner(v: i64) -> Result<i64> {
    if v < 0 {
        anyhow::bail!("negative input: {v}");
    }
    Ok(v * 2)
}

#[unsafe(no_mangle)]
pub extern "C" fn anyhow_probe(v: i64) -> i64 {
    match inner(v).context("inner failed") {
        Ok(x) => x,
        Err(e) => {
            // 错误链深度必须 >= 1，验证 Context 真正生效。
            let depth = e.chain().count();
            -(depth as i64)
        }
    }
}

fn main() {
    let ok = anyhow_probe(21);
    let bad = anyhow_probe(-1);
    println!("anyhow ok: 21 -> {ok}, -1 -> {bad}");
    assert_eq!(ok, 42);
    assert!(bad < 0);
}
EOF
  rustc --edition 2024 --extern anyhow=libanyhow.rlib -O probe.rs -o probe 2>/dev/null &&
  ./probe
) >"$work/ah.log" 2>&1; then
  record rust-anyhow Rust rust2024/0.1 "$(lines_of "$d")" PASS "$(tail -1 "$work/ah.log")"
else
  record rust-anyhow Rust rust2024/0.1 "$(lines_of "$d")" FAIL "$(tail -1 "$work/ah.log")"
fi

# ---------- Python: more-itertools ----------
d="$fx/py-moreitertools"
if (
  cd "$work" && rm -rf mi && mkdir mi && cd mi
  cat > probe.py <<'EOF'
import more_itertools as mi

chunks = list(mi.chunked(range(7), 3))
first = mi.first([5, 6, 7])
window = list(mi.windowed(range(5), 2))
assert chunks == [[0, 1, 2], [3, 4, 5], [6]], chunks
assert first == 5, first
assert len(window) == 4, window
print(f"more-itertools ok: {mi.__version__} chunked={chunks} first={first}")
EOF
  PYTHONPATH="$d" python3 probe.py
) >"$work/mi.log" 2>&1; then
  record py-moreitertools Python py3/0.1 "$(lines_of "$d")" PASS "$(tail -1 "$work/mi.log")"
else
  record py-moreitertools Python py3/0.1 "$(lines_of "$d")" FAIL "$(tail -1 "$work/mi.log")"
fi

# ---------- Python: boltons ----------
d="$fx/py-boltons"
if (
  cd "$work" && rm -rf bo && mkdir bo && cd bo
  cat > probe.py <<'EOF'
from boltons.cacheutils import LRU
from boltons.iterutils import chunked_iter, windowed
from boltons.dictutils import OMD

chunks = list(chunked_iter(range(7), 3))
lru = LRU(max_size=2)
for k in "abc":
    lru[k] = k.upper()
omd = OMD()
omd.add("x", 1)
omd.add("x", 2)
assert chunks == [[0, 1, 2], [3, 4, 5], [6]], chunks
assert sorted(lru.keys()) == ["b", "c"], sorted(lru.keys())
assert omd.getlist("x") == [1, 2], omd.getlist("x")
print(f"boltons ok: chunked={chunks} lru={sorted(lru.keys())} omd={omd.getlist('x')}")
EOF
  PYTHONPATH="$d" python3 probe.py
) >"$work/bo.log" 2>&1; then
  record py-boltons Python py3/0.1 "$(lines_of "$d")" PASS "$(tail -1 "$work/bo.log")"
else
  record py-boltons Python py3/0.1 "$(lines_of "$d")" FAIL "$(tail -1 "$work/bo.log")"
fi

printf '%s\n' "------------------------------------------------------------------------"
printf '通过 %d / 共 %d\n' "$pass" "$((pass + fail))"

if [ -n "$json_out" ]; then
  printf '%s\n' "${rows[@]}" > "$work/rows.tsv"
  python3 - "$work/rows.tsv" "$json_out" "$pass" "$((pass + fail))" <<'PYEOF'
import json, subprocess, sys

tsv, out, pass_n, total = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
fields = ["fixture", "language", "profile", "lines", "status", "detail"]
fixtures = []
for line in open(tsv, encoding="utf-8"):
    line = line.rstrip("\n")
    if not line:
        continue
    parts = line.split("\t")
    row = dict(zip(fields, parts))
    row["lines"] = int(row["lines"])
    fixtures.append(row)

def first(cmd):
    try:
        return subprocess.run(cmd, capture_output=True, text=True).stdout.splitlines()[0]
    except Exception:
        return "unknown"

doc = {
    "pass": pass_n,
    "total": total,
    "fixtures": fixtures,
    "toolchain": {
        "clang": first(["clang", "--version"]),
        "clangxx": first(["clang++", "--version"]),
        "go": first(["go", "version"]),
        "rustc": first(["rustc", "--version"]),
        "python": first(["python3", "--version"]),
        "host": first(["uname", "-srm"]),
    },
}
with open(out, "w", encoding="utf-8") as fh:
    json.dump(doc, fh, ensure_ascii=False, indent=2)
    fh.write("\n")
PYEOF
  echo "JSON 已写入: $json_out"
fi

[ "$fail" -eq 0 ] || exit 1
echo "第二批全部在参考工具链上编译并运行通过"
