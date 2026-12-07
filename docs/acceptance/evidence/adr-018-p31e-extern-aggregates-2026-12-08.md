# ADR-018 P3.1e: aggregate arguments and results at the native boundary

Date: 2026-12-08. Branch refactor/driver-process-launcher, base HEAD f6b584d (P3.1d).
Supersedes one P3.1a conclusion: the boundary checker no longer rejects aggregate
results above 16 bytes (see "Boundary rule correction" below).

## Why

SPEC-ABI-001 draft.2 section 5 (ABI-CC-03/05) requires the measured C calling
convention for aggregates: results above 16 bytes travel through a hidden sret
pointer and the callee returns void; large aggregate inputs travel as a pointer.
Before this unit the backend emitted both sides as first-class LLVM aggregates
and the linker boundary checker rejected every aggregate result above 16 bytes
with E-ABI-CC-UNSUPPORTED. The clang baseline recorded in
docs/acceptance/evidence/abi-clang-baseline-2026-12-07.md measured the truth:

- 24-byte struct result: sret(%struct.S24) align 8 on aarch64-apple-darwin and
  x86_64-unknown-linux-gnu, callee returns void.
- 24-byte struct parameter: x86_64 byval(%struct.S24) align 8, AAPCS64 a bare
  ptr with no attribute.
- 8-byte struct and 8-byte union: register class (i64), unchanged.

## What changed

New crates/utiny-backend/src/codegen/abi_aggregate.rs (about 110 lines):

- sret_result(table, results) returns the single aggregate result above
  BY_VALUE_LIMIT = 16 bytes (Struct/Union/Array after unwrap_named).
- large_param(table, ty) is true for the same shapes.
- ExternSig { sret, sret_llvm, ret, params, pointer, byval_attr } plus
  extern_sig(table, triple, params, results) produces one ABI spelling that
  both the declare line and the call site consume, so the two can never drift.
- Declare spelling: hidden "ptr sret(<llvm>) align 8" first, then per
  parameter "ptr byval(<llvm>) align 8" on x86_64 or plain "ptr" on AAPCS64,
  or the abi_cc attributed value spelling; return void under sret, otherwise
  the abi_cc::ret_decl spelling.

Wiring:

- crates/utiny-backend/src/codegen.rs: mod abi_aggregate.
- crates/utiny-backend/src/codegen/emit_result.rs: both declare loops
  (emit_program extern_imports, emit_module imports) now call extern_sig; the
  per-loop TyLower and abi_cc code is gone.
- crates/utiny-backend/src/codegen/emit_inst/call.rs CallExtern: the caller
  allocas an sret slot, passes it first, emits "call void", then loads the
  aggregate and pushes one value; large aggregate arguments are stored to a
  slot and passed as ptr/byval ptr.

Boundary rule correction (the P3.1a conclusion that is voided):

- crates/utiny-ir/src/v2/linker/abi_boundary.rs no longer rejects an aggregate
  result above 16 bytes; BY_VALUE_AGGREGATE_LIMIT and aggregate_size are
  removed and the module doc says sret is lowered by the backend.
- tests/abi_boundary.rs fixture 06 changed from
  test_abi_boundary_06_large_aggregate_result_is_rejected to
  test_abi_boundary_06_large_aggregate_result_links.
- Reason for the reversal: the P3.1a rule encoded "sret is not implemented",
  which stopped being true in this unit. Keeping the rejection would have made
  a legal C signature impossible to link.
- Consequence left in place: E-ABI-CC-UNSUPPORTED still guards the export and
  header direction (emit_abi_header cannot express sret yet), so the code and
  its ExplainRule stay registered.

## Red to green

New tests/native_p31e_extern_aggregates.rs (3 tests) builds one hand-written
minilang/0.1 ModuleIrV2 with imports utiny_ext_s24(i64) -> S24 and
utiny_ext_put_s24(S24, i64) -> unit and asserts the emitted module text.

Red before the change (/tmp/utiny-p31e-red.txt): 1 passed, 2 failed. The IR
still said "declare {i64, i64, i64} @utiny_ext_s24(i64)" and
"declare void @utiny_ext_put_s24({i64, i64, i64}, i64)" and the calls passed
the aggregate by value; the sret and byval needles were missing
(tests/native_p31e_extern_aggregates.rs:175 and :191).

Green after the change: 3 passed. Emitted SysV IR:

```llvm
declare void @utiny_ext_s24(ptr sret({i64, i64, i64}) align 8, i64)
declare void @utiny_ext_put_s24(ptr byval({i64, i64, i64}) align 8, i64)
  %v3 = alloca {i64, i64, i64}, align 8
  store {i64, i64, i64} %v2, ptr %v3, align 8
  call void @utiny_ext_put_s24(ptr byval({i64, i64, i64}) align 8 %v3, i64 9)
  %v4 = alloca {i64, i64, i64}, align 8
  call void @utiny_ext_s24(ptr sret({i64, i64, i64}) align 8 %v4, i64 4)
  %v5 = load {i64, i64, i64}, ptr %v4
```

AAPCS64 emits "declare void @utiny_ext_put_s24(ptr, i64)" and
"call void @utiny_ext_put_s24(ptr " with no byval anywhere, matching the
measured baseline. Test 03 hands the SysV text to clang -x ir -c and asserts
that an object file appears, so the spelling is accepted by the real toolchain.

## Focused suites

- tests/native_p31e_extern_aggregates.rs: 3 passed.
- tests/abi_boundary.rs: 10 passed.
- tests/abi_header.rs: 8 passed (large exports still rejected there).
- tests/abi_target_identity.rs: 8 passed.
- cargo fmt --all -- --check: clean.
- cargo clippy --locked --workspace --all-targets -- -D warnings: clean.

## Full gates

Run 2026-12-08, base HEAD f6b584d, label p31e-extern-aggregates.

- cargo build --locked --workspace: exit 0.
- cargo test --locked --workspace --all-targets: exit 0, 97 result blocks,
  659 passed, 0 failed, 1 ignored (/tmp/utiny-full-p31e.log).
  The one ignore is tests/lir_p2_1b_slice.rs test_lir_p2_1b_04, unrelated.
- cargo fmt --all -- --check: exit 0.
- cargo clippy --locked --workspace --all-targets -- -D warnings: exit 0.
- tests/crate_file_layout: 2 passed.
- tests/frontend_crate_layout: 6 passed.
- bash scripts/self-check.sh: PASS.

## Boundaries and DAG position

- Shapes at or below 16 bytes keep the LLVM aggregate by value. clang coerces
  such aggregates to one or two integers (8-byte struct -> i64, 16-byte
  aligned(16) -> i128/i64), so the register class matches but the LLVM type
  differs. Recorded as an approximation, not parity.
- AAPCS64 passes a large aggregate as a bare pointer with no attribute, as
  measured; SysV gets byval. Both are now emitted.
- Only the native-extern boundary uses this lowering. Module-internal direct
  calls keep the existing aggregate passing.
- Export headers still reject large aggregate results
  (E-ABI-CC-UNSUPPORTED in emit_abi_header) because a C prototype cannot
  express the hidden pointer.
- Alignment beyond 8 in the sret/byval slot is not modelled; the measured
  fixtures are align 8.
- Runtime helper declares, spawn stubs and dynamic-call dispatchers are
  unchanged.
- DAG: Phase 3 P3.1e closes the ABI-CC-03/05 gap that P3.1a explicitly left
  open. Next: P3.2 mixed-language projects and the remaining Phase 3 surface.
