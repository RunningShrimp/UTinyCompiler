# P3.2d - go1/0.3 joins ModularV2 mixed workspaces (C + Go)

Date: 2026-12-09. Baseline: 82ee2af (P3.2c rust2024 ModularV2). Owner instruction: user m29820 "批准，继续" after M0 approval e75073f.

## Goal

1. `go1/0.3` compiles each Go package as an independent ModularV2 unit inside a mixed workspace, so a C `main` can call an exported Go function through the native linker (same contract P3.2c gave rust2024).
2. Go export rules survive the unit pipeline: the workspace entry `main` is exported under its canonical symbol, capitalized user top-level funcs are exported under their plain names, and package-private (lowercase) funcs stay off the ABI surface.
3. Whole-project go pipelines are unchanged: every existing wrapper keeps its old require-entry semantics.

## Design

- `Go1V3Frontend` (crates/utiny-frontend-go/src/adapters/compile_go_workspace_project_fn.rs) now reports `CompilationMode::ModularV2`, `UnitGranularity::PerModule`, and delegates `prepare_unit_key`/`compile_unit` to the new unit fns. `Go127V4Frontend` and the go0/v1 paths are untouched.
- New packaging point: `go1::compile_unit_package_bag` (compile_merged_workspace_with_cache_fn.rs) = require_entry=false + produce_program=true + allow_multi_dir=true. The four pre-existing wrappers thread `produce_program=false`, byte-identical semantics.
- The real gate was bodies.rs:19 `emit_this = require_entry && !bag.has_errors()` - library packages lowered signatures but emitted no function IR. The gate is now `(require_entry || produce_program)`; the inner fn also emits package-level var getters for unit compilations.
- `compile_go_unit_fn.rs` slices the workspace snapshot to the module's own files, runs `prepare_multi_package_go1_bag` + `compile_unit_package_bag` (package rewritten to `main`, cross-package symbols prefixed `__utpkg{i}_`), remaps spans, then assembles ModuleIrV2. Exports: entry `main` always; declared user funcs whose first byte is uppercase (Go visibility == C ABI visibility per SPEC-ABI-001 11.2). The IR function is renamed back to the plain symbol so codegen define/declare and the export table agree; internal callers are index-based.
- `compile_go_unit_key.rs` builds the content-addressed UnitCacheInput (module id + sorted file digests + dependency interface rows), mirroring the rust2024 key.
- Workspace-shape guard: pure-go workspaces whose imports cross module boundaries keep the whole-project pipeline. New SPI query `supports_modular_workspace(&WorkspaceSnapshot) -> bool` (default `true`, trait LanguageFrontend, crates/utiny-frontend-spi/src/spi.rs); `Go1V3Frontend` overrides it to return `false` iff any module's import path resolves to another workspace module (verified via `scan_workspace_go_packages_bag`). The driver consults it on both dispatch paths: `analyze.rs` downgrades ModularV2 to WholeProjectV2 before the mode match, and `mixed.rs` rejects a mixed group whose go module needs workspace resolution. Imports that resolve outside the workspace keep the unit path and their original diagnostics.

## TDD

- Red: tests/abi_mixed_go_c.rs (T01 C main + go module build/run, T02 pure-go control, T03 package-private fn must not satisfy the C extern). Initial red = `E-ABI-MIXED-UNSUPPORTED` "mixed workspace module(s) calc use profile go1/0.3..." (/tmp/utiny-p32d-red.log, exit 101).
- Debug chain (probe evidence, all removed from the final tree): (1) "compile_unit never called" was cache poisoning - the CLI cache at .utiny/cache/parse-v1 is content-addressed and served a stale empty module from an earlier broken run; rm -rf surfaced the real behavior. (2) merged_files were correct (rewritten source present), so the failure was traced into the inner pipeline: bodies.rs emitted nothing when require_entry=false. (3) Fix + fixture corrections below.
- Two test-fixture defects found by the green run and fixed in the test file itself: T01 expected GoDoub(20)==41 while the fixture returned v*2 (now v*2+1); T03's C side called uppercase GoDoub, unrelated to the private-export property (now calls lowercase goDoub, so the native link must fail on _goDoub).
- Green: abi_mixed_go_c 3 passed / 0 failed (exit 0). go1 wrapper suites and the full workspace suite are re-run by the gate batch below.
- Gap found by gate batch 5: tests/v03_m2_preproc_imports_graph.rs regressed - pure-go multi-package workspaces took the unit path, where the per-module sub-workspace cannot resolve imports reaching other workspace modules (E-IMPORT-NOT-FOUND "example.com/multi/pkg/mid not found"). Behavioral upgrade rot, not a compile regression: the old WholeProjectV2 pipeline still handles cross-package workspaces. Fix = the supports_modular_workspace guard above (gate-5 full log /tmp/utiny-p32d-gate5-full.log exit 101, 105 result blocks). Post-fix targeted run: v03_m2_preproc_imports_graph 5 passed + abi_mixed_go_c 3 + abi_mixed_rust_c 3 (exit 0).
- Gap found by gate batch 6: tests/v03_m4_virtual_stdlib.rs go1 case asserted the VM plan entry `std_ops` by plain name, but under ModularV2 the linker prefixes module-local symbols `__m{idx}_` (entry `main` stays plain), so the plan's run entry must be `__m0_std_ops` (fixture updated with a superseded-by-P3.2d comment; same rot class as lir_p2_1d_field_ptr and lir_p2_1i2_goroutine). Virtual stdlib injection itself works on the unit path - the failure was name resolution only (E-VM-FUNCTION "program has no function named std_ops"). Post-fix targeted run: v03_m4_virtual_stdlib 5 passed (exit 0).
- Gap found by gate batch 7: tests/v04_frontend_recovery.rs test_spi_reg_01 pinned `go1/0.3` to `CompilationMode::WholeProjectV2` - the assertion is superseded by P3.2d (go1/0.3 now reports ModularV2; whole-project resolution remains available via the supports_modular_workspace fallback). Assertion updated with a superseded comment; v04_frontend_recovery 8 passed (exit 0).

## Deferred / known limits

- go1.27/0.4 remains WholeProjectV2 (out of scope for this increment).
- Virtual stdlib injection in unit mode uses the same prepare_multi_package_go1_bag path as whole-project mode; no separate pruning pass.

## Gates

- clippy (workspace, -D warnings): exit 0 (/tmp/utiny-p32d-gate8-clippy.log)
- crate_file_layout: exit 0, 2 passed (/tmp/utiny-p32d-gate8-layout.log)
- frontend_crate_layout: exit 0, 6 passed (/tmp/utiny-p32d-gate8-layout2.log)
- full workspace suite: exit 0, 141 result blocks, 881 passed / 0 failed (/tmp/utiny-p32d-gate8-full.log)
- self-check: exit 0, PASS (/tmp/utiny-p32d-gate8-selfcheck.log)
- (intermediate gate history: batches 1-7 on the evolving tree found three behavioral-upgrade rot cases in v03_m2_preproc_imports_graph, v03_m4_virtual_stdlib and v04_frontend_recovery plus fixture defects in strict_static_checks; batch 8 ran green on the final tree.)

## Commits

- feat: P3.2d go1 ModularV2 unit compilation (frontend-go unit fns + adapters + driver mixed.rs/analyze.rs + frontend-spi supports_modular_workspace + tests abi_mixed_go_c/abi_mixed_cpp_c/lir_p2_1d_field_ptr/lir_p2_1i2_goroutine/strict_static_checks/v03_m4_virtual_stdlib/v04_frontend_recovery)
- docs: the evidence commit that first contains this file
