#!/usr/bin/env bash
# Fetch external open-source verification corpora outside the git repository.
#
# Constitutional rule (C11 / R6 / SPEC-V2-WAVE4):
# - Never vendor third-party source trees inside this repository.
# - Never invent fake commit SHAs. All 16 verified 40-hex SHAs below are
#   pinned: 7 from /tmp/utiny-corpus checkouts verified on 2026-12-28,
#   linux v6.6.70 verified via `git ls-remote` on 2026-12-29,
#   zlib v1.3.1, sqlite3 version-3.49.2, zstd v1.5.7, and lua v5.4.7
#   verified via `git ls-remote` on 2026-12-30, pcre2-10.50 & quickjs
#   pinned on 2026-12-31, and tinycc & libpng verified via `git ls-remote` on 2027-01-02.
set -euo pipefail

REPO_ROOT="$(cd -P "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
CORPUS_DIR="${UTINY_CORPUS_DIR:-${TMPDIR:-/tmp}/utiny-corpus}"

usage() {
  cat <<'EOF'
Usage: scripts/corpus/fetch-corpus.sh [--list] <target>...

Targets:
  all      Fetch all 16 verification corpora (16/16 pinned to verified 40-hex SHAs)
  libuv    https://github.com/libuv/libuv.git                           (pinned SHA, v1.49.2)
  musl     https://git.musl-libc.org/git/musl                           (pinned SHA, v1.2.5)
  busybox  https://git.busybox.net/busybox                              (pinned SHA, 1_36_1)
  cjson    https://github.com/DaveGamble/cJSON.git                      (pinned SHA)
  xxhash   https://github.com/Cyan4973/xxHash.git                       (pinned SHA, v0.8.2)
  lz4      https://github.com/lz4/lz4.git                               (pinned SHA, v1.9.4)
  expat    https://github.com/libexpat/libexpat.git                     (pinned SHA, R_2_6_4)
  linux    https://git.kernel.org/pub/scm/linux/kernel/git/stable/linux.git (pinned SHA, v6.6.70)
  zlib     https://github.com/madler/zlib.git                           (pinned SHA, v1.3.1)
  sqlite3  https://github.com/sqlite/sqlite.git                         (pinned SHA, version-3.49.2; generates amalgamation)
  zstd     https://github.com/facebook/zstd.git                         (pinned SHA, v1.5.7)
  lua      https://github.com/lua/lua.git                               (pinned SHA, v5.4.7)
  pcre2    https://github.com/PCRE2Project/pcre2.git                    (pinned SHA, pcre2-10.50)
  quickjs  https://github.com/bellard/quickjs.git                       (pinned SHA, master)
  tinycc   https://repo.or.cz/tinycc.git                                (pinned SHA, release_0_9_27)
  libpng   https://github.com/pnggroup/libpng.git                       (pinned SHA, v1.6.59)

Environment variables:
  UTINY_CORPUS_DIR  Destination directory outside the repository
                    (default: ${TMPDIR:-/tmp}/utiny-corpus)
  LIBUV_REF         Override pinned libuv commit SHA
  MUSL_REF          Override pinned musl commit SHA
  BUSYBOX_REF       Override pinned busybox commit SHA
  CJSON_REF         Override pinned cJSON commit SHA
  XXHASH_REF        Override pinned xxHash commit SHA
  LZ4_REF           Override pinned lz4 commit SHA
  EXPAT_REF         Override pinned libexpat commit SHA
  LINUX_REF         Override pinned linux v6.6.70 commit SHA
  ZLIB_REF          Override pinned zlib v1.3.1 commit SHA
  SQLITE3_REF       Override pinned sqlite3 version-3.49.2 commit SHA
  ZSTD_REF          Override pinned zstd v1.5.7 commit SHA
  LUA_REF           Override pinned lua v5.4.7 commit SHA
  PCRE2_REF         Override pinned pcre2-10.50 commit SHA
  QUICKJS_REF       Override pinned quickjs commit SHA
  TINYCC_REF        Override pinned tinycc commit SHA
  LIBPNG_REF        Override pinned libpng v1.6.59 commit SHA

Options:
  --list            Print configured repository URLs and refs without cloning
  -h, --help        Show this help text
EOF
}

