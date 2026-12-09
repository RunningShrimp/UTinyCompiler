# P5.1h — wasm32 small-aggregate scalarization

Date: 2026-12-09
Baseline: ee8c9f8 (P5.1g)
Scope: crates/utiny-backend/src/codegen/abi_aggregate/{mod.rs, register_class.rs}, tests/native_p51h_wasm_abi_interop.rs, tests/native_p51c_wasm32.rs

## Goal and scope

P5.1c routed every wasm32 aggregate through memory (sret for results, byval
for inputs). Real interop against clang wasm32 shows a measured rule instead:
a single-field struct whose field fills exactly one scalar slot crosses as
that plain scalar. P5.1h implements the measured rule and supersedes the
P5.1c routing claim (marked in place per the standing invalidation rule).

## Measured shapes (Homebrew clang 23.1.5, --target=wasm32-unknown-unknown, -O0, probes 1-4)

- Results: {char} -> i8, {short} -> i16, {int}/{long(wasm32 4B)} -> i32,
  {float} -> float, {double} -> double.
- Inputs: {char} -> (i8), {short} -> (i16), {int} -> (i32), {float} ->
  (float), {double} -> (double).
- Not scalarized: {char,char,char} (3B) -> sret align 1 / byval align 1;
  {float,float} (8B) -> sret align 4 / byval align 4; {int,int} (8B),
  {long long} 8B/16B, 12B and 24B structs -> sret / byval align 4.
- The rule is single-field plus exact scalar slot fill: multi-field and
  odd-sized aggregates keep crossing through memory.

## Implementation

- crates/utiny-backend/src/codegen/abi_aggregate/mod.rs adds
  wasm_scalar_llvm(table, ty): returns the scalar LLVM spelling when the
  aggregate is a single-field struct whose lone field is an integer of
  width 1/2/4/8 or a float/double and the struct size equals the field
  width. extern_sig consults it in three places: the wasm sret predicate
  (scalarized results skip sret), the wasm input arm (scalarized inputs
  cross as ArgAbi::Split of one offset-0 chunk instead of byval), and the
  result arm (scalarized results return RetAbi::Coerced of the scalar
  spelling).
- register_class.rs keeps its WasmAbi arms unreachable: scalarized
  aggregates are routed before register_aggregate and everything else
  crosses through memory.

## TDD history

- Red: tests/native_p51h_wasm_abi_interop.rs pins the scalar shapes
  (declare/call i32 for a 4-byte {i32} input, bare i32 declare for the
  4-byte result constructor) plus a control group asserting the larger
  S12/S24 aggregates keep byval/sret. First red run: 1 passed / 3 failed
  (fixture type mismatch, S12 fields typed i64 instead of i32). Second red
  run: target red 2 failed (T01/T02 shape pins) with T03 control green.
- Green: after the wasm_scalar_llvm routing, p51h 4/4 (T04 e2e runs behind
  the toolchain-availability gate below) and p51c 6/6.
- Superseded claim: tests/native_p51c_wasm32.rs T06 asserted the old
  every-aggregate-crosses-memory rule (including a negative pin forbidding
  "declare void @utiny_ext_put_s4(i32, i64)"). The test is rewritten as
  test_native_p51c_06_wasm32_aggregates_cross_byval_sret_or_scalar with the
  invalidation reason in its header comment: the 4-byte {i32} S4 now
  crosses as plain i32 while S24 keeps byval/sret.

## Known limitations

- End-to-end wasm linking (p51g T01-T04, p51h T04, p51c T03 success branch)
  is behind a toolchain-availability gate: Homebrew llvm 23 split lld into a
  separate formula and wasm-ld is currently absent (two installation
  attempts were not approved). The skip path keeps the suites green without
  hiding the gap.
- Union and array aggregates are not scalarized (conservative: they keep
  crossing through memory; clang scalarizes single-field unions the same
  way, deferred until a consumer needs it).

## Gates

- clippy (workspace, -D warnings): exit 0 (/tmp/utiny-p51h-gate-clippy.log)
- crate_file_layout: exit 0, 2 passed (/tmp/utiny-p51h-gate-layout.log)
- frontend_crate_layout: exit 0, 6 passed (/tmp/utiny-p51h-gate-layout2.log)
- full workspace suite: exit 0, 139 result blocks / 875 passed / 0 failed / 1 ignored (/tmp/utiny-p51h-gate-full.log)
- self-check: PASS (/tmp/utiny-p51h-gate-selfcheck.log)

## Commits

- feat: a4b993f feat(wasm32): scalarize single-field wasm32 aggregates in extern signatures (P5.1h)
- docs: the evidence commit that first contains this file
