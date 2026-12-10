#!/usr/bin/env bash
# P1-4 container gate runner (podman-first, docker fallback).
#
# Usage:
#   bash scripts/verify-container.sh            # full gate chain in-container
#   bash scripts/verify-container.sh cargo test --workspace
#
# The workspace is mounted into the container so target/ and any produced
# lcov.info persist on the host. CI mirrors this with the same image.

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
exec "${RUNTIME}" run --rm \
    -v "$(pwd)":/workspace:Z \
    -w /workspace \
    "${IMAGE}" \
    bash -c 'cargo build --locked --workspace \
        && cargo test --locked --workspace --all-targets \
        && cargo fmt --all -- --check \
        && cargo clippy --locked --workspace --all-targets -- -D warnings \
        && cargo llvm-cov --locked --all-features --workspace --lcov \
            --output-path lcov.info --fail-under-lines 80 \
        && bash scripts/self-check.sh'
