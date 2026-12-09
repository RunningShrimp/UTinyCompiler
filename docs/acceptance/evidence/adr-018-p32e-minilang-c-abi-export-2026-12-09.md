# ADR-018 · P3.2e evidence — minilang C ABI export surface

Date: 2026-12-09 · Baseline: 596c326 (P3.2d) · SPEC-ABI-001 11.2

## Goal and scope

A schema_version 2 mixed workspace may pair a c11 module that owns main with a
minilang module that implements a pub function. Three contracts pinned by
tests/abi_mixed_minilang_c.rs:

1. a pub minilang function is callable from C (native build + run),
2. a private minilang function stays outside the C ABI surface,
3. two minilang modules exporting the same plain name are a link-time
   E-ABI-SYMBOL-COLLISION, not a silent first-wins.

## Probe (defect confirmed before implementation)

C main `extern int ml_double(int)` + minilang calc module
`pub fn ml_double(x: i32) -> i32` (manifest schema 2, native,
aarch64-apple-darwin) failed with E-NATIVE-LINKER-FAILED
`"_ml_double", referenced from: _main`. The whole-program obj symbol table
showed `___m0_calc::ml_double` plus `_main` only: every minilang export was
hidden because the export symbol used the module-qualified canonical name
(`calc::ml_double`), which is not a valid C symbol.

## Implementation

- crates/utiny-frontend-minilang/src/check_lower/compile_module_fn/assembly.rs:
  plan B aligned with the rust (P3.2c) and go (P3.2d) precedents. For a pub
  function whose plain name is a valid C symbol (is_valid_c_symbol), the export
  symbol and the IR function name both use the plain name and is_hidden=false;
  private or non-C-symbol functions keep the canonical name and stay hidden
  (internal linkage). VM import matching survives because the import-side
  symbol is copied from the callee module exports symbol (module_env.rs:99),
  so both sides switch together.
- crates/utiny-ir/src/v2/linker/symbols.rs: build_symbol_map now takes a
  DiagnosticBag; when two public exports share one symbol across modules it
  reports E-ABI-SYMBOL-COLLISION (stage link, ABI-SYM-06) naming both module
  ids instead of silently keeping the first (previously BTreeMap::or_insert).
  This also closes the pre-existing native duplicate-symbol gap for any
  frontend pairing.
- crates/utiny-ir/src/v2/linker/entry.rs: call site passes the bag.

## TDD history

- Red: tests/abi_mixed_minilang_c.rs first run 1 passed / 2 failed - T01
  E-NATIVE-LINKER-FAILED undefined _ml_double (target red), T03 silent
  first-wins (expect_err failed). T02 (private fn rejected) passed already and
  anchors the control behaviour.
- Green: 3 passed / 0 failed after the assembly.rs rewrite and the linker
  collision guard. Rot checks green: utiny-frontend-minilang (no unit tests),
  tests/m3_feedback_quality_audit.rs 4 passed, tests/frontend_spi_contract.rs
  4 passed - no existing assertion depends on the qualified export names.
- Behaviour note (supersedes the assembly.rs comment in 596c326): minilang pub
  functions now appear in the program C ABI surface under their plain name;
  VM relocation prefixes become __m0_<plain> instead of __m0_<module>::<name>.

## Deferred

None for this increment. minilang structs by value across the C ABI remain
governed by the aggregate rules already implemented in P3.1e/P3.1j/P5.1h.

## Gates

All gates re-run green after the stale-assertion fix described below.

- cargo fmt --all -- --check: exit 0 (batch 1; re-checked after the test fix)
- cargo clippy --locked --workspace --all-targets -- -D warnings: exit 0
  (batch 1; re-checked after the test fix)
- crate_file_layout: exit 0 (2+6, batch 1; test-only edits afterwards do not
  touch the src layout)
- frontend_crate_layout: exit 0 (batch 1, same note)
- full workspace suite: first batch exit 101 with one stale assertion
  (tests/v03_m3_modules_linker.rs expected the superseded post-stage
  E-LINK-DUPLICATE-SYMBOL at line 204; the new build_symbol_map gate now
  rejects the collision earlier with E-ABI-SYMBOL-COLLISION naming both
  module ids, so the assertion was re-anchored to the primary gate with a
  superseded-by-P3.2e note, per the P3.1aa convention). Final clean rerun:
  exit 0 - 142 test blocks, 884 passed / 0 failed / 1 ignored
  (/tmp/utiny-p32e-gate-final-full.log). The targeted file after the fix:
  v03_m3_modules_linker 4 passed / 0 failed.
- bash scripts/self-check.sh: exit 0 PASS (batch 1; independent of the
  workspace test suite, which the final rerun covers)

## Commits

- feat: de98b83 (minilang pub C ABI export surface + cross-module symbol
  collision gate)
- docs: the evidence commit that first contains this file
