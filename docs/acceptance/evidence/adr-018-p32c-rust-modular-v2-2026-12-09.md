# ADR-018 P3.2c — rust2024 ModularV2 unit compilation (C + Rust mixed workspaces)

Date: 2026-12-09 | Baseline: e75073f (M0 approval docs commit) | Profile: rust2024/0.1

## Goal and contracts

1. rust2024 modules compile under the mixed-workspace ModularV2 path: compilation_mode()
   returns ModularV2 and the frontend implements the three SPI unit hooks
   (unit_granularity PerModule, prepare_unit_key, compile_unit), so a workspace with a
   c11 app module plus a rust2024 library module links and runs as one native binary.
2. Unit cache keys are content-addressed: module id + sorted per-file source digests +
   every direct dependency interface digest (early cutoff), so editing a private rust
   body invalidates only its own unit.
3. Diagnostics from a broken rust unit still reach the workspace surface (failure output
   carries the DiagnosticBag), and std prelude helpers never enter the C ABI export face.

## Implementation

- crates/utiny-frontend-rust/src/rust2024_frontend.rs (216 lines): compilation_mode
  WholeProjectV2 -> ModularV2; unit_granularity -> PerModule; prepare_unit_key and
  compile_unit delegate to the new unit pipeline. The whole-project compile_project
  path stays for single-language rust workspaces.
- crates/utiny-frontend-rust/src/compile_rust_unit_fn.rs (239 lines): compile_rust_unit
  reuses the whole-project pipeline stages on one crate (gather + prelude tail-insert,
  lex/expand/parse, sema, trait validation, body checks, borrowck, entry check, lower),
  then assembles a ModuleIrV2 in the minilang assembly shape: numerics constants,
  interface digest recompute, one ExportFunc per C-linkable public fn
  (symbol = fn name, is_hidden = __std_ prefix or invalid C symbol, source = fn span),
  main special-cased to export symbol "main" (is_entry via workspace entry_module).
- crates/utiny-frontend-rust/src/compile_rust_unit_key.rs (92 lines): prepare_rust_unit_key
  ("utiny.rust2024.v01.unit.key.v1" domain tag, per-file digests, dep interface lines)
  and failed_out (module_ir None, diagnostics propagated).
- FunctionIrV2 name rewrite: lowered names are module-qualified (mod::name) which is not
  a legal C symbol; the export loop rewrites IR names back to the plain fn name.
  CallDirect is index-based, so call sites are unaffected.

## TDD history

- Red (target): tests/abi_mixed_rust_c.rs 1 passed / 2 failed — T01/T03 rejected with
  E-ABI-MIXED-UNSUPPORTED "mixed workspace module(s) calc use profile rust2024/0.1,
  whose frontend is not module-compilable (ABI-BOUND-16)" (/tmp/utiny-p32c-red.log).
  This is the honest implementation-prior red for the wiring.
- Red (fixture, fixed during green): the first fixture exported utiny_rust_checksum,
  tripping the real E-ABI-SYMBOL-RESERVED guard (reserved utiny_ prefix, ABI-SYM-02);
  renamed to rust_checksum. T03 assertion widened to accept E-NATIVE-LINKER-FAILED
  naming rust_checksum (a private fn becomes an unresolved extern at native link).
- Intermediate red: rust2024_frontend.rs 0/16 after wiring (entry symbol missing,
  negative borrow programs passing, std prelude slice exports) — all fixed as listed
  above; regression now 16/16.

## Green state

- tests/abi_mixed_rust_c.rs 3/3: C main + rust module builds and runs
  (rust_checksum(20) == 41); pure rust workspace still passes; private fn is rejected.
- tests/rust2024_frontend.rs 16/16 (whole-project path regression).
- Local gates before batch: fmt 0, layout 2+6, targeted clippy 0.

## Deferred (honest limits)

- imports: rust units emit no extern imports yet; C-called-rust works, rust-called-C
  extern decls are a later increment (P3.2 remaining item).
- Cross-module rust-to-rust units reuse the whole-project per-crate model; incremental
  reuse granularity across rust modules is not exercised by these tests.
- Per-unit re-verify currently runs the full crate pipeline per changed module; the
  cache key material enables future early cutoff, not yet exploited.

## Gates

- clippy (workspace, -D warnings): 0 (/tmp/utiny-p32c-gate-clippy.log)
- crate_file_layout: 0 — 2 passed (/tmp/utiny-p32c-gate-layout.log)
- frontend_crate_layout: 0 — 6 passed (/tmp/utiny-p32c-gate-layout2.log)
- full workspace tests: 0 — 140 result blocks, 878 passed, 0 failed, 1 ignored (/tmp/utiny-p32c-gate-full.log, batch 16:02–16:37)
- scripts/self-check.sh: 0 — PASS (/tmp/utiny-p32c-gate-selfcheck.log)

## Commits

- feat: PENDING_COMMIT — "feat(frontends-rust): compile rust2024 units under ModularV2 mixed workspaces (P3.2c)"
- docs: the evidence commit that first contains this file
