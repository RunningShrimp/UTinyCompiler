#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

test -f AGENTS.md
test -f CLAUDE.md
grep -qx '@AGENTS.md' CLAUDE.md
test "$(wc -l < AGENTS.md)" -le 100
test -f docs/project/INSTANCE.md
test -f docs/specs/constitution.md
test -f docs/tasks/tasks.md
test -f docs/analyze.md
test -f validators/validation-matrix.md
test -f references/booklist-mapping.md
test -f docs/agents-recall.md
test -f .claude/settings.json
grep -q 'PreToolUse' .claude/settings.json

# Pure-compiler diagnostic JSON schema check (zero Agent/Harness/Loop envelope fields)
test ! -f docs/design/api-contracts/response-v1.schema.json
test ! -f docs/design/api-contracts/events-v1.schema.json
test -f docs/design/api-contracts/diagnostic-json.schema.json

# Schema/structure assertions live in pure Rust since OPT-07 (tasks.md T20);
# TEST-SCHEMA-01..04 replaces the former JavaScript heredoc, so this check
# needs only a Rust toolchain.
cargo test --locked --workspace --test schema_self_check

# v2.0 constitutional guards (no MCP server, no llms*.txt, no refactor scripts,
# no vendored third-party OSS fixtures, no raw evidence logs or coverage dumps)
test ! -d tools/utiny-mcp
test ! -f llms.txt
test ! -f llms-full.txt
test ! -d scripts/refactor
test ! -d acceptance/boundary
test ! -d acceptance/lang-fixtures
test -z "$(find docs/acceptance/evidence -maxdepth 2 \( -name '*.log' -o -name '*.info' \) 2>/dev/null || true)"

echo "PASS: self-check"
