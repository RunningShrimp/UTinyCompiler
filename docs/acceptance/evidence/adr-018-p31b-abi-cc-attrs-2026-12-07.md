# P3.1b — ABI-CC-02 extension attributes in the llvm-ir backend

Date: 2026-12-07
Branch: refactor/driver-process-launcher
Base commit: 3c5ba89 (SPEC-ABI-001 draft.2)

## Why

SPEC-ABI-001 draft.2 (ABI-CC-02) requires every native signature to carry the
calling-convention attributes clang emits for the small integer types. The
clang baseline recorded in docs/acceptance/evidence/abi-clang-baseline-2026-12-07.md
measured them on both v1 target triples:

- signed char and signed short carry signext;
- unsigned char and unsigned short carry zeroext;
- _Bool carries zeroext i1;
- i32 and i64 carry nothing.

The same attribute set appears on a definition, on a declaration, and at every
call site. Until this unit the llvm-ir backend emitted plain i8/i16/i1 types, so
its signatures were not ABI-compatible with a C caller.

## What changed

New crates/utiny-backend/src/codegen/abi_cc.rs (41 lines), three helpers:

- ext_attr(table, ty) -> Option<&'static str>: Bool -> zeroext; Int { I8 | I16,
  signed } -> signext / zeroext; Enum { underlying } -> recursive on the
  underlying type; everything else None. Named types are resolved first.
- typed(table, ty, lowered) -> String: parameter position, lowered type followed
  by the attribute ("i8 signext %arg0").
- ret_decl(table, results, lowered) -> String: return position, attribute before
  the type ("signext i8"); reaches for the attribute only when the function has
  exactly one result.

Wiring, so that every place that spells a function type agrees:

- crates/utiny-backend/src/codegen.rs: mod abi_cc;
- crates/utiny-backend/src/codegen/emit_function.rs: define lines and the closure
  trampoline define plus its internal call;
- crates/utiny-backend/src/codegen/rt_str_fn.rs: direct calls, direct-call result
  handling and indirect (plain and closure) calls;
- crates/utiny-backend/src/codegen/emit_inst/call.rs: the CallExtern arm;
- crates/utiny-backend/src/codegen/emit_result.rs: the extern/import declare loop
  in emit_program and the import declare loop in emit_module;
- crates/utiny-backend/src/codegen/fn_ref_name.rs: the direct and indirect spawn
  stubs, including the call they emit.

Attribute placement is asymmetric in LLVM syntax and the first implementation got
it wrong: the return attribute belongs before the result type
("define signext i8 @f"), the parameter attribute after its type
("i8 signext %arg0"). A call is spelled "call signext i8 @f(i8 signext ...)".

## Red to green

Red, captured with the test written and the implementation absent
(/tmp/utiny-p31b-red.txt):

    cargo test --locked -p utiny-compiler --test native_p31b_abi_cc_attrs
    0 passed; 2 failed
    missing `define signext i8 @f_i8(i8 signext %arg0)` in emitted IR
      at tests/native_p31b_abi_cc_attrs.rs:91:9
    missing `call signext i8 @f_i8(i8 signext ` ...  at :108:9

Green after the implementation (crates/utiny-backend/src/codegen/abi_cc.rs and
the wiring above): 3 passed, 0 failed:

- test_p31b_01_definitions_carry_extension_attributes
- test_p31b_02_call_sites_carry_extension_attributes
- test_p31b_03_module_import_declare_carries_extension_attributes

Two harness facts surfaced while making the test red:

1. emit_program returns DiagnosticResult<String> directly; the legacy
   EmitResult wrapper has no .text field.
2. A whole-program Session::build resolves external symbols, so a fixture that
   declares "extern signed char utiny_ext_i8(signed char)" fails at link with
   E-LINK-UNRESOLVED-SYMBOL before any emission. The C fixture therefore calls
   only locally defined functions, and the declare path is covered by test 03,
   which builds a minilang/0.1 ModuleIrV2 by hand and calls emit_module.

The whole-program C path prefixes module functions with __m0_, so emitted names
read __m0_f_i8 and the call sites target that spelling; test 03 covers the
unprefixed import symbol path.

## Focused suites

All run by cargo test --locked -p utiny-compiler --test <target>, exit 0:

| target | tests |
| --- | --- |
| native_p31b_abi_cc_attrs | 3 passed |
| native_m4_cli_target (clang accepts the emitted IR through the CLI path) | 12 passed |
| native_m2_c_llvm_ir | 29 passed |
| native_m1_spi_toolchain | 16 passed |
| backend_spi_contract | 9 passed |
| backend_c11_emit | 2 passed |

## Full gates

Run 2026-12-07 22:52:52–23:04:54 at base HEAD 3c5ba89 with the working tree
carrying this unit (/tmp/utiny-p31b-gates.txt, /tmp/utiny-full-p31b.log):

- cargo fmt --all -- --check: exit 0
- cargo clippy --locked --workspace --all-targets -- -D warnings: exit 0
- cargo test --locked --workspace --all-targets: exit 0,
  94 result blocks, 641 passed, 0 failed, 1 ignored
  (the remaining ignore is tests/lir_p2_1b_slice.rs
  test_lir_p2_1b_04_cpp20_vector_lowers, reason text already stale)
- cargo test --test crate_file_layout: 2 passed
- cargo test --test frontend_crate_layout: 6 passed
- bash scripts/self-check.sh: PASS (both checks)

## Boundaries

- Only i8/i16/Bool (and enums over them) receive attributes; i32/i64 none, which
  matches the clang baseline for the two v1 targets.
- noundef is not emitted. draft.2 defines the required set as
  signext/zeroext/sret/byval/align and lets noundef be present or absent.
- sret, byval and align are still not emitted; ABI-CC-03/05 are enforced
  statically by the linker checker, not by codegen.
- Dynamic-call dispatch functions and itable thunks produced by
  emit_dyn_call_dispatch / emit_itables are not attributed yet.
- Hand-written runtime helper declares (rt_str_fn and the rt module) and builtin
  declarations are unchanged.

## DAG position

Phase 3 P3.1b (ABI-CC-02 attribute emission), following P3.1a (boundary checker,
target identity table, clang baseline) and the draft.2 spec amendment. Next in
the DAG: utiny_abi.h generation; manifest schema v2 stays blocked on the M0
approval recorded as DECISION-2 in SPEC-ABI-001 §15.
