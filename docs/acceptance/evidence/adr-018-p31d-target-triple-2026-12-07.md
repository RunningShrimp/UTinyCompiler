# ADR-018 Phase 3 · P3.1d — explicit `--target-triple` and ABI identity consumption

Date: 2026-12-07. Base commit: `a6dc55e` (P3.1c). Goal: ADR-018 DAG round 15.

## Why

`SPEC-ABI-001` §4.1 fixes `utiny.abi.v1` per target and §4.5 ABI-IDENT-06 says the
identity table is the single source of truth. Until this unit the table only existed
as data: `--target-triple` was absent from the CLI, the backend always queried the
host clang triple, and no `-target` argument ever reached clang. Cross compilation
(`x86_64-unknown-linux-gnu` objects from an Apple-silicon host) was therefore
impossible even though the ABI contract named the target.

## What changed

Identity data (`crates/utiny-core/src/abi.rs`):

- `SUPPORTED_TARGET_TRIPLES` = `["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"]`.
- `AbiCodegenProfile { triple, datalayout }` and `abi_codegen_profile(triple)`; the
  data layouts were measured with clang 21.0.0:
  `e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32` (arm64)
  and `e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128` (x86_64).

Plumbing (`None` keeps every existing host path byte-identical):

- `CodegenOptions.target_triple: Option<String>`; `Emitter::new` resolves the ABI
  profile and falls back to `target_triple_and_datalayout()` when unset.
- `NativeBuildRequest.target_triple` → `NativeBuildOptions.target_triple` →
  `ToolchainOptions.target_triple_override`.
- `ToolchainDriver` records whether the triple was explicit and adds
  `-target <triple>` to every clang invocation (IR→obj, C→obj, module emit,
  executable link, shared link, runtime archive compile, plus the llvm-ir codegen
  options) only in that case.
- `build_native_artifact_with_backend` rejects an unknown triple before backend
  dispatch with `E-ABI-TARGET-UNSUPPORTED`; the ExplainRule lives in
  `crates/utiny-driver/src/diagnostics/abi.rs` (stage `codegen`, category
  `project_config`).

CLI: `--target-triple TRIPLE` is documented in `USAGE`, parsed by
`split_native_flags`, and rejected with exit code 2 when used without
`--target native`.

## Red to green

Red (base `a6dc55e`, `/tmp/utiny-p31d-red.txt`):

- `cargo test --locked -p utiny-compiler --test native_p31d_target_triple`
  → 0 passed / 5 failed, RC=101.
- 01/04/05: "unknown argument: --target-triple"; 02: exit code 2 instead of 1;
  03: `error[E-DIAGNOSTIC-UNKNOWN]: unknown diagnostic code E-ABI-TARGET-UNSUPPORTED`.

Green (final tree): the same command → 5 passed, 0 failed
(`test_p31d_01_supported_triple_emits_llvm_ir`, `_02_unknown_triple_is_rejected`,
`_03_explain_covers_target_code`, `_04_requires_native_target`,
`_05_explicit_triple_reaches_clang`). `tests/abi_target_identity.rs` → 8 passed,
including the new contract-list and codegen-profile tests.

Test 05 proves the `-target` argument reaches clang for real: on an Apple-silicon
host, `--target-triple x86_64-unknown-linux-gnu --emit obj` produces an ELF object
(`7f 45 4c 46`), while the host triple produces Mach-O (`cf fa ed fe`).

## Focused suites

- `native_p31d_target_triple`: 5 passed.
- `abi_target_identity`: 8 passed.
- `native_m4_cli_target`: 12 passed (host builds unchanged and still accepted by clang).
- `native_m2_c_llvm_ir`: 29 passed (its debug-emit `CodegenOptions` literal now
  carries `target_triple: None`).
- `native_p31b_abi_cc_attrs`: 3 passed (attributes stay in front of the result type
  after the emitter change).

## Full gates

- `cargo test --locked --workspace --all-targets`: RC=0, 96 result blocks,
  656 passed, 0 failed, 1 ignored (`/tmp/utiny-full-p31d.log`).
- `cargo fmt --all -- --check`: RC=0.
- `cargo clippy --locked --workspace --all-targets -- -D warnings`: RC=0.
- `crate_file_layout`: 2 passed; `frontend_crate_layout`: 6 passed.
- `bash scripts/self-check.sh`: PASS (both checks).

## Boundaries

- The triple is a *code generation and clang* claim. Cross *linking* an executable
  for the other target still needs a matching linker/sysroot and is not exercised;
  only object emission is covered by test 05.
- `-target` is passed only when the user supplied a triple, so host builds keep the
  exact argv they had before (fingerprint and cached objects stay valid). The
  ToolchainDriver fingerprint still mixes in the resolved triple, so switching
  triples invalidates the cache as intended.
- ABI-IDENT-06 remains a two-target contract. Adding a target requires a new
  `abi_target` + `abi_codegen_profile` pair measured against clang, not a CLI change.
- The identity table still does not drive layout checks inside the compiler (sizes
  come from `TypeTable::size_of`); that stays on the P3.1a checker.

## DAG position

Phase 3 `utiny.abi.v1`: boundary verifier (P3.1a), attributes (P3.1b), header
generator (P3.1c), and now explicit target identity (P3.1d). Remaining: sret/byval/align
emission, then P3.2 mixed-language native projects. Phase 4/5 untouched.
