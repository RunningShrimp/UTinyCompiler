#!/usr/bin/env bash
# UTinyCompiler 0.3-M6 Automated Real GitHub C11/Go Differential Acceptance Suite
# - Auto-detects and installs missing external tools (go, llvm-tools-preview, cargo-llvm-cov, etc.)
# - Shallow-clones 6 locked-SHA real GitHub C11/Go repositories outside the git worktree
# - Verifies native (clang -std=c11 / go build) vs utiny (--full --jobs 1, --jobs 4, warm incremental)
# - Verifies dependency graph output and private-body Early Cutoff incremental parity on every project
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
TOOLS_DIR="${UTINY_TOOLS_DIR:-${TMPDIR:-/tmp}/utiny-tools}"
WORK="${UTINY_ACCEPTANCE_WORKDIR:-${TMPDIR:-/tmp}/utiny-github-acceptance.$$}"
REPOS_CACHE="${UTINY_GITHUB_REPOS_DIR:-${TMPDIR:-/tmp}/utiny-github-repos}"
mkdir -p "$TOOLS_DIR/bin" "$WORK" "$REPOS_CACHE"
if [[ "${KEEP_WORKDIR:-0}" != "1" ]]; then
  trap 'rm -rf "$WORK"' EXIT
fi
export PATH="$TOOLS_DIR/go/bin:$TOOLS_DIR/bin:$HOME/.cargo/bin:$PATH"

log() { printf '[github-acceptance] %s\n' "$*"; }

# ==============================================================================
# Step 1: Auto-detect & non-interactively install missing external toolchain tools
# ==============================================================================
log "=== Step 1: Auto-detect & install missing external tools ==="
OS_NAME="$(uname -s | tr '[:upper:]' '[:lower:]')"
ARCH_NAME="$(uname -m)"
case "$ARCH_NAME" in
  arm64|aarch64) GO_ARCH="arm64" ;;
  x86_64|amd64)  GO_ARCH="amd64" ;;
  *)             GO_ARCH="$ARCH_NAME" ;;
esac

if ! command -v git >/dev/null 2>&1; then
  log "Installing git..."
  if [[ "$OS_NAME" == "darwin" ]] && command -v brew >/dev/null 2>&1; then
    brew install -q git
  elif command -v apt-get >/dev/null 2>&1; then
    sudo DEBIAN_FRONTEND=noninteractive apt-get update -qq && sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq git
  else
    log "ERROR: git is required and no supported package manager was found" >&2
    exit 1
  fi
fi

if ! command -v clang >/dev/null 2>&1; then
  log "Installing clang..."
  if [[ "$OS_NAME" == "darwin" ]] && command -v brew >/dev/null 2>&1; then
    brew install -q llvm
  elif command -v apt-get >/dev/null 2>&1; then
    sudo DEBIAN_FRONTEND=noninteractive apt-get update -qq && sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq clang
  else
    log "ERROR: clang is required and no supported package manager was found" >&2
    exit 1
  fi
fi

if ! command -v go >/dev/null 2>&1; then
  GO_VER="1.23.6"
  GO_URL="https://go.dev/dl/go${GO_VER}.${OS_NAME}-${GO_ARCH}.tar.gz"
  log "Auto-installing Go ${GO_VER} from ${GO_URL} into ${TOOLS_DIR}/go ..."
  curl -fsSL "$GO_URL" -o "$TOOLS_DIR/go.tar.gz"
  rm -rf "$TOOLS_DIR/go"
  tar -C "$TOOLS_DIR" -xzf "$TOOLS_DIR/go.tar.gz"
  rm -f "$TOOLS_DIR/go.tar.gz"
fi

if command -v rustup >/dev/null 2>&1; then
  if ! rustup component list --installed | grep -q '^llvm-tools'; then
    log "Auto-installing rustup component llvm-tools-preview..."
    rustup component add llvm-tools-preview
  fi
fi

