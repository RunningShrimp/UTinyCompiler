#!/usr/bin/env bash
# T17 (OPT-04 · Wave 1) contract entry: run the full offline verification
# gate chain inside the reproducible container.
#
# This is a thin wrapper over scripts/verify-container.sh (the single source
# of truth for the gate chain: build / test / fmt / clippy / llvm-cov >=80%
# / self-check). Kept separate so the contract command name stays stable while
# the chain evolves in one place.
#
# Usage:
#   bash scripts/verify-in-container.sh
set -euo pipefail
exec bash "$(dirname "$0")/verify-container.sh" "$@"
