# P5.1e — check --miri uninitialized-read detection (2026-12-09)

ADR-018 Phase 5, pillar 2 ("utiny check --miri 全生命周期 UB 溯源") increment: the
ub_lifetime kernel gains uninitialized-heap-read detection plus a two-phase
convergence hardening that removes a false positive found while writing the
red test.

## Goal and contracts

1. `LoadPtrAt` through a heap pointer before any store reaches that pointer is
   rejected with `E-UB-UNINITIALIZED-READ`, carrying the instruction's source span.
2. A store through the pointer (`StorePtrAt`) marks the allocation initialized;
   reads after the store stay clean. The `calloc` import symbol seeds its
   allocation as initialized (zero-filling allocator), so reading `calloc`
   memory without a prior store is accepted.
3. Diamond control flow where only one branch frees must not report a
   use-after-free at the join: the worklist fixpoint now merges with
   set intersection, and findings are reported only in a second, replay pass
   against each block's converged input state (no first-iteration false
   positives, no under-reporting on loops).

## Implementation surface

- crates/utiny-ir/src/v2/verify/ub_lifetime/trace.rs — `BlockState` gains
  `initialized: BTreeSet<u32>` (merged by intersection like `freed`); `StorePtrAt`
  marks the site initialized; `LoadPtrAt` flags reads of definitely-uninitialized
  sites; `apply_instruction` takes a `report` flag so the fixpoint pass stays
  silent and the replay pass reports; extern allocator/free resolution unchanged
  from P5.1d.
- crates/utiny-ir/src/v2/verify/ub_lifetime/errors.rs — `uninitialized_read`
  constructor (anchor `check:ub:lifecycle:{fn}`, help suggests storing first or
  using a zero-initializing allocator).
- crates/utiny-ir/src/v2/verify/ub_lifetime/mod.rs — `check_function` two-phase:
  worklist to fixpoint with `report=false`, then per-block replay with
  `report=true`; `calloc` sites enter the seeded `initialized` set.
- crates/utiny-driver/src/diagnostics/ub.rs — `E-UB-UNINITIALIZED-READ`
  --explain rule registered next to the P5.1d pair.
- crates/utiny-cli/tests/p51d_check_miri_cli.rs — explain contract now covers
  all three UB codes.

## TDD history

- Red (kernel, /tmp/utiny-p51e-kern-red.log): 5 passed / 2 failed —
  T04 uninitialized heap read accepted (target red), T07 diamond reported a
  spurious use-after-free at the join (the false positive contract 3 removes).
  Red (driver, /tmp/utiny-p51e-drv-red.log): 3 passed / 1 failed — plain check
  accepted `return *p;` after `malloc(8)`.
- Fixture lessons: `TerminatorV2::Branch` pops one bool operand
  (verify/block.rs `pop_expect(..., table.bool_id())`) and `ConstInt` rejects
  bool types, so branch conditions use `ConstBool`.
- Green: kernel 7 passed / 0 failed (T01 UAF, T02 double free, T03 clean,
  T04 uninit read, T05 store-before-read, T06 calloc, T07 diamond join);
  driver 4 passed / 0 failed; CLI 4 passed / 0 failed
  (/tmp/utiny-p51e-{kern,drv,cli}-green.log).

## Deferred scope

- Stack allocations (`StackAllocAt`) still produce no provenance sites, so
  uninitialized stack slots are out of scope (same note as P5.1d).
- Double frees through the generic extern path carry no source span (the
  `CallExtern` instruction has none); the direct `HeapFreeAt` path does.

## Gates

- fmt + clippy (ir/driver/cli): PASS (targeted).
- Layout (crate_file_layout + frontend_crate_layout): PASS (2 + 6).
- Full workspace clippy: PASS, exit 0 (/tmp/utiny-p51e-gate-clippy.log).
- Full workspace tests: PASS, exit 0 — 137 result blocks, 863 passed,
  0 failed, 1 ignored (/tmp/utiny-p51e-gate-full.log).
- scripts/self-check.sh: PASS (/tmp/utiny-p51e-gate-selfcheck.log).

## Commits

- feat(check): see the git history entry "feat(check): flag uninitialized
  heap reads under check --miri (P5.1e)" — this file first lands in the docs
  commit that follows it (P5.1b precedent: the evidence file does not quote
  its own containing commit hash).
