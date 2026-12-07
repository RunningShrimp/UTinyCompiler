# ADR-018 Phase 3 · P3.1c utiny_abi.h generation and the String/Slice boundary correction

- Date: 2026-12-07
- Branch: refactor/driver-process-launcher
- Base HEAD: 89ab51b (P3.1b extension attributes)
- Code: crates/utiny-backend/src/abi_header.rs, crates/utiny-backend/src/abi_header/render.rs,
  crates/utiny-ir/src/v2/linker/abi_boundary.rs, crates/utiny-driver/src/diagnostics/abi.rs
- Tests: tests/abi_header.rs (new, 8 tests), tests/abi_boundary.rs (fixtures corrected)

## Why

SPEC-ABI-001 section 4.6 requires the ABI boundary to be published as a generated C header,
and ABI-LAYOUT-08 requires that header to be byte-deterministic for the same module. A C or C++
caller cannot link against an utiny module without a declaration whose spelling matches the
calling convention this project already emits.

While preparing the header the existing boundary checker from P3.1a turned out to contradict the
same spec, so this unit corrects it in the same change: publishing utiny_string by value is
pointless if the checker refuses to link a String parameter.

## The correction (a P3.1a conclusion is voided)

Voided statement, recorded so that no later work reuses it: "String and Slice are ABI-BOUND-10
runtime handles that must never cross the native boundary" (P3.1a evidence doc, and boundary
fixtures 02/03/08/09).

Cause: handle_escape matched TypeKind::String and TypeKind::Slice directly. That is wrong on
three counts in SPEC-ABI-001 draft.2:

- section 4.2 defines String as the 16-byte ABI-stable by-value pair { const char *ptr; uint64_t len; }
  and section 4.6 puts utiny_string into the generated header;
- BOUND-10 lists Map, Chan, Interface, closure, DynValue, Rc and RefCell, not String and Slice;
- SLICE-02 forbids the 24-byte utiny_slice by value until the 16-byte {ptr, len} shim exists, and
  that is a representation gap, not a handle escape.

Replacement rules now in the checker:

- String passed or returned by value links; a pointer to a String is an opaque void *;
- a Slice passed or returned by value is rejected with E-ABI-TYPE-UNSUPPORTED (SLICE-02 wording)
  at link:abi:slice:<symbol>:p<idx> or :r<idx>;
- Map, Chan, Interface, closure Func, DynValue, Rc and RefCell still yield E-ABI-HANDLE-ESCAPE,
  including when nested behind pointers, arrays, struct fields, unions, named types or tagged
  enum payloads;
- the E-ABI-HANDLE-ESCAPE and E-ABI-TYPE-UNSUPPORTED ExplainRule texts were updated accordingly.

Red evidence: the corrected tests/abi_boundary.rs run against the old checker at HEAD 89ab51b in
a detached worktree. 7 passed, 3 failed:

- test_abi_boundary_02_string_is_abi_text_and_links: E-ABI-HANDLE-ESCAPE for parameter 0 and
  return value 0 of utiny_ext_str (help text still said "String ... never cross the native boundary");
- test_abi_boundary_03_slice_by_value_is_rejected_by_slice_02: got E-ABI-HANDLE-ESCAPE where
  E-ABI-TYPE-UNSUPPORTED (SLICE-02) is required;
- test_abi_boundary_08_pointer_to_string_links: E-ABI-HANDLE-ESCAPE for utiny_ext_ptr parameter 0.

Log: /tmp/utiny-p31c-red.txt. Green after the correction: cargo test --test abi_boundary ->
10 passed, 0 failed.

## The header generator

crates/utiny-backend/src/abi_header.rs validates a verified module and renders the header through
crates/utiny-backend/src/abi_header/render.rs. Public entry point:

    pub fn emit_abi_header(module: &VerifiedModuleIrV2) -> DiagnosticResult<String>

Surface emitted for each public export, sorted by symbol:

| utiny type | C spelling |
| --- | --- |
| Bool | bool |
| Int I8/I16/I32/I64 | int8_t/int16_t/int32_t/int64_t |
| Int unsigned | uint8_t/uint16_t/uint32_t/uint64_t |
| Float F32/F64 | float/double |
| Complex F32/F64 | float _Complex / double _Complex |
| String | utiny_string (by value, 16 bytes) |
| Pointer | void * |
| plain Func (non-closure) | generated typedef utiny_fn_<16 hex> |
| Unit result | void |

The preamble is fixed text: doctest comment naming ABI_ID and ABI_VERSION, include guard
UTINY_ABI_H, stdbool.h and stdint.h, an extern "C" guard, and the two ABI typedefs from
SPEC-ABI-001 section 4.6. Function pointer types get one typedef per distinct signature, named
utiny_fn_ plus the first 16 hex digits of the same digest the type table uses.

