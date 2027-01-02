#!/usr/bin/env bash
# v2.0 native corpus acceptance runner (replaces obsolete v0.x VM acceptance scripts).
#
# Uses scripts/corpus/fetch-corpus.sh to fetch external corpora outside the repo,
# then builds representative translation units with `utiny build --target native`.
# Never vendors third-party source trees or writes artifacts inside the repo.
set -euo pipefail

REPO_ROOT="$(cd -P "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
CORPUS_DIR="${UTINY_CORPUS_DIR:-${TMPDIR:-/tmp}/utiny-corpus}"
FETCH_SCRIPT="${REPO_ROOT}/scripts/corpus/fetch-corpus.sh"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/utiny-v2-corpus.XXXXXX")"
trap 'rm -rf "${WORK_DIR}"' EXIT

FETCH_MISSING=0
TARGETS=()

usage() {
  cat <<'EOF'
Usage: scripts/acceptance/v2-native-corpus.sh [--fetch] [corpus...]

Options:
  --fetch     Invoke scripts/corpus/fetch-corpus.sh for missing corpora first
  -h, --help  Show this help text

Corpora (default: cjson xxhash lz4 expat):
  cjson, xxhash, lz4, expat, libuv, musl, busybox, zlib, sqlite3, zstd, lua, pcre2, quickjs, tinycc, libpng, linux

Environment variables:
  UTINY_CORPUS_DIR  External corpus directory (default: ${TMPDIR:-/tmp}/utiny-corpus)
  UTINY_BIN         Path to `utiny` binary (default: built via cargo build --release)
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --fetch) FETCH_MISSING=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) TARGETS+=("$1"); shift ;;
  esac
done