if ! command -v cargo-llvm-cov >/dev/null 2>&1; then
  if [[ "$OS_NAME" == "darwin" && "$GO_ARCH" == "arm64" ]]; then
    COV_URL="https://github.com/taiki-e/cargo-llvm-cov/releases/latest/download/cargo-llvm-cov-aarch64-apple-darwin.tar.gz"
    log "Auto-installing cargo-llvm-cov from ${COV_URL} into ${TOOLS_DIR}/bin ..."
    curl -fsSL "$COV_URL" | tar -xz -C "$TOOLS_DIR/bin"
  elif [[ "$OS_NAME" == "linux" && "$GO_ARCH" == "amd64" ]]; then
    COV_URL="https://github.com/taiki-e/cargo-llvm-cov/releases/latest/download/cargo-llvm-cov-x86_64-unknown-linux-gnu.tar.gz"
    log "Auto-installing cargo-llvm-cov from ${COV_URL} into ${TOOLS_DIR}/bin ..."
    curl -fsSL "$COV_URL" | tar -xz -C "$TOOLS_DIR/bin"
  else
    log "Auto-installing cargo-llvm-cov via cargo install..."
    cargo install cargo-llvm-cov --locked --root "$TOOLS_DIR"
  fi
fi

log "Tool versions:"
log "  git:            $(git --version)"
log "  clang:          $(clang --version | head -n 1)"
log "  go:             $(go version)"
log "  rustc:          $(rustc --version)"
log "  cargo-llvm-cov: $(cargo llvm-cov --version)"

# Build utiny binary once (locked)
cd "$ROOT"
cargo build --locked --bin utiny >/dev/null
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
UTINY="$TARGET_DIR/debug/utiny"
if [[ ! -x "$UTINY" ]]; then
  echo "ERROR: utiny binary not found at $UTINY" >&2
  exit 1
fi
log "Using utiny binary: $UTINY"

# ==============================================================================
# Step 2: Shallow-clone & lock all 6 approved GitHub repositories
# ==============================================================================
log "=== Step 2: Cloning & verifying locked SHAs for 6 GitHub repos ==="
clone_pinned() {
  local name="$1" url="$2" sha="$3"
  local dst="$REPOS_CACHE/$name"
  if [[ -d "$dst/.git" ]] && [[ "$(git -C "$dst" rev-parse HEAD)" == "$sha" ]]; then
    log "  [SHA OK cached] $name @ $sha"
    return
  fi
  rm -rf "$dst"
  git init -q "$dst"
  git -C "$dst" remote add origin "$url"
  git -C "$dst" fetch --depth 1 origin "$sha" -q
  git -C "$dst" checkout --detach FETCH_HEAD -q
  local got
  got="$(git -C "$dst" rev-parse HEAD)"
  if [[ "$got" != "$sha" ]]; then
    echo "ERROR: SHA mismatch for $name: expected $sha, got $got" >&2
    exit 1
  fi
  log "  [SHA OK cloned] $name @ $got"
}

clone_pinned "c1-tinf"     "https://github.com/jibsen/tinf.git"      "57ffa1f1d5e3dde19011b2127bd26d01689b694b"
clone_pinned "c2-tiny-aes" "https://github.com/kokke/tiny-AES-c.git" "23856752fbd139da0b8ca6e471a13d5bcc99a08d"
clone_pinned "c3-cjson"    "https://github.com/DaveGamble/cJSON.git" "6d9f2443ab071f86e5d9b43025a40929ec41c46c"
clone_pinned "go1-algs"    "https://github.com/TheAlgorithms/Go.git" "5ba447ec5ff3d1213de65b92e726ee74c5d5cc19"
clone_pinned "go2-match"   "https://github.com/tidwall/match.git"    "afc69bce52e08c02e78156a7697bd808fc868ec5"
clone_pinned "go3-gods"    "https://github.com/emirpasic/gods.git"   "1d83d5ae39fbb0de45a60365791ff1c8b9bae953"

