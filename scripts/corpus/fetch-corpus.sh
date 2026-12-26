#!/usr/bin/env bash
# Fetch external open-source verification corpora outside the git repository.
#
# Constitutional rule (C11 / R6 / SPEC-V2-REBUILD):
# - Never vendor third-party source trees inside this repository.
# - Never invent fake commit SHAs. Only refs verified in repo records are
#   pre-populated below; corpora whose commit SHA is UNKNOWN in repo records
#   require an explicit environment variable (e.g. LIBUV_REF=<sha-or-tag>).
set -euo pipefail

REPO_ROOT="$(cd -P "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
CORPUS_DIR="${UTINY_CORPUS_DIR:-${TMPDIR:-/tmp}/utiny-corpus}"

usage() {
  cat <<'EOF'
Usage: scripts/corpus/fetch-corpus.sh [--list] <target>...

Targets:
  all      Fetch all 7 verification corpora
  libuv    https://github.com/libuv/libuv.git              (requires LIBUV_REF)
  musl     https://git.musl-libc.org/git/musl              (requires MUSL_REF)
  busybox  https://git.busybox.net/busybox                 (requires BUSYBOX_REF)
  cjson    https://github.com/DaveGamble/cJSON.git         (pinned SHA)
  xxhash   https://github.com/Cyan4973/xxHash.git          (tag v0.8.2; SHA override via XXHASH_REF)
  lz4      https://github.com/lz4/lz4.git                  (tag v1.9.4; SHA override via LZ4_REF)
  expat    https://github.com/libexpat/libexpat.git        (tag R_2_6_4; SHA override via EXPAT_REF)

Environment variables:
  UTINY_CORPUS_DIR  Destination directory outside the repository
                    (default: ${TMPDIR:-/tmp}/utiny-corpus)
  LIBUV_REF         40-hex commit SHA or tag for libuv    (required; UNKNOWN in repo)
  MUSL_REF          40-hex commit SHA or tag for musl     (required; UNKNOWN in repo)
  BUSYBOX_REF       40-hex commit SHA or tag for busybox  (required; UNKNOWN in repo)
  CJSON_REF         Override pinned cJSON commit SHA
  XXHASH_REF        Override xxHash ref (default tag: v0.8.2)
  LZ4_REF           Override lz4 ref (default tag: v1.9.4)
  EXPAT_REF         Override libexpat ref (default tag: R_2_6_4)

Options:
  --list            Print configured repository URLs and refs without cloning
  -h, --help        Show this help text
EOF
}

# Verified upstream URLs and refs:
# - cjson commit SHA recorded in scripts/acceptance/github-real-projects.sh:134
#   and docs/decisions/adr/ADR-011-dep-graph-parallel-driver-and-persistent-cache.md:51.
# - xxhash, lz4, expat tags recorded in purged acceptance/lang-fixtures/*/SOURCE.md;
#   exact 40-char commit SHAs are UNKNOWN in repo records until pinned via env vars.
# - libuv, musl, busybox SHAs/tags are UNKNOWN in repo records (R6); do not invent them.
corpus_url() {
  case "$1" in
    libuv)   printf '%s\n' "https://github.com/libuv/libuv.git" ;;
    musl)    printf '%s\n' "https://git.musl-libc.org/git/musl" ;;
    busybox) printf '%s\n' "https://git.busybox.net/busybox" ;;
    cjson)   printf '%s\n' "https://github.com/DaveGamble/cJSON.git" ;;
    xxhash)  printf '%s\n' "https://github.com/Cyan4973/xxHash.git" ;;
    lz4)     printf '%s\n' "https://github.com/lz4/lz4.git" ;;
    expat)   printf '%s\n' "https://github.com/libexpat/libexpat.git" ;;
    *) return 1 ;;
  esac
}

corpus_ref() {
  case "$1" in
    libuv)   printf '%s\n' "${LIBUV_REF:-}" ;;
    musl)    printf '%s\n' "${MUSL_REF:-}" ;;
    busybox) printf '%s\n' "${BUSYBOX_REF:-}" ;;
    cjson)   printf '%s\n' "${CJSON_REF:-6d9f2443ab071f86e5d9b43025a40929ec41c46c}" ;;
    xxhash)  printf '%s\n' "${XXHASH_REF:-v0.8.2}" ;;
    lz4)     printf '%s\n' "${LZ4_REF:-v1.9.4}" ;;
    expat)   printf '%s\n' "${EXPAT_REF:-R_2_6_4}" ;;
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

check_outside_repo() {
  local resolved
  resolved="$(canonical_path "$CORPUS_DIR")"
  if [[ "$resolved" == "$REPO_ROOT" || "$resolved" == "$REPO_ROOT/"* ]]; then
    echo "ERROR: UTINY_CORPUS_DIR ($resolved) must be outside repository root ($REPO_ROOT)" >&2
    exit 1
  fi
  CORPUS_DIR="$resolved"
}

list_targets() {
  local name url ref env_var
  for name in libuv musl busybox cjson xxhash lz4 expat; do
    url="$(corpus_url "$name")"
    ref="$(corpus_ref "$name")"
    env_var="$(corpus_ref_env_var "$name")"
    if [[ -z "$ref" ]]; then
      printf '%-8s %-44s ref=UNSET (set %s=<sha-or-tag>)\n' "$name" "$url" "$env_var"
    else
      printf '%-8s %-44s ref=%s\n' "$name" "$url" "$ref"
    fi
  done
}

is_full_sha() {
  [[ "$1" =~ ^[0-9a-f]{40}$ ]]
}

fetch_one() {
  local name="$1"
  local url="$2"
  local ref="$3"
  local dst="$CORPUS_DIR/$name"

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

  rm -rf "$dst"
  git init -q "$dst"
  git -C "$dst" remote add origin "$url"

  if is_full_sha "$ref"; then
    git -C "$dst" fetch --depth 1 origin "$ref"
    git -C "$dst" checkout --detach FETCH_HEAD -q
    local got
    got="$(git -C "$dst" rev-parse HEAD)"
    if [[ "$got" != "$ref" ]]; then
      echo "ERROR: SHA mismatch for $name: expected $ref, got $got" >&2
      exit 1
    fi
    printf '[fetch-corpus] [OK pinned] %s @ %s\n' "$name" "$got"
  else
    if ! git -C "$dst" fetch --depth 1 origin "refs/tags/${ref}:refs/tags/${ref}" 2>/dev/null; then
      git -C "$dst" fetch --depth 1 origin "$ref"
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
        requested+=(libuv musl busybox cjson xxhash lz4 expat)
        ;;
      libuv|musl|busybox|cjson|xxhash|lz4|expat)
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

  # Fail fast if any requested target lacks a verified ref.
  local -a missing=()
  for name in "${targets[@]}"; do
    if [[ -z "$(corpus_ref "$name")" ]]; then
      missing+=("$name ($(corpus_ref_env_var "$name"))")
    fi
  done
  if [[ ${#missing[@]} -gt 0 ]]; then
    echo "ERROR: missing required commit SHA/tag ref for (UNKNOWN in repo records per R6):" >&2
    local item
    for item in "${missing[@]}"; do
      echo "  - $item" >&2
    done
    echo "Re-run with explicit refs, e.g. LIBUV_REF=<40-hex-sha-or-tag> $0 ${targets[*]}" >&2
    exit 1
  fi

  mkdir -p "$CORPUS_DIR"
  printf '[fetch-corpus] destination: %s\n' "$CORPUS_DIR"
  for name in "${targets[@]}"; do
    fetch_one "$name" "$(corpus_url "$name")" "$(corpus_ref "$name")"
  done
}

main "$@"
