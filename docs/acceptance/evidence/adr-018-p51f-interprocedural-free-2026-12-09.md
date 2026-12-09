# P5.1f — check --miri interprocedural free effects (2026-12-09)

ADR-018 Phase 5, pillar 2 ("utiny check --miri 全生命周期 UB 溯源") increment: the
ub_lifetime kernel now summarizes which function parameters a callee definitely
frees on every path and applies those summaries at every `CallDirect` site in
the caller, so a use-after-free committed by a callee is traced back to the
caller's allocation.

## Goal and contracts

1. A callee that frees its parameter on every path (e.g. `void release(int *p)
   { free(p); }`) produces a definite-free summary over parameter origins; the
   caller's `CallDirect` argument site is then marked freed and any later read
   of the caller's pointer is rejected with `E-UB-USE-AFTER-FREE` (P5.1d
   span discipline: `HeapFreeAt`/pointer reads keep their spans; the
   `CallDirect` double-free arm itself carries no span, matching the extern
   path limitation recorded in P5.1d).
2. A clean callee that only observes the pointer (arithmetic, drop, store
   through it) must not free the caller's allocation: the caller stays clean.
3. The analysis is sound by construction (definite-only): a summary exists only
   when the free happens on every path to every `Return` of the callee.

## Implementation surface

- crates/utiny-ir/src/v2/verify/ub_lifetime/summary.rs (new) — `Prepared`
  snapshot (locals, per-block traces, allocation sites, calloc seed);
  `fixpoint` seeds parameter locals with synthetic provenance origins
  (`PARAM_SITE_BASE = 1 << 30 + k`) and runs the block worklist;
  `summarize` intersects the freed sets over every reachable `Return`
  block, restricted to parameter origins; `report_function` replays each
  block with `report=true` against its converged input state.
- crates/utiny-ir/src/v2/verify/ub_lifetime/trace.rs — `CallDirect` applies
  the callee summary: an argument whose origin is in the summary is inserted
  into the caller's freed set (reported as double free when already freed);
  parameter-origin constants `PARAM_SITE_BASE`/`param_site`.
- crates/utiny-ir/src/v2/verify/ub_lifetime/mod.rs — orchestration only:
  prepare every function, iterate summaries to a fixpoint over the call graph
  (at most `functions + 2` rounds), then report per function.

## TDD history

- Red (kernel, /tmp/utiny-p51f-red.log, reproduced against the P5.1e kernel):
  8 passed / 2 failed — T08 callee-free-effect marks the caller local freed
  (accepted, target red), T09 a callee reading its own freed parameter was
  accepted (target red); T10 clean-callee control stayed green.
- Key implementation lesson: the fixpoint stores per-block INPUT states, so
  `summarize` must replay each `Return` block locally to recover its
  OUTPUT freed set; intersecting the input states directly produced an empty
  summary for the single-block `release` callee (found with a debug probe).
- Green: kernel 10 passed / 0 failed (T01-T07 unchanged plus T08/T09/T10);
  driver 5 passed / 0 failed — new T05 `check_miri` traces the free effect
  across a C callee (`release(p)` then `return *p;`) while plain check
  accepts the same program (/tmp/utiny-p51f-*.log).

## Gates

- Full workspace clippy: PASS, exit 0 (/tmp/utiny-p51f-gate-clippy.log,
  /tmp/utiny-p51f-gate-clippy.exit).
- Layout: PASS, exit 0 for both crates/utiny-compiler layout tests —
  crate_file_layout 2 passed, frontend_crate_layout 6 passed
  (/tmp/utiny-p51f-gate-layout.log, /tmp/utiny-p51f-gate-layout2.log).
- Full workspace tests: PASS, exit 0 — 137 result blocks, 867 passed,
  0 failed, 1 ignored (/tmp/utiny-p51f-gate-full.log).
- scripts/self-check.sh: PASS (/tmp/utiny-p51f-gate-selfcheck.log).

## Commits

- feat(check): see the git history entry "feat(check): propagate callee free
  effects through call summaries (P5.1f)" — this file first lands in the docs
  commit that follows it (P5.1b precedent: the evidence file does not quote
  its own containing commit hash).