# Helper: run full 4-mode utiny verification + graph + Early Cutoff check on a project
verify_utiny_project() {
  local label="$1"
  local proj_dir="$2"
  local manifest="$3"
  local max_steps="$4"
  local expected_stdout_file="$5"
  local expected_ret="$6"
  local edit_file="$7"
  local edit_comment="$8"

  local cache="$proj_dir/.utiny-cache"
  rm -rf "$cache"

  # 1. Cold --full --jobs 1
  "$UTINY" build --cache-dir "$cache" --manifest "$manifest" --out "$proj_dir/j1.utir" --full --jobs 1 >/dev/null
  # 2. Cold --full --jobs 4 -> byte-identical artifact
  "$UTINY" build --cache-dir "$cache" --manifest "$manifest" --out "$proj_dir/j4.utir" --full --jobs 4 >/dev/null
  cmp -s "$proj_dir/j1.utir" "$proj_dir/j4.utir" || { echo "FAIL [$label]: --jobs 4 artifact differs from --jobs 1" >&2; exit 1; }
  # 3. Populate persistent disk cache (Process 1) + Warm cross-process build (Process 2)
  "$UTINY" build --cache-dir "$cache" --manifest "$manifest" --out "$proj_dir/cold_cache.utir" --jobs 4 >/dev/null
  "$UTINY" build --cache-dir "$cache" --manifest "$manifest" --out "$proj_dir/warm_cache.utir" --jobs 4 >/dev/null
  cmp -s "$proj_dir/j1.utir" "$proj_dir/warm_cache.utir" || { echo "FAIL [$label]: warm incremental artifact differs from --full" >&2; exit 1; }

  # 4. Run artifact & compare captured stdout + return value against native reference
  "$UTINY" run --artifact "$proj_dir/j4.utir" --max-steps "$max_steps" > "$proj_dir/run.out"
  python3 - "$proj_dir/run.out" "$expected_stdout_file" "$expected_ret" "$label" <<'PY'
import sys
run_path, exp_out_path, exp_ret, label = sys.argv[1:5]
lines = open(run_path).read().splitlines(keepends=True)
# Strip 4 metadata header lines (artifact_format, target, snapshot_id, artifact_digest) and trailing language_result line
meta_prefixes = ("artifact_format: ", "target: ", "snapshot_id: ", "artifact_digest: ")
idx = 0
while idx < len(lines) and lines[idx].startswith(meta_prefixes):
    idx += 1
assert lines and lines[-1].startswith("language_result: "), f"{label}: missing language_result in {lines}"
got_ret = lines[-1].split("language_result: ", 1)[1].strip()
got_out = "".join(lines[idx:-1])
exp_out = open(exp_out_path).read()
assert got_out == exp_out, f"{label}: stdout mismatch!\nGOT: {got_out!r}\nEXP: {exp_out!r}"
if exp_ret != "unit":
    assert got_ret == exp_ret, f"{label}: return mismatch: got={got_ret}, exp={exp_ret}"
else:
    assert got_ret == "unit", f"{label}: expected unit return, got={got_ret}"
PY

  # 5. Dependency graph check (0 cycles, valid utiny.graph.v1)
  "$UTINY" graph --manifest "$manifest" --format json > "$proj_dir/graph.json"
  python3 - "$proj_dir/graph.json" "$label" <<'PY'
import json, sys
g = json.load(open(sys.argv[1]))
label = sys.argv[2]
assert g["schema_version"] == "utiny.graph.v1", f"{label}: unexpected graph: {g}"
assert len(g["nodes"]) >= 2
assert g["cycles"] == []
PY

  # 6. Private-body edit -> Early Cutoff + strict byte-identical parity vs --full --jobs 1
  printf '\n%s\n' "$edit_comment" >> "$proj_dir/$edit_file"
  "$UTINY" build --cache-dir "$cache" --manifest "$manifest" --out "$proj_dir/ec_inc.utir" --jobs 4 >/dev/null
  "$UTINY" build --cache-dir "$cache" --manifest "$manifest" --out "$proj_dir/ec_full.utir" --full --jobs 1 >/dev/null
  cmp -s "$proj_dir/ec_inc.utir" "$proj_dir/ec_full.utir" || { echo "FAIL [$label]: Early Cutoff artifact differs from --full" >&2; exit 1; }
  log "  [PASS] $label: native==utiny, j1==j4==warm==ec, graph OK"
}

# ==============================================================================
# Step 3: C11 Real Projects Differential Acceptance (C-1, C-2, C-3)
# ==============================================================================
log "=== Step 3: C11 Real GitHub Projects (vs clang -std=c11) ==="