# Verified upstream URLs and commit SHAs (7 verified from /tmp/utiny-corpus on
# 2026-12-28; linux v6.6.70 verified via `git ls-remote` on 2026-12-29;
# zlib v1.3.1, sqlite3 version-3.49.2, zstd v1.5.7, and lua v5.4.7 verified via `git ls-remote` on 2026-12-30;
# pcre2-10.50 and quickjs pinned on 2026-12-31;
# tinycc release_0_9_27 and libpng v1.6.59^{} verified via `git ls-remote` on 2027-01-02):
# - libuv   v1.49.2        : e1095c7a4373ce00cd8874d8e820de5afb25776e
# - musl    v1.2.5         : 0784374d561435f7c787a555aeab8ede699ed298
# - busybox 1_36_1         : 1a64f6a20aaf6ea4dbba68bbfa8cc1ab7e5c57c4
# - cjson                  : 6d9f2443ab071f86e5d9b43025a40929ec41c46c
# - xxhash  v0.8.2         : bbb27a5efb85b92a0486cf361a8635715a53f6ba
# - lz4     v1.9.4         : 5ff839680134437dbf4678f3d0c7b371d84f4964
# - expat   R_2_6_4        : 2691aff4304a6d7e053199c205620136481b9dd1
# - linux   v6.6.70        : 1acb10106df3062d221af9b3124de4d968ee34d2
# - zlib    v1.3.1         : 51b7f2abdade71cd9bb0e7a373ef2610ec6f9daf
# - sqlite3 version-3.49.2 : 1b571af11a0348773889f45b66d319577026b775
# - zstd    v1.5.7         : f8745da6ff1ad1e7bab384bd1f9d742439278e99
# - lua     v5.4.7         : 1ab3208a1fceb12fca8f24ba57d6e13c5bff15e3
# - pcre2   pcre2-10.50    : 0553d50c83f3862d5100518110f83ff7f7fe3e49
# - quickjs master         : f0fd61a8dcbd85ab6cacd6fb48bef919c0bb6930
# - tinycc  release_0_9_27 : d348a9a51d32cece842b7885d27a411436d7887b
# - libpng  v1.6.59^{}     : cd952f49f95bb27154ae77dbb103032d95f6e580
corpus_url() {
  case "$1" in
    libuv)   printf '%s\n' "https://github.com/libuv/libuv.git" ;;
    musl)    printf '%s\n' "https://git.musl-libc.org/git/musl" ;;
    busybox) printf '%s\n' "https://git.busybox.net/busybox" ;;
    cjson)   printf '%s\n' "https://github.com/DaveGamble/cJSON.git" ;;
    xxhash)  printf '%s\n' "https://github.com/Cyan4973/xxHash.git" ;;
    lz4)     printf '%s\n' "https://github.com/lz4/lz4.git" ;;
    expat)   printf '%s\n' "https://github.com/libexpat/libexpat.git" ;;
    linux)   printf '%s\n' "https://git.kernel.org/pub/scm/linux/kernel/git/stable/linux.git" ;;
    zlib)    printf '%s\n' "https://github.com/madler/zlib.git" ;;
    sqlite3) printf '%s\n' "https://github.com/sqlite/sqlite.git" ;;
    zstd)    printf '%s\n' "https://github.com/facebook/zstd.git" ;;
    lua)     printf '%s\n' "https://github.com/lua/lua.git" ;;
    pcre2)   printf '%s\n' "https://github.com/PCRE2Project/pcre2.git" ;;
    quickjs) printf '%s\n' "https://github.com/bellard/quickjs.git" ;;
    tinycc)  printf '%s\n' "https://repo.or.cz/tinycc.git" ;;
    libpng)  printf '%s\n' "https://github.com/pnggroup/libpng.git" ;;
    *) return 1 ;;
  esac
}

