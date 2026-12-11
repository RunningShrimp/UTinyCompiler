#!/usr/bin/env bash
# 单语言企业级能力边界测量：五个真实开源项目（各 1 万行量级）逐语言实测。
#
# 每个夹具做两件事：
#   1. 参考工具链复核 —— 证明该开源项目本身在 clang/clang++/go/rustc/python3
#      下是健康的，排除「项目自身有问题」这一归因。
#   2. utiny check —— 记录真实诊断数量与分类，作为单语言生产就绪度的客观证据。
#
# 夹具源码一律原样入库、零修改（expat 的 expat_config.h 是构建配置头，上游
# 由 CMake configure_file 生成，不属于源码修改）。
#
# 用法：
#   bash acceptance/scripts/measure-lang-fixtures.sh              # 全部
#   bash acceptance/scripts/measure-lang-fixtures.sh c-expat      # 单个
#   bash acceptance/scripts/measure-lang-fixtures.sh --json OUT   # 追加 JSON 输出
set -uo pipefail

repo="$(cd "$(dirname "$0")/../.." && pwd)"
fixtures="$repo/acceptance/lang-fixtures"
utiny="$repo/target/debug/utiny"
max_errors=1024

[ -x "$utiny" ] || { echo "未找到 $utiny，先执行 cargo build --workspace" >&2; exit 2; }

json_out=""
targets=()
for arg in "$@"; do
  case "$arg" in
    --json) json_mode=1 ;;
    *) if [ "${json_mode:-0}" = "1" ] && [ -z "$json_out" ]; then json_out="$arg"; else targets+=("$arg"); fi ;;
  esac
done
[ ${#targets[@]} -eq 0 ] && targets=(c-expat cpp-fmt go-gods rust-serde py-click)

# 语言 | 源码扩展名 | 参考工具链命令
declare -a NAMES=(c-expat cpp-fmt go-gods rust-serde py-click)
declare -a LANGS=("C11" "C++20" "Go" "Rust 2024" "Python 3")
declare -a PROFILES=("c11/0.3" "cpp20/0.1" "go1/0.3" "rust2024/0.1" "py3/0.1")

lines_of() {
  find "$1" -type f \( -name '*.c' -o -name '*.h' -o -name '*.cc' -o -name '*.go' \
    -o -name '*.rs' -o -name '*.py' \) -print0 \
    | xargs -0 wc -l 2>/dev/null | tail -1 | awk '{print $1}'
}

# utiny 实际纳入编译的行数：go.mod 发现会跳过 *_test.go，
# 所以 Go 夹具的「入库总行数」与「实际编译行数」不同，必须分开报告。
compiled_lines_of() {
  find "$1" -type f \( -name '*.c' -o -name '*.h' -o -name '*.cc' -o -name '*.go' \
    -o -name '*.rs' -o -name '*.py' \) -not -name '*_test.go' -print0 \
    | xargs -0 wc -l 2>/dev/null | tail -1 | awk '{print $1}'
}

# 参考工具链复核：成功返回 0。
reference_check() {
  case "$1" in
    c-expat)
      (cd "$fixtures/c-expat" && clang -std=c11 -fsyntax-only -I include -I src \
        -Wno-implicit-function-declaration src/*.c) >/dev/null 2>&1 ;;
    cpp-fmt)
      (cd "$fixtures/cpp-fmt" && clang++ -std=c++20 -fsyntax-only -I include \
        src/format.cc src/os.cc) >/dev/null 2>&1 ;;
    go-gods)
      (cd "$fixtures/go-gods" && go build ./...) >/dev/null 2>&1 ;;
    rust-serde)
      # serde 声明 edition 2018；用 rustc 直接编译 lib 目标（避开 workspace 依赖解析）。
      local tmp; tmp="$(mktemp -d)"
      cp -R "$fixtures/rust-serde/src" "$tmp/src"
      (cd "$tmp" && rustc --edition 2018 --crate-type=lib --cfg 'feature="std"' \
        -o "$tmp/libserde.rlib" src/lib.rs) >/dev/null 2>&1
      local rc=$?; rm -rf "$tmp"; return $rc ;;
    py-click)
      (cd "$fixtures/py-click" && python3 -c \
        "import sys; sys.path.insert(0,'src'); import click") >/dev/null 2>&1 ;;
  esac
}

# utiny check：把诊断写到 $2，返回退出码。
utiny_check() {
  local dir="$1" log="$2"
  if [ -f "$dir/project.json" ]; then
    (cd "$dir" && "$utiny" check --manifest project.json --max-errors "$max_errors" \
      --error-format short) >"$log" 2>&1
  else
    (cd "$dir" && "$utiny" check --root . --max-errors "$max_errors" \
      --error-format short) >"$log" 2>&1
  fi
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

printf '%-11s %-11s %-14s %8s %8s %7s  %s\n' 夹具 语言 profile 编译行数 入库行数 错误 诊断分类
printf '%s\n' "-------------------------------------------------------------------------------"

json_rows=()
for i in "${!NAMES[@]}"; do
  name="${NAMES[$i]}"
  # 允许只跑指定夹具
  skip=1
  for t in "${targets[@]}"; do [ "$t" = "$name" ] && skip=0; done
  [ "$skip" = "1" ] && continue

  dir="$fixtures/$name"
  [ -d "$dir" ] || { echo "$name: 目录不存在" >&2; continue; }

  log="$work/$name.log"
  utiny_check "$dir" "$log"
  errors="$(grep -c 'error\[' "$log" || true)"
  warnings="$(grep -c 'warning\[' "$log" || true)"
  truncated=0
  [ "$errors" -ge "$max_errors" ] && truncated=1

  if reference_check "$name"; then ref="OK"; else ref="FAIL"; fi

  classes="$(grep -oE '(error|warning)\[[A-Z0-9-]+\]' "$log" | sort | uniq -c | sort -rn \
    | awk '{printf "%s×%s ", $2, $1}')"

  printf '%-11s %-11s %-14s %8s %8s %7s  %s\n' \
    "$name" "${LANGS[$i]}" "${PROFILES[$i]}" "$(compiled_lines_of "$dir")" "$(lines_of "$dir")" \
    "$errors" "${classes:-无诊断}"

  json_rows+=("{\"fixture\":\"$name\",\"language\":\"${LANGS[$i]}\",\"profile\":\"${PROFILES[$i]}\",\"compiled_lines\":$(compiled_lines_of "$dir"),\"total_lines\":$(lines_of "$dir"),\"errors\":$errors,\"warnings\":$warnings,\"truncated\":$truncated,\"reference_toolchain\":\"$ref\"}")
done

if [ -n "$json_out" ]; then
  {
    printf '{\n  "generated_by": "acceptance/scripts/measure-lang-fixtures.sh",\n'
    printf '  "max_errors": %s,\n  "fixtures": [\n' "$max_errors"
    for i in "${!json_rows[@]}"; do
      printf '    %s' "${json_rows[$i]}"
      [ "$i" -lt $(( ${#json_rows[@]} - 1 )) ] && printf ','
      printf '\n'
    done
    printf '  ]\n}\n'
  } > "$json_out"
  echo
  echo "JSON 已写入: $json_out"
fi