# --- C-1: jibsen/tinf (5 upstream .c TUs + tinf.h: zlib inflate + adler32 + crc32) ---
D="$WORK/c1-tinf"
mkdir -p "$D"
cp "$REPOS_CACHE/c1-tinf/src/"* "$D/"
python3 - "$D" <<'PY'
import zlib, sys
d = sys.argv[1]
raw = b"hello, utiny! tinf inflate works on utiny-vm64-v2!"
comp = zlib.compress(raw)
arr = ", ".join(str(b) for b in comp)
utiny_main = f"""#include <stdio.h>
#include <string.h>
#include "tinf.h"
int main(void) {{
    unsigned char comp[{len(comp)}] = {{ {arr} }};
    unsigned char out[128];
    unsigned int out_len = 128;
    int rc = tinf_zlib_uncompress(out, &out_len, comp, {len(comp)});
    out[out_len] = 0;
    unsigned int a = tinf_adler32(out, out_len);
    unsigned int c = tinf_crc32(out, out_len);
    puts((const char *)out);
    utiny_print_int((long)a); putchar(10);
    utiny_print_int((long)c); putchar(10);
    return rc == TINF_OK ? (int)out_len : -1;
}}
"""
native_main = utiny_main.replace("utiny_print_int((long)a); putchar(10);", 'printf("%u\\n", a);').replace("utiny_print_int((long)c); putchar(10);", 'printf("%u\\n", c);')
open(f"{d}/main.c", "w").write(utiny_main)
open(f"{d}/native_main.c", "w").write(native_main)
PY
clang -std=c11 -I"$D" "$D/adler32.c" "$D/crc32.c" "$D/tinflate.c" "$D/tinfzlib.c" "$D/tinfgzip.c" "$D/native_main.c" -o "$D/native_bin"
set +e; "$D/native_bin" > "$D/native.out"; native_rc=$?; set -e
cat > "$D/project.json" <<'EOF'
{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["adler32.c","crc32.c","tinflate.c","tinfzlib.c","tinfgzip.c","main.c"],"stdlib":true}
EOF
verify_utiny_project "C-1 jibsen/tinf" "$D" "$D/project.json" 1000000 "$D/native.out" "$native_rc" "adler32.c" "static int __utiny_ec_probe(void) { return 1; }"

# --- C-2: kokke/tiny-AES-c (aes.h + aes.c: AES-128 ECB NIST vector + CBC + CTR) ---
D="$WORK/c2-tiny-aes"
mkdir -p "$D"
cp "$REPOS_CACHE/c2-tiny-aes/aes.h" "$REPOS_CACHE/c2-tiny-aes/aes.c" "$D/"
cat > "$D/main.c" <<'EOF'
#include <stdio.h>
#include <stdint.h>
#include <string.h>
#include "aes.h"
int main(void) {
    uint8_t key[16] = {
        0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6,
        0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf, 0x4f, 0x3c
    };
    uint8_t buf[16] = {
        0x6b, 0xc1, 0xbe, 0xe2, 0x2e, 0x40, 0x9f, 0x96,
        0xe9, 0x3d, 0x7e, 0x11, 0x73, 0x93, 0x17, 0x2a
    };
    uint8_t expected[16] = {
        0x3a, 0xd7, 0x7b, 0xb4, 0x0d, 0x7a, 0x36, 0x60,
        0xa8, 0x9e, 0xca, 0xf3, 0x24, 0x66, 0xef, 0x97
    };
    struct AES_ctx ctx;
    AES_init_ctx(&ctx, key);
    AES_ECB_encrypt(&ctx, buf);
    int enc_ok = (memcmp(buf, expected, 16) == 0);
    AES_ECB_decrypt(&ctx, buf);
    int dec_ok = (buf[0] == 0x6b && buf[15] == 0x2a);
    uint8_t iv[16] = { 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15 };
    uint8_t msg[32];
    memset(msg, 0x5a, 32);
    AES_init_ctx_iv(&ctx, key, iv);
    AES_CBC_encrypt_buffer(&ctx, msg, 32);
    AES_init_ctx_iv(&ctx, key, iv);
    AES_CBC_decrypt_buffer(&ctx, msg, 32);
    int cbc_ok = (msg[0] == 0x5a && msg[31] == 0x5a);
    AES_init_ctx_iv(&ctx, key, iv);
    AES_CTR_xcrypt_buffer(&ctx, msg, 32);
    AES_init_ctx_iv(&ctx, key, iv);
    AES_CTR_xcrypt_buffer(&ctx, msg, 32);
    int ctr_ok = (msg[0] == 0x5a && msg[31] == 0x5a);
    if (enc_ok && dec_ok && cbc_ok && ctr_ok) {
        puts("AES-128 ECB+CBC+CTR NIST OK");
    }
    return enc_ok * 10 + dec_ok * 10 + cbc_ok * 10 + ctr_ok * 10;
}
EOF
clang -std=c11 -I"$D" "$D/aes.c" "$D/main.c" -o "$D/native_bin"
set +e; "$D/native_bin" > "$D/native.out"; native_rc=$?; set -e
cat > "$D/project.json" <<'EOF'
{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["aes.c","main.c"],"stdlib":true}
EOF
verify_utiny_project "C-2 kokke/tiny-AES-c" "$D" "$D/project.json" 10000000 "$D/native.out" "$native_rc" "aes.c" "static int __utiny_ec_probe(void) { return 2; }"