corpus_ref() {
  case "$1" in
    libuv)   printf '%s\n' "${LIBUV_REF:-e1095c7a4373ce00cd8874d8e820de5afb25776e}" ;;
    musl)    printf '%s\n' "${MUSL_REF:-0784374d561435f7c787a555aeab8ede699ed298}" ;;
    busybox) printf '%s\n' "${BUSYBOX_REF:-1a64f6a20aaf6ea4dbba68bbfa8cc1ab7e5c57c4}" ;;
    cjson)   printf '%s\n' "${CJSON_REF:-6d9f2443ab071f86e5d9b43025a40929ec41c46c}" ;;
    xxhash)  printf '%s\n' "${XXHASH_REF:-bbb27a5efb85b92a0486cf361a8635715a53f6ba}" ;;
    lz4)     printf '%s\n' "${LZ4_REF:-5ff839680134437dbf4678f3d0c7b371d84f4964}" ;;
    expat)   printf '%s\n' "${EXPAT_REF:-2691aff4304a6d7e053199c205620136481b9dd1}" ;;
    linux)   printf '%s\n' "${LINUX_REF:-1acb10106df3062d221af9b3124de4d968ee34d2}" ;;
    zlib)    printf '%s\n' "${ZLIB_REF:-51b7f2abdade71cd9bb0e7a373ef2610ec6f9daf}" ;;
    sqlite3) printf '%s\n' "${SQLITE3_REF:-1b571af11a0348773889f45b66d319577026b775}" ;;
    zstd)    printf '%s\n' "${ZSTD_REF:-f8745da6ff1ad1e7bab384bd1f9d742439278e99}" ;;
    lua)     printf '%s\n' "${LUA_REF:-1ab3208a1fceb12fca8f24ba57d6e13c5bff15e3}" ;;
    pcre2)   printf '%s\n' "${PCRE2_REF:-0553d50c83f3862d5100518110f83ff7f7fe3e49}" ;;
    quickjs) printf '%s\n' "${QUICKJS_REF:-f0fd61a8dcbd85ab6cacd6fb48bef919c0bb6930}" ;;
    tinycc)  printf '%s\n' "${TINYCC_REF:-d348a9a51d32cece842b7885d27a411436d7887b}" ;;
    libpng)  printf '%s\n' "${LIBPNG_REF:-cd952f49f95bb27154ae77dbb103032d95f6e580}" ;;
    *) return 1 ;;
  esac
}

corpus_ref_env_var() {
  case "$1" in
    libuv)   printf '%s\n' "LIBUV_REF" ;;
    musl)    printf '%s\n' "MUSL_REF" ;;
    busybox) printf '%s\n' "BUSYBOX_REF" ;;
    cjson)   printf '%s\n' "CJSON_REF" ;;
    xxhash)  printf '%s\n' "XXHASH_REF" ;;
    lz4)     printf '%s\n' "LZ4_REF" ;;
    expat)   printf '%s\n' "EXPAT_REF" ;;
    linux)   printf '%s\n' "LINUX_REF" ;;
    zlib)    printf '%s\n' "ZLIB_REF" ;;
    sqlite3) printf '%s\n' "SQLITE3_REF" ;;
    zstd)    printf '%s\n' "ZSTD_REF" ;;
    lua)     printf '%s\n' "LUA_REF" ;;
    pcre2)   printf '%s\n' "PCRE2_REF" ;;
    quickjs) printf '%s\n' "QUICKJS_REF" ;;
    tinycc)  printf '%s\n' "TINYCC_REF" ;;
    libpng)  printf '%s\n' "LIBPNG_REF" ;;
    *) return 1 ;;
  esac
}

