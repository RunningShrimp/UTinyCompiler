# ADR-018 P3.1f: generate utiny_abi.h through a CLI subcommand

Date: 2026-12-08. Branch refactor/driver-process-launcher, base HEAD 8e6a168 (P3.1e).

## Why

SPEC-ABI-001 section 10 listed TEST-ABI-LAYOUT-08 ("the same IR rendered twice
through utiny abi header --out must have equal SHA-256") as TODO, and section 13
listed both utiny abi header and utiny abi dump as TODO (P3.1). P3.2 mixed
language projects and the v2 manifest remain blocked on SPEC section 15
DECISION-2 (M0 approval), so the header command was the largest unblocked
Phase 3 item.

Before this unit the header generator existed as a library entry point
(utiny_backend::abi_header::emit_abi_header over one VerifiedModuleIrV2) with no
way to reach it from the CLI; a modular build produced verified modules inside
the driver but dropped them when it kept only the linked program.

## What changed

Backend (requested header text is now produced from a set of modules):

- crates/utiny-backend/src/abi_header/render.rs was split into pure rendering:
  render_header(typedefs, prototypes) keeps the previous single-module bytes
  exactly (preamble, UTINY_ABI_H guard, stdbool/stdint, extern "C", the
  utiny_string/utiny_slice typedefs, typedefs sorted by name, prototypes sorted
  by symbol, footer), plus typedef_line/prototype_line/fn_name helpers.
- New crates/utiny-backend/src/abi_header/modules.rs collects one module into
  HeaderParts { typedefs, prototypes } and merges a slice of modules in
  emit_abi_header_for_modules. A symbol exported by two modules is rejected as
  E-ABI-SYMBOL-INVALID naming ABI-SYM-06; typedefs dedupe by generated name;
  prototypes sort by symbol, so module order cannot change the bytes.
- crates/utiny-backend/src/abi_header.rs keeps emit_abi_header(module) as
  collect_module + render_header and exports emit_abi_header_for_modules.

Driver (verified modules become observable):

- crates/utiny-driver/src/outcomes.rs AnalysisOutcome gained
  pub(crate) modules: Vec<VerifiedModuleIrV2>; the modular arm of
  crates/utiny-driver/src/analyze.rs fills it from ModularCompileOutcome and the
  whole-project arms leave it empty.
- crates/utiny-driver/src/compile.rs threads the modules through both analyze
  functions (5-tuple), and crates/utiny-driver/src/artifact_io/temp_sequence.rs
  ignores the new element where it already ignored the program.
- New crates/utiny-driver/src/abi_header.rs: Session::abi_header(&ProjectInput)
  -> Result<String, DiagnosticReport>. It runs analysis without requiring a
  cache entry and reports E-ABI-HEADER-UNSUPPORTED (project_config) when the
  profile compiles as one whole program and therefore carries no per-module
  export list.

CLI:

- New crates/utiny-cli/src/abi_commands.rs: "utiny abi header
  (--manifest PATH | --root DIR | --compile-commands PATH) --out PATH". The
  subcommand word is matched explicitly ("expected abi header"), --out is
  required, the parent directory is created, and write failures surface as
  Error::Io (exit 1). Global --error-format continues to apply.
- crates/utiny-cli/src/command_line.rs: USAGE row, Error::Io, dispatch arm for
  Some("abi").

Diagnostics and spec:

- crates/utiny-driver/src/diagnostics/abi.rs: new ExplainRule for
  E-ABI-HEADER-UNSUPPORTED and a rewritten E-ABI-CC-UNSUPPORTED help. The old
  help said sret emission was not implemented, which stopped being true in
  P3.1e; that statement is voided here with the reason recorded in the planner
  and in SPEC-ABI-001 draft.3 section 16. The new wording covers forms the
  generated header cannot spell (for example by-value aggregates, which would
  need generated struct definitions).
- docs/specs/SPEC-ABI-001-utiny-abi-v1.md draft.3: status line, section 4.6
  comment, section 9 new code row, section 10 TEST-ABI-LAYOUT-08 status,
  section 13 TODO note, section 14.2 bullet, section 16 changelog row.
  docs/specs/README.md status follows.

## Red to green

- Red: cargo test --locked -p utiny-compiler --test abi_header_cli gave
  1 passed / 4 failed before CLI wiring; the four failures printed
  "unknown command or option: abi". Log: /tmp/utiny-p31f-red.txt. The
  missing---out test was accidentally green at that point because the usage
  text already mentioned --out, so the real red count is 4 of 5.
- Green: tests/abi_header 10 passed (including the two new multi-module tests)
  and tests/abi_header_cli 5 passed.
- One fixture correction was needed: c11/0.2 is a files-only profile, so its
  manifest must not carry the v3 stdlib field; the test helper now adds stdlib
  only for v3 profiles. This mirrors the manifest_loader rule recorded in the
  P2.1g notes.
- Determinism: test 02 runs the command twice to different paths and compares
  bytes; test 04 of tests/abi_header proves symbol order is canonical regardless
  of module order, so TEST-ABI-LAYOUT-08 holds for the generated text.

## Focused suites

- tests/abi_header 10 passed
- tests/abi_header_cli 5 passed
- tests/abi_boundary 10 passed
- tests/native_p31e_extern_aggregates 3 passed
- tests/backend_spi_contract 9 passed
- tests/native_m4_cli_target 12 passed

## Boundaries

- The header lists public exports of modular v2 modules only. Imports are not
  declared there (LLVM declare lines already cover external symbols), private
  exports are omitted, and whole-project profiles are rejected with
  E-ABI-HEADER-UNSUPPORTED rather than guessed.
- By-value aggregates and by-value slices are rejected in the header even
  though the native boundary emits sret/byval since P3.1e: the header would
  need generated struct definitions and an ABI-layout section, which is a
  separate unit. E-ABI-CC-UNSUPPORTED keeps that guard.
- Function pointer typedefs are named utiny_fn_<first 16 hex of type digest>;
  the digest, not the source spelling, is the identity.
- The multi-module merge detects duplicate symbols only; cross-module signature
  and layout agreement is the link-time boundary checker's job (P3.1a).
- utiny abi dump remains TODO, and P3.2 mixed projects are still blocked on the
  SPEC section 15 DECISION-2 decision.

## DAG position

Phase 3 (utiny.abi.v1): P3.1a boundary checker and identity table, P3.1b
signext/zeroext emission, P3.1c header generator, P3.1d --target-triple,
P3.1e sret/byval, P3.1f this CLI command. Remaining Phase 3 work: ABI manifest
v2 (blocked), dump, layout conformance against clang, then the three mixed
projects of P3.2. Phase 4 and Phase 5 are not started.
