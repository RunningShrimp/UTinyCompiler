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

node - <<'NODE'
const fs = require('fs');
const schema = JSON.parse(fs.readFileSync('docs/detailed-design/api-contracts/diagnostic-json.schema.json', 'utf8'));
for (const key of ['code', 'level', 'stage', 'message', 'spans', 'rendered']) {
  if (!schema.required.includes(key) || !(key in schema.properties)) {
    throw new Error(`diagnostic-json schema missing required property: ${key}`);
  }
}
for (const forbidden of ['request_id', 'coverage', 'action_plan', 'loop_delta', 'stop_signal', 'next_actions', 'preconditions', 'overlay_result', 'hypothetical_snapshot_id']) {
  if (forbidden in schema.properties) {
    throw new Error(`diagnostic-json schema must not contain Agent/Harness field: ${forbidden}`);
  }
}
if (schema.additionalProperties !== false) {
  throw new Error('diagnostic-json schema must forbid additionalProperties');
}
console.log('PASS: documentation and pure diagnostic-json schema checks');
NODE

echo "PASS: self-check"