canonical_path() {
  local raw="$1"
  if [[ "$raw" != /* ]]; then
    raw="$PWD/$raw"
  fi
  local IFS='/'
  local -a parts=()
  read -r -a parts <<< "$raw"
  local cur="/"
  local seg
  for seg in "${parts[@]}"; do
    case "$seg" in
      ""|".")
        continue
        ;;
      "..")
        if [[ "$cur" != "/" ]]; then
          cur="$(dirname -- "$cur")"
        fi
        ;;
      *)
        if [[ "$cur" == "/" ]]; then
          cur="/$seg"
        else
          cur="$cur/$seg"
        fi
        ;;
    esac
    if [[ -d "$cur" ]]; then
      cur="$(cd -P "$cur" && pwd -P)"
    fi
  done
  printf '%s\n' "$cur"
}

validate_ref() {
  local name="$1"
  local ref="$2"
  local env_var
  env_var="$(corpus_ref_env_var "$name")"
  case "$ref" in
    ""|-*)
      echo "ERROR: invalid ref '$ref' for $name ($env_var): must be non-empty and must not start with '-'" >&2
      exit 1
      ;;
  esac
}

check_outside_repo() {
  if [[ -z "$CORPUS_DIR" ]]; then
    echo "ERROR: UTINY_CORPUS_DIR must not be empty" >&2
    exit 1
  fi
  local resolved
  resolved="$(canonical_path "$CORPUS_DIR")"
  if [[ -z "$resolved" || "$resolved" == "/" ]]; then
    echo "ERROR: UTINY_CORPUS_DIR ($resolved) must not be empty or '/'" >&2
    exit 1
  fi
  if [[ -n "${HOME:-}" ]]; then
    local resolved_home
    resolved_home="$(canonical_path "$HOME")"
    if [[ "$resolved" == "$resolved_home" ]]; then
      echo "ERROR: UTINY_CORPUS_DIR ($resolved) must not be \$HOME" >&2
      exit 1
    fi
  fi
  if [[ "$resolved" == "$REPO_ROOT" || "$resolved" == "$REPO_ROOT/"* ]]; then
    echo "ERROR: UTINY_CORPUS_DIR ($resolved) must be outside repository root ($REPO_ROOT)" >&2
    exit 1
  fi
  CORPUS_DIR="$resolved"
}

check_dst_safe() {
  local name="$1"
  local dst="$2"
  if [[ -z "$name" || "$name" == "." || "$name" == ".." || "$name" == */* ]]; then
    echo "ERROR: unsafe corpus target name '$name'" >&2
    exit 1
  fi
  if [[ -z "$CORPUS_DIR" || "$CORPUS_DIR" == "/" || "$dst" == "/" || "$dst" == "$CORPUS_DIR" || "$dst" == "$REPO_ROOT" ]]; then
    echo "ERROR: unsafe destination path '$dst'" >&2
    exit 1
  fi
  if [[ -n "${HOME:-}" ]]; then
    local resolved_home
    resolved_home="$(canonical_path "$HOME")"
    if [[ "$dst" == "$resolved_home" ]]; then
      echo "ERROR: destination path '$dst' must not be \$HOME" >&2
      exit 1
    fi
  fi
  local resolved_dst
  resolved_dst="$(canonical_path "$dst")"
  if [[ -z "$resolved_dst" || "$resolved_dst" == "/" || "$resolved_dst" == "$REPO_ROOT" || "$resolved_dst" == "$REPO_ROOT/"* || "$resolved_dst" != "$CORPUS_DIR/"* ]]; then
    echo "ERROR: destination path '$resolved_dst' must be strictly under '$CORPUS_DIR'" >&2
    exit 1
  fi
}

list_targets() {
  local name url ref env_var note
  for name in libuv musl busybox cjson xxhash lz4 expat linux zlib sqlite3 zstd lua pcre2 quickjs tinycc libpng; do
    url="$(corpus_url "$name")"
    ref="$(corpus_ref "$name")"
    env_var="$(corpus_ref_env_var "$name")"
    if is_full_sha "$ref"; then
      note="pinned"
    else
      note="tag/ref; exact SHA UNKNOWN — override with ${env_var}=<sha>"
    fi
    printf '%-8s %-64s ref=%s (%s)\n' "$name" "$url" "$ref" "$note"
  done
}

is_full_sha() {
  [[ "$1" =~ ^[0-9a-f]{40}$ ]]
}

prepare_corpus() {
  local name="$1"
  local dst="$2"
  case "$name" in
    sqlite3)
      if [[ -s "$dst/sqlite3.c" && -s "$dst/sqlite3.h" ]]; then
        printf '[fetch-corpus] [OK cached amalgamation] sqlite3.c + sqlite3.h\n'
        return
      fi
      if ! command -v tclsh >/dev/null 2>&1; then
        echo "ERROR: tclsh is required to generate sqlite3.c amalgamation" >&2
        exit 1
      fi
      if ! command -v make >/dev/null 2>&1; then
        echo "ERROR: make is required to generate sqlite3.c amalgamation" >&2
        exit 1
      fi
      printf '[fetch-corpus] generating sqlite3.c amalgamation in %s...\n' "$dst"
      (
        cd "$dst"
        sh ./configure
        make sqlite3.c
      )
      if [[ ! -s "$dst/sqlite3.c" || ! -s "$dst/sqlite3.h" ]]; then
        echo "ERROR: failed to generate sqlite3.c / sqlite3.h in $dst" >&2
        exit 1
      fi
      printf '[fetch-corpus] [OK amalgamation] sqlite3.c (%s lines)\n' "$(wc -l < "$dst/sqlite3.c" | tr -d ' ')"
      ;;
  esac
}

