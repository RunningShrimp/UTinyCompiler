#!/usr/bin/env bash
# Reference-toolchain build of the polyglot acceptance application.
#
# Purpose: establish the ground truth that UTinyCompiler is measured against.
# The C entry, base.c and scale.cpp are compiled from the SAME sources the
# utiny build uses, so the differential covers the utiny frontends and backends
# rather than a re-implementation. Only the Go and Rust modules need shims,
# because each native toolchain reaches a plain C symbol its own way (cgo
# //export, #[unsafe(no_mangle)]) while utiny derives it from SPEC-ABI-001.
#
# Output: build/ref-app plus baseline.json holding the expected exit code,
# the toolchain versions and the exported symbol set.
#
# Usage: bash acceptance/scripts/build-reference.sh
set -euo pipefail

here="$(cd "$(dirname "$0")/../reference" && pwd)"
app="$(cd "$0/../app" 2>/dev/null || cd "$(dirname "$0")/../app" && pwd)"
build="$here/build"
mkdir -p "$build"

fail() { echo "reference build failed: $*" >&2; exit 1; }

command -v clang  >/dev/null || fail "clang not found"
command -v clang++ >/dev/null || fail "clang++ not found"
command -v go     >/dev/null || fail "go not found"
command -v rustc  >/dev/null || fail "rustc not found"

echo "== 1/6 C module (clang, reuses app sources) =="
clang -std=c11 -O2 -c "$app/src/main.c" -I "$app/include" -o "$build/main.o"
clang -std=c11 -O2 -c "$app/src/base.c" -I "$app/include" -o "$build/base.o"

echo "== 2/6 C++ module (clang++, reuses app sources) =="
clang++ -std=c++20 -O2 -c "$app/src/scale.cpp" -I "$app/include" -o "$build/scale.o"

echo "== 3/6 Go module (cgo c-archive) =="
(
  cd "$here/go"
  [ -f go.mod ] || go mod init refcalc >/dev/null 2>&1
  CGO_ENABLED=1 go build -buildmode=c-archive -o "$build/libcalc.a" .
)

echo "== 4/6 Rust module (staticlib) =="
rustc --edition 2024 --crate-type=staticlib -O -o "$build/libfold.a" "$here/rust/fold_ref.rs"

echo "== 5/6 link =="
clang -o "$build/ref-app" \
  "$build/main.o" "$build/base.o" "$build/scale.o" \
  "$build/libcalc.a" "$build/libfold.a" -lpthread

echo "== 6/6 run and record baseline =="
set +e
"$build/ref-app"
expected_exit=$?
set -e

symbols="$(nm -gU "$build/ref-app" 2>/dev/null | awk '$2=="T"{print $3}' | sed 's/^_//' \
  | grep -E '^(GoChecksum|c_base|cpp_scale|rust_fold)$' | sort | tr '\n' ' ')"
leaked="$(nm -gU "$build/ref-app" 2>/dev/null | awk '$2=="T"{print $3}' | sed 's/^_//' \
  | grep -c '^mix$' || true)"

cat > "$here/baseline.json" <<JSON
{
  "expected_exit": $expected_exit,
  "expected_language_result": $expected_exit,
  "stage_values": {
    "c_base": 11,
    "cpp_scale": 33,
    "GoChecksum": 67,
    "rust_fold": 88
  },
  "exported_symbols": "$symbols",
  "private_symbol_leaked": $leaked,
  "toolchain": {
    "clang": "$(clang --version | head -1)",
    "clangxx": "$(clang++ --version | head -1)",
    "go": "$(go version)",
    "rustc": "$(rustc --version)",
    "host": "$(uname -srm)"
  }
}
JSON

echo "reference exit code: $expected_exit"
echo "exported symbols:   $symbols"
echo "private leak count: $leaked"
echo "baseline written to $here/baseline.json"

if [ "$expected_exit" -ne 0 ]; then
  fail "reference binary exited $expected_exit; the acceptance app is broken"
fi
if [ "$leaked" -ne 0 ]; then
  fail "private Go symbol 'mix' leaked into the export table"
fi
echo "REFERENCE BASELINE OK"
