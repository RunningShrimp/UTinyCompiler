#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

test -f AGENTS.md
test -f CLAUDE.md
grep -qx '@AGENTS.md' CLAUDE.md
test "$(wc -l < AGENTS.md)" -le 100
test -f docs/INSTANCE.md
test -f docs/constitution.md
test -f docs/tasks.md
test -f docs/analyze.md
test -f docs/validators/validation-matrix.md
test -f docs/references/booklist-mapping.md
test -f docs/agents-recall.md
test -f .claude/settings.json
grep -q 'PreToolUse' .claude/settings.json

# Pure-compiler diagnostic JSON schema check (zero Agent/Harness/Loop envelope fields)
test ! -f docs/detailed-design/api-contracts/response-v1.schema.json
test ! -f docs/detailed-design/api-contracts/events-v1.schema.json
test -f docs/detailed-design/api-contracts/diagnostic-json.schema.json

# Schema/structure assertions live in pure Rust since OPT-07 (tasks.md T20);
# TEST-SCHEMA-01..04 replaces the former JavaScript heredoc, so this check
# needs only a Rust toolchain.
cargo test --locked --workspace --test schema_self_check

# Machine-readable docs stay in sync with the real CLI (tasks.md T23, OPT-10):
# nav budget, registry parity, flag existence and the forbidden-vocabulary gate.
cargo test --locked --workspace --test llms_txt_sync

echo "PASS: self-check"