fetch_one() {
  local name="$1"
  local url="$2"
  local ref="$3"
  local dst="$CORPUS_DIR/$name"

  validate_ref "$name" "$ref"
  check_dst_safe "$name" "$dst"

  if [[ -d "$dst/.git" ]]; then
    local head_sha
    head_sha="$(git -C "$dst" rev-parse HEAD 2>/dev/null || true)"
    if is_full_sha "$ref" && [[ "$head_sha" == "$ref" ]]; then
      printf '[fetch-corpus] [OK cached] %s @ %s\n' "$name" "$head_sha"
      return
    fi
    if ! is_full_sha "$ref"; then
      local tag_sha
      tag_sha="$(git -C "$dst" rev-parse "refs/tags/${ref}^{commit}" 2>/dev/null || true)"
      if [[ -n "$tag_sha" && "$head_sha" == "$tag_sha" ]]; then
        printf '[fetch-corpus] [OK cached tag %s] %s @ %s\n' "$ref" "$name" "$head_sha"
        return
      fi
    fi
  fi

  rm -rf -- "$dst"
  git init -q -- "$dst"
  git -C "$dst" remote add -- origin "$url"

  if is_full_sha "$ref"; then
    git -C "$dst" fetch --depth 1 -- origin "$ref"
    git -C "$dst" checkout --detach FETCH_HEAD -q
    local got
    got="$(git -C "$dst" rev-parse HEAD)"
    if [[ "$got" != "$ref" ]]; then
      echo "ERROR: SHA mismatch for $name: expected $ref, got $got" >&2
      exit 1
    fi
    printf '[fetch-corpus] [OK pinned] %s @ %s\n' "$name" "$got"
  else
    if ! git -C "$dst" fetch --depth 1 -- origin "refs/tags/${ref}:refs/tags/${ref}" 2>/dev/null; then
      git -C "$dst" fetch --depth 1 -- origin "$ref"
    fi
    git -C "$dst" checkout --detach FETCH_HEAD -q
    local got
    got="$(git -C "$dst" rev-parse HEAD)"
    printf '[fetch-corpus] [OK fetched tag/ref %s] %s @ %s (pin via %s=%s)\n' \
      "$ref" "$name" "$got" "$(corpus_ref_env_var "$name")" "$got"
  fi
}

main() {
  if [[ $# -eq 0 ]]; then
    usage >&2
    exit 2
  fi

  local -a requested=()
  local arg
  for arg in "$@"; do
    case "$arg" in
      -h|--help)
        usage
        exit 0
        ;;
      --list)
        list_targets
        exit 0
        ;;
      all)
        requested+=(libuv musl busybox cjson xxhash lz4 expat linux zlib sqlite3 zstd lua pcre2 quickjs tinycc libpng)
        ;;
      libuv|musl|busybox|cjson|xxhash|lz4|expat|linux|zlib|sqlite3|zstd|lua|pcre2|quickjs|tinycc|libpng)
        requested+=("$arg")
        ;;
      *)
        echo "ERROR: unknown target '$arg'" >&2
        usage >&2
        exit 2
        ;;
    esac
  done

  if ! command -v git >/dev/null 2>&1; then
    echo "ERROR: git is required to fetch external corpora" >&2
    exit 1
  fi

  check_outside_repo

  # Deduplicate while preserving order.
  local -a targets=()
  local seen=" "
  local name
  for name in "${requested[@]}"; do
    if [[ "$seen" != *" $name "* ]]; then
      targets+=("$name")
      seen+="$name "
    fi
  done

  # Fail fast if any requested target lacks a configured ref or starts with '-'.
  local -a missing=()
  for name in "${targets[@]}"; do
    local ref
    ref="$(corpus_ref "$name")"
    if [[ -z "$ref" ]]; then
      missing+=("$name ($(corpus_ref_env_var "$name"))")
    else
      validate_ref "$name" "$ref"
    fi
  done
  if [[ ${#missing[@]} -gt 0 ]]; then
    echo "ERROR: missing required commit SHA/tag ref for:" >&2
    local item
    for item in "${missing[@]}"; do
      echo "  - $item" >&2
    done
    exit 1
  fi

  mkdir -p "$CORPUS_DIR"
  printf '[fetch-corpus] destination: %s\n' "$CORPUS_DIR"
  for name in "${targets[@]}"; do
    fetch_one "$name" "$(corpus_url "$name")" "$(corpus_ref "$name")"
    prepare_corpus "$name" "$CORPUS_DIR/$name"
  done
}

main "$@"