if [[ ${#TARGETS[@]} -eq 0 ]]; then
  TARGETS=(cjson xxhash lz4 expat)
fi

if [[ -z "${UTINY_BIN:-}" ]]; then
  echo "[v2-native-corpus] building release utiny binary..."
  CARGO_INCREMENTAL=0 cargo build --locked --release -p utiny-cli
  UTINY_BIN="${REPO_ROOT}/target/release/utiny"
fi

if [[ ! -x "${UTINY_BIN}" ]]; then
  echo "ERROR: UTINY_BIN is not executable: ${UTINY_BIN}" >&2
  exit 1
fi

build_object() {
  local label="$1"
  local manifest_dir="$2"
  local rel_src="$3"
  local include_json="$4"
  local stdlib_bool="$5"
  local defines_json="${6:-}"
  if [[ -z "${defines_json}" ]]; then
    defines_json='{}'
  fi
  local forced_json="${7:-}"
  if [[ -z "${forced_json}" ]]; then
    forced_json='[]'
  fi
  local profile="${8:-c11/0.3}"
  local out_obj="${WORK_DIR}/${label}.o"
  local manifest="${WORK_DIR}/${label}.project.json"
  local rel_from_work
  rel_from_work="${manifest_dir}/${rel_src}"

  if [[ ! -f "${rel_from_work}" ]]; then
    echo "ERROR: missing corpus source: ${rel_from_work}" >&2
    return 1
  fi

  local stage="${WORK_DIR}/stage-${label}"
  mkdir -p "${stage}"
  if [[ "${label}" == "sqlite3" ]]; then
    cp -a "${manifest_dir}/sqlite3.c" "${manifest_dir}/sqlite3.h" "${stage}/"
  elif [[ "${label}" == "pcre2" ]]; then
    mkdir -p "${stage}/src"
    cp -a "${manifest_dir}/src/." "${stage}/src/"
    cp "${stage}/src/pcre2.h.generic" "${stage}/src/pcre2.h"
    cp "${stage}/src/pcre2_chartables.c.dist" "${stage}/src/pcre2_chartables.c"
    cat > "${stage}/src/config.h" <<'PCRE2_CFG'
#define HAVE_INTTYPES_H 1
#define HAVE_STDINT_H 1
#define HAVE_STDLIB_H 1
#define HAVE_STRING_H 1
#define HAVE_MEMMOVE 1
#define HAVE_STRERROR 1
#define HAVE_UNISTD_H 1
#define LINK_SIZE 2
#define HEAP_LIMIT 20000000
#define MATCH_LIMIT 10000000
#define MATCH_LIMIT_DEPTH MATCH_LIMIT
#define NEWLINE_DEFAULT 2
#define PARENS_NEST_LIMIT 250
#define PCRE2_EXPORT
#define MAX_NAME_SIZE 128
#define MAX_NAME_COUNT 10000
#define MAX_VARLOOKBEHIND 255
#define SUPPORT_PCRE2_8 1
#define SUPPORT_UNICODE 1
PCRE2_CFG
  elif [[ "${label}" == "tinycc" ]]; then
    cp -a "${manifest_dir}/." "${stage}/"
    cat > "${stage}/config.h" <<'TCC_CFG'
#define TCC_VERSION "0.9.27"
TCC_CFG
  elif [[ "${label}" == "libpng" ]]; then
    cp -a "${manifest_dir}/." "${stage}/"
    cp "${stage}/scripts/pnglibconf.h.prebuilt" "${stage}/pnglibconf.h"
    cp "${CORPUS_DIR}/zlib/zlib.h" "${CORPUS_DIR}/zlib/zconf.h" "${stage}/"
  else
    cp -a "${manifest_dir}/." "${stage}/"
  fi
  cat > "${manifest}" <<EOF
{
  "language_profile": "${profile}",
  "target": "native",
  "stdlib": ${stdlib_bool},
  "files": ["${rel_src}"],
  "include_dirs": ${include_json},
  "forced_includes": ${forced_json},
  "defines": ${defines_json}
}
EOF
  cp "${manifest}" "${stage}/project.json"
  echo "[v2-native-corpus] building ${label} (${rel_src})..."
  if ! "${UTINY_BIN}" build --manifest "${stage}/project.json" --target native --emit obj --opt-level 2 --out "${out_obj}"; then
    echo "[v2-native-corpus] [FAIL] ${label}: utiny build failed" >&2
    return 1
  fi
  if [[ ! -s "${out_obj}" ]]; then
    echo "[v2-native-corpus] [FAIL] ${label}: empty or missing output ${out_obj}" >&2
    return 1
  fi
  echo "[v2-native-corpus] [PASS] ${label} -> ${out_obj}"
}

ensure_corpus() {
  local name="$1"
  if [[ ! -d "${CORPUS_DIR}/${name}" ]]; then
    if [[ "${FETCH_MISSING}" -eq 1 ]]; then
      UTINY_CORPUS_DIR="${CORPUS_DIR}" bash "${FETCH_SCRIPT}" "${name}"
    else
      echo "ERROR: corpus '${name}' missing at ${CORPUS_DIR}/${name} (re-run with --fetch)" >&2
      return 1
    fi
  fi
}

passed=0
failed=0
for name in "${TARGETS[@]}"; do
  if ! ensure_corpus "${name}"; then
    failed=$((failed + 1))
    continue
  fi
  dir="${CORPUS_DIR}/${name}"
  case "${name}" in
    cjson)   rc=0; build_object "cjson"   "${dir}" "cJSON.c"            '[]' true  '{}' || rc=$? ;;
    xxhash)  rc=0; build_object "xxhash"  "${dir}" "xxhash.c"           '[]' true  '{"XXH_VECTOR":"0"}' || rc=$? ;;
    lz4)     rc=0; build_object "lz4"     "${dir}" "lib/lz4.c"          '["lib"]' true '{}' || rc=$? ;;
    expat)   rc=0; build_object "expat"   "${dir}" "expat/lib/xmltok.c" '["expat","expat/lib"]' true '{}' || rc=$? ;;
    libuv)   rc=0; build_object "libuv"   "${dir}" "src/strscpy.c"       '["include","src"]' true '{"_GNU_SOURCE":"1","_POSIX_C_SOURCE":"200112"}' || rc=$? ;;
    musl)    rc=0; build_object "musl"    "${dir}" "src/string/strlen.c" '["arch/x86_64","arch/generic","obj/src/internal","src/include","src/internal","obj/include","include"]' false '{"_XOPEN_SOURCE":"700"}' '[]' 'c11-native/0.5' || rc=$? ;;
    busybox) rc=0; build_object "busybox" "${dir}" "libbb/xfuncs.c"      '["include","libbb"]' true '{"_GNU_SOURCE":"1","BB_VER":"\"1.36.1\"","BB_BT":"AUTOCONF_TIMESTAMP"}' '["include/autoconf.h"]' 'c11-native/0.5' || rc=$? ;;
    zlib)    rc=0; build_object "zlib"    "${dir}" "deflate.c"           '[]' true '{}' || rc=$? ;;
    sqlite3) rc=0; build_object "sqlite3" "${dir}" "sqlite3.c"           '[]' true '{"SQLITE_THREADSAFE":"0","SQLITE_OMIT_LOAD_EXTENSION":"1"}' '[]' 'c11-native/0.5' || rc=$? ;;
    zstd)    rc=0; build_object "zstd"    "${dir}" "lib/compress/zstd_compress.c" '["lib","lib/common"]' true '{"ZSTD_DISABLE_ASM":"1","ZSTD_LEGACY_SUPPORT":"0","ZSTD_TRACE":"0"}' '[]' 'c11-native/0.5' || rc=$? ;;
    lua)     rc=0; build_object "lua"     "${dir}" "lvm.c"               '[]' true '{"LUA_USE_LINUX":"1"}' '[]' 'c11-native/0.5' || rc=$? ;;
    pcre2)   rc=0; build_object "pcre2"   "${dir}" "src/pcre2_compile.c" '["src"]' true '{"HAVE_CONFIG_H":"1","PCRE2_CODE_UNIT_WIDTH":"8"}' '[]' 'c11-native/0.5' || rc=$? ;;
    quickjs)
      qjs_ver="$(tr -d '\r\n' < "${dir}/VERSION")"
      rc=0; build_object "quickjs" "${dir}" "quickjs.c" '[]' true "{\"_GNU_SOURCE\":\"1\",\"CONFIG_VERSION\":\"\\\"${qjs_ver}\\\"\"}" '[]' 'c11-native/0.5' || rc=$?
      ;;
    tinycc)
      rc=0; build_object "tinycc" "${dir}" "tcc.c" '[]' true '{"ONE_SOURCE":"1","_GNU_SOURCE":"1","CONFIG_TCCDIR":"\"/tmp/tcc\""}' '[]' 'c11-native/0.5' || rc=$?
      ;;
    libpng)
      rc=0
      if ensure_corpus "zlib"; then
        build_object "libpng" "${dir}" "png.c" '[]' true '{}' '[]' 'c11-native/0.5' || rc=$?
      else
        rc=$?
      fi
      ;;
    linux)
      echo "[v2-native-corpus] [SKIP] linux requires tinyconfig kbuild flags; run dedicated Wave 4B kernel driver"
      continue
      ;;
    *)
      echo "ERROR: unknown corpus '${name}'" >&2
      rc=2
      ;;
  esac
  if [[ "${rc}" -eq 0 ]]; then
    passed=$((passed + 1))
  else
    failed=$((failed + 1))
  fi
done

echo "[v2-native-corpus] summary: passed=${passed} failed=${failed}"
[[ "${failed}" -eq 0 ]]