# --- C-3: DaveGamble/cJSON (3200-line cJSON.c + cJSON.h: Parse + ArrayForEach + Version + PrintUnformatted) ---
D="$WORK/c3-cjson"
mkdir -p "$D"
cp "$REPOS_CACHE/c3-cjson/cJSON.h" "$REPOS_CACHE/c3-cjson/cJSON.c" "$D/"
cat > "$D/main.c" <<'EOF'
#include <stdio.h>
#include <string.h>
#include "cJSON.h"
int main(void) {
    const char *json = "{\"name\":\"utiny\",\"ver\":3,\"ok\":true,\"nums\":[10,20,12]}";
    cJSON *root = cJSON_Parse(json);
    if (root == NULL) { return 1; }
    cJSON *name = cJSON_GetObjectItemCaseSensitive(root, "name");
    cJSON *ver = cJSON_GetObjectItemCaseSensitive(root, "ver");
    cJSON *ok = cJSON_GetObjectItemCaseSensitive(root, "ok");
    cJSON *nums = cJSON_GetObjectItemCaseSensitive(root, "nums");
    int sum = 0;
    cJSON *elem = NULL;
    cJSON_ArrayForEach(elem, nums) { sum += elem->valueint; }
    puts(name->valuestring);
    puts(cJSON_Version());
    char *printed = cJSON_PrintUnformatted(root);
    if (printed != NULL) {
        puts(printed);
        cJSON_free(printed);
    }
    int res = sum + ver->valueint + (cJSON_IsTrue(ok) ? 1 : 0);
    cJSON_Delete(root);
    return res;
}
EOF
clang -std=c11 -I"$D" "$D/cJSON.c" "$D/main.c" -o "$D/native_bin"
set +e; "$D/native_bin" > "$D/native.out"; native_rc=$?; set -e
cat > "$D/project.json" <<'EOF'
{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["cJSON.c","main.c"],"stdlib":true}
EOF
verify_utiny_project "C-3 DaveGamble/cJSON" "$D" "$D/project.json" 5000000 "$D/native.out" "$native_rc" "cJSON.c" "static int __utiny_ec_probe(void) { return 3; }"

# ==============================================================================
# Step 4: Go Real Projects Differential Acceptance (Go-1, Go-2, Go-3)
# ==============================================================================
log "=== Step 4: Go Real GitHub Projects (vs go build) ==="

# --- Go-1: TheAlgorithms/Go (constraints + math/gcd + search + sort) ---
D="$WORK/go1-algs"
mkdir -p "$D/constraints" "$D/math/gcd" "$D/search" "$D/sort" "$D/cmd"
cp "$REPOS_CACHE/go1-algs/go.mod" "$D/"
cp "$REPOS_CACHE/go1-algs/constraints/constraints.go" "$D/constraints/"
cp "$REPOS_CACHE/go1-algs/math/gcd/gcd.go" "$REPOS_CACHE/go1-algs/math/gcd/gcditerative.go" "$REPOS_CACHE/go1-algs/math/gcd/extended.go" "$D/math/gcd/"
cp "$REPOS_CACHE/go1-algs/search/binary.go" "$REPOS_CACHE/go1-algs/search/errors.go" "$REPOS_CACHE/go1-algs/search/linear.go" "$D/search/"
cp "$REPOS_CACHE/go1-algs/sort/bubblesort.go" "$REPOS_CACHE/go1-algs/sort/quicksort.go" "$REPOS_CACHE/go1-algs/sort/insertionsort.go" "$D/sort/"
cat > "$D/cmd/main.go" <<'EOF'
package main
import (
    "fmt"
    "github.com/TheAlgorithms/Go/math/gcd"
    "github.com/TheAlgorithms/Go/search"
    "github.com/TheAlgorithms/Go/sort"
)
func main() {
    xs := []int{9, 3, 7, 1, 5}
    sorted := sort.Quicksort(xs)
    ys := []int{42, 11, 27, 4}
    bs := sort.Bubble(ys)
    idx, _ := search.BinaryIterative(sorted, 7)
    recIdx, _ := search.Binary(sorted, 9, 0, len(sorted)-1)
    g := gcd.Iterative(48, 18)
    fmt.Println(int(g) + idx*10 + recIdx*100 + bs[0])
}
EOF
(cd "$D" && go build -o "$D/native_bin" ./cmd && "$D/native_bin" > "$D/native.out")
cat > "$D/project.json" <<'EOF'
{"language_profile":"go1/0.3","target":"utiny-vm64-v2","discovery":"go_mod","stdlib":true}
EOF
verify_utiny_project "Go-1 TheAlgorithms/Go" "$D" "$D/project.json" 1000000 "$D/native.out" "unit" "math/gcd/gcditerative.go" "func __utiny_ec_probe() int { return 1 }"

