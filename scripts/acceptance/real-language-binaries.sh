#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
fixture="$root/docs/acceptance/fixtures/real-language"
work="${TMPDIR:-/tmp}/utinycompiler-real-language.$$.${RANDOM}"
mkdir -p "$work"
trap 'rm -rf "$work"' EXIT

cd "$root"
cargo build --locked --workspace >/dev/null

clang -std=c11 "$fixture/main.c" -o "$work/main-c"
set +e
"$work/main-c"
c_status=$?
set -e

go build -o "$work/main-go" "$fixture/main.go"
set +e
"$work/main-go"
go_status=$?
set -e

rm -rf "$work/cache-c" "$work/cache-go"
mkdir -p "$work/cache-c" "$work/cache-go"

cp "$fixture/main.c" "$work/main.c"
cp "$fixture/main.go" "$work/main.go"
cat > "$work/c-project.json" <<'EOF'
{"language_profile":"c0-safe/0.1","target":"utiny-vm32-v1","files":["main.c"]}
EOF
cat > "$work/go-project.json" <<'EOF'
{"language_profile":"go0/0.1","target":"utiny-vm32-v1","files":["main.go"]}
EOF

"$root/target/debug/utiny" --cache-dir "$work/cache-c" build \
  --manifest "$work/c-project.json" --out "$work/main-c.utir" >"$work/c-build.out"
"$root/target/debug/utiny" run --artifact "$work/main-c.utir" >"$work/c-run.out"
"$root/target/debug/utiny" --cache-dir "$work/cache-go" build \
  --manifest "$work/go-project.json" --out "$work/main-go.utir" >"$work/go-build.out"
"$root/target/debug/utiny" run --artifact "$work/main-go.utir" >"$work/go-run.out"

grep -q '^language_result: 15$' "$work/c-run.out"
grep -q '^language_result: unit$' "$work/go-run.out"

printf 'C native exit: %s\n' "$c_status"
printf 'C UTiny result: %s\n' "$(sed -n 's/^language_result: //p' "$work/c-run.out")"
printf 'Go native exit: %s\n' "$go_status"
printf 'Go UTiny result: %s\n' "$(sed -n 's/^language_result: //p' "$work/go-run.out")"
printf 'PASS: real .c and .go files compiled and executed by native and UTiny toolchains\n'
