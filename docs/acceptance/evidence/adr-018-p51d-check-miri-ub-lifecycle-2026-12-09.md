# P5.1d — check --miri heap lifecycle UB attribution (ADR-018 Phase 5, pillar 2 increment)

Date: 2026-12-09 · Base: ea30dd4 (P5.1c) · SPEC: ADR-018 §5 "utiny check --miri full-lifecycle UB tracing (alloc -> free -> use)"

## Goal and contracts

1. `utiny check --miri` rejects heap use-after-free (`E-UB-USE-AFTER-FREE`) and double-free
   (`E-UB-DOUBLE-FREE`) that plain `check` accepts, with a primary source span on the
   offending instruction when one exists.
2. Plain `check` output is unchanged: no `E-UB-*` codes outside miri mode (ADR wording keeps
   the gate behind `--miri`, not in the unconditional verify path).
3. Both codes have `--explain` rules (m3 feedback-quality contract).

## Implementation

- Kernel: `crates/utiny-ir/src/v2/verify/ub_lifetime/` (new; `mod.rs` 159, `errors.rs` 45,
  `trace.rs` 231). Site-aware replay: every `HeapAllocAt` mints an allocation site; locals and
  the value stack carry `Option<site>`; a `BTreeSet` of definitely-freed sites drives both
  findings. Definite-only merge keeps the pass false-positive free. `PtrToPtr` casts preserve
  the allocation identity (implicit `void*` widening on `free` must not lose the site);
  every other cast mode still drops provenance instead of guessing. Exported as
  `utiny_ir::v2::check_module_undefined_behavior(&VerifiedModuleIrV2)`.
- Driver: `Session::check_miri` (`crates/utiny-driver/src/session.rs:198`) runs the plain
  check first (early return when it already fails), then walks every verified module via the
  new `Cache::for_each_verified_module_v2` accessor (`cache/trim_disk_fn.rs`; `modules_v3`
  is `pub(super)`).
- CLI: `utiny check --miri` (`crates/utiny-cli/src/check_build.rs`; duplicate flag is a usage
  error, exit 2; usage line updated in `command_line.rs`).
- Explain rules: `crates/utiny-driver/src/diagnostics/ub.rs` (`E-UB-USE-AFTER-FREE`,
  `E-UB-DOUBLE-FREE`; category project_config, stage project_input), hooked into
  `core_explain_registry()`.

## TDD red -> green

Red chain (all real): E0432 unresolved import (kernel missing) -> E0599 no method
`check_miri` -> fixture failures (malloc/free unresolved with stdlib off; ABI-VER-03
signature mismatch with stdlib on) -> provider module `src/libc.c` (matching `int *`
signatures, no cast instructions) -> IR dump exposed the root cause: the C frontend emits an
implicit `CastAt{PtrToPtr}` on the `free(void*)` argument, and the depth-preserving
generic-effect branch erased the whole tracked stack, so `free` saw no site and nothing was
marked freed -> kernel `PtrToPtr` arm -> driver T01 demanded the primary span, constructors
threaded `inst.source` -> clippy needless_borrow x3, ptr_arg.

Green: `tests/p51d_ub_lifecycle.rs` 3/3 (kernel UAF / double-free / clean),
`crates/utiny-driver/tests/p51d_check_miri.rs` 3/3 (plain accepts + miri flags UAF with
primary span and "allocation site" message; double-free; clean),
`crates/utiny-cli/tests/p51d_check_miri_cli.rs` 4/4 (`--miri` exit 1 with code, plain exit 0,
`--explain`, duplicate `--miri` exit 2). Targeted clippy 0, fmt check 0.

## Gates

- clippy (workspace): PASS (exit 0, `cargo clippy --locked --workspace --all-targets -- -D warnings`, /tmp/utiny-p51d-gate-clippy.log)
- layout (crate_file_layout + frontend_crate_layout): PASS (2 passed + 6 passed, /tmp/utiny-p51d-gate-layout.log)
- full suite: PASS (137 result blocks, 858 passed / 0 failed / 1 ignored, /tmp/utiny-p51d-gate-full.log)
- self-check: PASS (bash scripts/self-check.sh, /tmp/utiny-p51d-gate-selfcheck.log)

## Commits

- feat: e4182f0 (feat(check): trace heap UB lifetimes under check --miri (P5.1d))
- docs: the evidence commit that first contains this file

## Notes and deferred scope

- The extern-call release path (`free()` via `CallExtern`) carries no IR source span, so its
  `E-UB-DOUBLE-FREE` keeps `primary: None`; direct `HeapFreeAt`/`LoadPtrAt`/`StorePtrAt`
  findings always carry the instruction span. Message text names the allocation site and the
  enclosing function either way.
- Scope held to the two heap codes (ADR pillar-2 increment). Non-heap UB (uninitialized reads,
  dangling stack provenance) and cross-module global tracking remain future increments.
