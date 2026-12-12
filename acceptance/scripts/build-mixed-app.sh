#!/usr/bin/env bash
# 混编验收应用的参考工具链构建。
#
# 把五个真实开源项目编进同一个原生进程并跑通：
#   expat R_2_6_4   (C)      clang      -> libexpat.a
#   gods  v1.18.1   (Go)     cgo        -> libgods.a   (c-archive)
#   serde v1.0.219  (Rust)   rustc      -> libserde.rlib -> libserdemod.a
#   fmt   11.1.4    (C++)    clang++    -> libfmt.a
#   click 8.1.7     (Python) CPython 嵌入 -> -lpython$py_ver（随解释器推导）
#
# 产物：build/mixed-app，加 build/baseline.json（期望退出码与各阶段值）。
#
# 用法：bash acceptance/scripts/build-mixed-app.sh
set -euo pipefail

repo="$(cd "$(dirname "$0")/../.." && pwd)"
app="$repo/acceptance/mixed-app"
fx="$repo/acceptance/lang-fixtures"
build="$app/build"
mkdir -p "$build"

fail() { echo "mixed build failed: $*" >&2; exit 1; }

for tool in clang clang++ go rustc python3; do
  command -v "$tool" >/dev/null || fail "$tool not found"
done

# Python 嵌入所需的编译/链接参数。python3-config 的 --includes 不可靠，
# 这里直接从解释器前缀推导，避免沙箱下的 which/python3-config 偏差。
py_prefix="$(python3 -c 'import sys; print(sys.base_prefix)')"
py_ver="$(python3 -c 'import sys; print("%d.%d" % sys.version_info[:2])')"
py_inc="$py_prefix/include/python$py_ver"
py_lib="$py_prefix/lib"
[ -f "$py_inc/Python.h" ] || fail "Python.h not found under $py_inc"

echo "== 1/7 expat (C, clang) =="
# 混编专用配置头优先于夹具自带的那个（原因见 config/expat_config.h 注释）。
expat_inc=(-I "$app/config" -I "$fx/c-expat/include" -I "$fx/c-expat/src")
for unit in xmlparse xmlrole xmltok xmltok_impl xmltok_ns; do
  clang -std=c11 -O2 "${expat_inc[@]}" \
    -c "$fx/c-expat/src/$unit.c" -o "$build/$unit.o"
done
ar rcs "$build/libexpat.a" \
  "$build/xmlparse.o" "$build/xmlrole.o" "$build/xmltok.o" \
  "$build/xmltok_impl.o" "$build/xmltok_ns.o"

echo "== 2/7 fmt (C++, clang++) =="
for unit in format os; do
  clang++ -std=c++20 -O2 -I "$fx/cpp-fmt/include" \
    -c "$fx/cpp-fmt/src/$unit.cc" -o "$build/fmt_$unit.o"
done
ar rcs "$build/libfmt.a" "$build/fmt_format.o" "$build/fmt_os.o"

echo "== 3/7 gods (Go, cgo c-archive) =="
rm -rf "$build/gowork"
mkdir -p "$build/gowork"
cp "$app/go/godsmod.go" "$build/gowork/"
cat > "$build/gowork/go.mod" <<EOF
module mixed/godsmod

go 1.18

require github.com/emirpasic/gods v1.18.1

replace github.com/emirpasic/gods => $fx/go-gods
EOF
(
  cd "$build/gowork"
  CGO_ENABLED=1 GOFLAGS=-mod=mod \
    go build -buildmode=c-archive -o "$build/libgods.a" .
)

echo "== 4/7 serde (Rust, rlib + staticlib) =="
# serde 自带 build.rs 但本夹具不含 serde_derive，直接按上游声明的 edition 编译。
rustc --edition 2018 --crate-type=rlib --crate-name serde \
  --cfg 'feature="std"' -O \
  -o "$build/libserde.rlib" "$fx/rust-serde/src/lib.rs" 2>"$build/serde.warn" \
  || { cat "$build/serde.warn" >&2; fail "serde rlib"; }
rustc --edition 2024 --crate-type=staticlib -O \
  --extern serde="$build/libserde.rlib" \
  -o "$build/libserdemod.a" "$app/rust/serde_mod.rs" 2>"$build/serdemod.warn" \
  || { cat "$build/serdemod.warn" >&2; fail "serde module staticlib"; }

echo "== 5/7 混编模块 (clang / clang++) =="
clang -std=c11 -O2 -I "$app/include" -I "$fx/c-expat/src" \
  -c "$app/src/main.c" -o "$build/main.o"
clang -std=c11 -O2 -I "$app/include" -I "$py_inc" \
  -c "$app/src/click_embed.c" -o "$build/click_embed.o"
clang++ -std=c++20 -O2 -I "$app/include" -I "$fx/cpp-fmt/include" \
  -c "$app/src/report.cpp" -o "$build/report.o"

echo "== 6/7 链接 =="
# 链接顺序：自产目标文件在前，各语言静态库在后；Python 走动态库 + rpath。
clang++ -o "$build/mixed-app" \
  "$build/main.o" "$build/click_embed.o" "$build/report.o" \
  "$build/libserdemod.a" "$build/libgods.a" "$build/libfmt.a" "$build/libexpat.a" \
  -L "$py_lib" -lpython"$py_ver" -ldl -framework CoreFoundation \
  -Wl,-rpath,"$py_lib" -lpthread

echo "== 7/7 运行并记录基准 =="
set +e
(
  cd "$app"
  MIXED_PY_DIR="$app/py" \
  MIXED_CLICK_SRC="$fx/py-click/src" \
  "$build/mixed-app" config/catalog.xml
)
exit_code=$?
set -e

cat > "$build/baseline.json" <<JSON
{
  "expected_exit": 0,
  "observed_exit": $exit_code,
  "stage_values": {
    "expat_items": 3,
    "gods_checksum": 48,
    "serde_fold": 45,
    "fmt_report": "items=3 go=48 rust=45",
    "click_output": "click-ok items=3 go=48 rust=45"
  },
  "libraries": {
    "expat": "R_2_6_4 (c11, clang)",
    "gods": "v1.18.1 (cgo c-archive)",
    "serde": "v1.0.219 (rustc staticlib)",
    "fmt": "11.1.4 (c++20, clang++)",
    "click": "8.1.7 (CPython $(python3 -c 'import sys; print("%d.%d.%d" % sys.version_info[:3])') embedded)"
  },
  "toolchain": {
    "clang": "$(clang --version | head -1)",
    "clangxx": "$(clang++ --version | head -1)",
    "go": "$(go version)",
    "rustc": "$(rustc --version)",
    "python": "$(python3 --version)",
    "host": "$(uname -srm)"
  }
}
JSON

echo "mixed-app exit code: $exit_code"
echo "baseline written to  $build/baseline.json"

if [ "$exit_code" -ne 0 ]; then
  fail "mixed-app exited $exit_code; the polyglot pipeline is broken"
fi
echo "MIXED POLYGLOT BASELINE OK"