Determinism (ABI-LAYOUT-08) holds by construction: exports are sorted by symbol, typedefs by
generated name, no timestamps, no module ids, no hash of the module beyond type shapes. Test 03
builds two modules with reversed export order and asserts byte equality; test 01 freezes the exact
bytes of a one-export header.

Rejections, with existing diagnostic codes and ExplainRules:

| condition | code |
| --- | --- |
| symbol not [A-Za-z_][A-Za-z0-9_]* or longer than 255 | E-ABI-SYMBOL-INVALID (ABI-SYM-01) |
| two public exports share a symbol | E-ABI-SYMBOL-INVALID ("exported twice", ABI-SYM-06) |
| Slice by value | E-ABI-TYPE-UNSUPPORTED (SLICE-02) |
| TaggedEnum by value, Unit parameter, multi-value result | E-ABI-TYPE-UNSUPPORTED |
| Struct/Union/Array by value | E-ABI-CC-UNSUPPORTED |
| Map/Chan/Interface/closure/DynValue/Rc/RefCell | E-ABI-HANDLE-ESCAPE |

Private exports (is_public false) are omitted, matching the InterfaceDigest rule.

## Red to green

The header is new functionality, so at the parent commit the test target does not even compile
(the API does not exist). The behavioral red for this unit is the boundary correction above; the
header tests are specification-frozen instead: exact golden bytes, canonical ordering, rejection
codes, and a clang -std=c11 -fsyntax-only syntax check (skipped if clang is absent).

Two first-run failures were test and rendering gaps, not spec gaps:

1. the typedef was rendered as typedef int32_t (int32_t, int32_t) (*utiny_fn_...); the conventional
   and intended spelling is typedef int32_t (*utiny_fn_...)(int32_t, int32_t); the renderer now
   composes return type, pointer name and argument list separately;
2. the duplicate-symbol fixture gave both functions the same IR function name, which the IR
   verifier rejects earlier ("function names must be unique"); fixture functions are now named
   f<index>_<symbol> while ExportFunc keeps the repeated symbol.

Green: cargo test --locked -p utiny-compiler --test abi_header -> 8 passed, 0 failed.

## Focused suites

- abi_boundary 10 passed
- abi_header 8 passed
- native_p31b_abi_cc_attrs 3 passed
- native_m4_cli_target 12 passed
- backend_spi_contract 9 passed
- crate_file_layout 2 passed, frontend_crate_layout 6 passed
- cargo fmt --all -- --check exit 0
- cargo clippy -p utiny-backend -p utiny-ir -p utiny-compiler --all-targets -- -D warnings exit 0

## Full gates

Run on this tree at 2026-12-07 23:17-23:30 (base HEAD 89ab51b):

- cargo test --locked --workspace --all-targets: exit 0, 95 "test result: ok" blocks,
  649 passed, 0 failed, 1 ignored (the pre-existing cpp20 std::vector ignore). Log:
  /tmp/utiny-full-p31c.log
- cargo fmt --all -- --check: exit 0
- cargo clippy --locked -p utiny-backend -p utiny-ir -p utiny-compiler --all-targets -- -D warnings:
  exit 0
- cargo test --test crate_file_layout: 2 passed; --test frontend_crate_layout: 6 passed
- bash scripts/self-check.sh: PASS (documentation and pure diagnostic-json schema checks)
- R1 docs/INSTANCE.md gate grep: exit 0; R5 Cargo.toml/Cargo.lock untouched; R6 22 UNKNOWN lines

The ignored test is tests/lir_p2_1b_slice.rs test_lir_p2_1b_04_cpp20_vector_lowers, whose ignore
reason mentions MakeClosure lowering; that reason is now stale and the ignore is tracked separately.

## Boundaries

- The header covers exports only. Imports already appear as attributed declare lines in emitted
  LLVM IR, so they are not repeated here.
- By-value aggregates are rejected because struct definitions and byval/sret emission are not
  implemented yet; this keeps the header free of layout claims that clang might lower differently.
- A by-value Slice stays rejected until the SLICE-02 16-byte shim lands, although the utiny_slice
  typedef is emitted so the ABI text exists.
- float _Complex / double _Complex are C spellings; C++ callers must adapt (std::complex is not
  layout-guaranteed by utiny.abi.v1). Recorded as a boundary, not a promise.
- Reserved symbol prefixes (ABI-SYM-02: utiny_, utiny_rt_, llvm.) are not enforced, matching the
  boundary checker, so existing utiny_ext_* fixtures keep linking.
- Manifest v2 (SPEC-ABI-001 section 7.5) remains blocked on the section 15 DECISION-2 M0 approval;
  the generator reads a verified module directly and needs no manifest change.
