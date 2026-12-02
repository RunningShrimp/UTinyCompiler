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

node - <<'NODE'
const fs = require('fs');
const schema = JSON.parse(fs.readFileSync('docs/detailed-design/api-contracts/response-v1.schema.json', 'utf8'));
for (const key of schema.required) {
  if (!(key in schema.properties)) throw new Error(`schema property missing: ${key}`);
}
if (schema.required.length < 9) throw new Error('response-v1 envelope is incomplete');
console.log('PASS: documentation and response schema checks');
NODE

echo "PASS: self-check"