# --- Go-2: tidwall/match (full match.go + unicode/utf8) ---
D="$WORK/go2-match"
mkdir -p "$D/cmd"
cp "$REPOS_CACHE/go2-match/go.mod" "$REPOS_CACHE/go2-match/match.go" "$D/"
cat > "$D/cmd/main.go" <<'EOF'
package main
import (
    "fmt"
    "github.com/tidwall/match"
)
func main() {
    fmt.Println(match.Match("hello world", "hello*"))
    fmt.Println(match.Match("hello world", "h?llo*d"))
    fmt.Println(match.Match("hello world", "goodbye*"))
    fmt.Println(match.MatchNoCase("Hello World", "hello*WORLD"))
    m, s := match.MatchLimit("abc123xyz", "abc*xyz", 10)
    fmt.Println(m)
    fmt.Println(s)
    fmt.Println(match.IsPattern("foo*bar"))
    fmt.Println(match.IsPattern("foobar"))
    lo, hi := match.Allowable("abc*")
    fmt.Println(lo)
    fmt.Println(hi)
}
EOF
(cd "$D" && go build -o "$D/native_bin" ./cmd && "$D/native_bin" > "$D/native.out")
cat > "$D/project.json" <<'EOF'
{"language_profile":"go1/0.3","target":"utiny-vm64-v2","discovery":"go_mod","stdlib":true}
EOF
verify_utiny_project "Go-2 tidwall/match" "$D" "$D/project.json" 1000000 "$D/native.out" "unit" "match.go" "func __utiny_ec_probe() int { return 2 }"

# --- Go-3: emirpasic/gods (containers + queues/circularbuffer + maps/hashmap) ---
D="$WORK/go3-gods"
mkdir -p "$D/containers" "$D/utils" "$D/queues" "$D/queues/circularbuffer" "$D/maps" "$D/maps/hashmap" "$D/cmd"
cp "$REPOS_CACHE/go3-gods/go.mod" "$D/"
cp "$REPOS_CACHE/go3-gods/containers/containers.go" "$REPOS_CACHE/go3-gods/containers/enumerable.go" "$REPOS_CACHE/go3-gods/containers/iterator.go" "$D/containers/"
cat > "$D/utils/comparator.go" <<'EOF'
package utils
// Deterministic Comparator type from emirpasic/gods/v2/utils (host time.Time excluded per VM determinism boundary)
type Comparator[T any] func(x, y T) int
EOF
cp "$REPOS_CACHE/go3-gods/queues/queues.go" "$D/queues/"
cp "$REPOS_CACHE/go3-gods/queues/circularbuffer/circularbuffer.go" "$D/queues/circularbuffer/"
cp "$REPOS_CACHE/go3-gods/maps/maps.go" "$D/maps/"
cp "$REPOS_CACHE/go3-gods/maps/hashmap/hashmap.go" "$D/maps/hashmap/"
cat > "$D/cmd/main.go" <<'EOF'
package main
import (
    "fmt"
    "github.com/emirpasic/gods/v2/queues/circularbuffer"
    "github.com/emirpasic/gods/v2/maps/hashmap"
)
func main() {
    q := circularbuffer.New[int](3)
    q.Enqueue(10)
    q.Enqueue(20)
    q.Enqueue(30)
    v, _ := q.Dequeue()
    m := hashmap.New[string, int]()
    m.Put("a", 7)
    m.Put("b", 15)
    mv, _ := m.Get("b")
    fmt.Println(v + mv + q.Size() + m.Size())
}
EOF
(cd "$D" && go build -o "$D/native_bin" ./cmd && "$D/native_bin" > "$D/native.out")
cat > "$D/project.json" <<'EOF'
{"language_profile":"go1/0.3","target":"utiny-vm64-v2","discovery":"go_mod","stdlib":true}
EOF
verify_utiny_project "Go-3 emirpasic/gods" "$D" "$D/project.json" 1000000 "$D/native.out" "unit" "queues/circularbuffer/circularbuffer.go" "func __utiny_ec_probe() int { return 3 }"

log "========================================================================"
log "PASS: ALL 6 REAL GITHUB C11/GO REPOS VERIFIED (native == utiny, j1==j4==warm==ec, graph OK, Early Cutoff OK)!"
log "========================================================================"
