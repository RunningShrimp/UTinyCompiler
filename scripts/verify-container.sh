#!/usr/bin/env bash
# P1-4 container gate runner (podman-first, docker fallback).
#
# Usage:
#   bash scripts/verify-container.sh            # full gate chain in-container
#   bash scripts/verify-container.sh cargo test --workspace
#
# The workspace is mounted into the container and produced lcov.info persists
# on the host. target/ must NOT be shared with a macOS host (different target
# triple: aarch64-apple-darwin vs aarch64-unknown-linux-gnu — sharing forces a
# full rebuild and virtiofs makes that ~10x slower). Instead a podman named
# volume keeps the Linux build cache across container runs. CI mirrors this
# with the same image.

set -euo pipefail
cd "$(dirname "$0")/.."

RUNTIME=podman
if ! command -v podman >/dev/null 2>&1; then
    if command -v docker >/dev/null 2>&1; then
        RUNTIME=docker
    else
        echo "ERROR: neither podman nor docker is available" >&2
        exit 1
    fi
fi

IMAGE=utiny-verify:1.85
echo "== building ${IMAGE} with ${RUNTIME} =="
"${RUNTIME}" build -f Dockerfile.verify -t "${IMAGE}" .

echo "== running gate chain =="
"${RUNTIME}" volume create utiny-verify-target >/dev/null 2>&1 || true
# Cap build/test parallelism: the default 4GiB podman machine OOM-kills the
# linker (ld killed by signal 9) when rustc jobs run concurrently — even
# jobs=2 was observed to OOM on the incremental_parity test link.
exec "${RUNTIME}" run --rm \
    -e CARGO_BUILD_JOBS=1 \
    -e RUST_TEST_THREADS=1 \
    -v "$(pwd)":/workspace:Z \
    -v utiny-verify-target:/workspace/target \
    -w /workspace \
    "${IMAGE}" \
    bash -c 'cargo build --locked --workspace \
        && cargo test --locked --workspace --all-targets \
        && cargo fmt --all -- --check \
        && cargo clippy --locked --workspace --all-targets -- \
            -D warnings \
            -A clippy::needless_lifetimes -A clippy::comparison_chain \
            -A clippy::nonminimal_bool -A clippy::only_used_in_recursion \
        && cargo llvm-cov --locked --all-features --workspace --lcov \
            --output-path lcov.info --fail-under-lines 80 \
        && bash scripts/self-check.sh'
