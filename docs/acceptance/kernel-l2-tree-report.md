# L2 whole-tree verification report (linux-7.3.8, 2026-12-14)

## Method

- Tree: linux-7.3.8 prepared (`make prepare` equivalent) at
  `/tmp/utiny-kverify/linux-7.3.8` (outside the repo), with the 82
  spurious `generated/asm` shadow trampolines removed (see
  `docs/verification/kernel-l1-gaps.md`).
- Every `.c` translation unit outside `tools/`, `scripts/`,
  `Documentation/`, per-TU `utiny check` with explicit manifest:
  `c11/0.3`, target `utiny-vm64-v2`, forced include `linux/kconfig.h`,
  x86 include set (8 dirs), compiler-baseline defines only.
- Runner: `/tmp/utiny-kverify/l2-probe.sh`, 8-way parallel
  (`xargs -P 8`), per-TU timeout 60 s, results
  `/tmp/utiny-kverify/l2/l2-results.tsv`.
- Binary: release `utiny` at main `ed6a52f` (include-closure capture).

## Headline numbers (measured)

| Metric | Value |
|---|---|
| Translation units attempted | 33,272 |
| Wall clock | ~106 min (19:14–21:00 local), 8 workers |
| Throughput | ~5.2 TU/s wall (per-TU avg ~11 s incl. queueing) |
| Peak memory | UNKNOWN (not instrumented this run) |
| PASS | **67 (0.20%)** — 44 clean + 23 pass-with-warning |
| E-UNSUPPORTED-FEATURE | 24,218 (72.8%) |
| E-PP-INCLUDE-NOT-FOUND | 8,136 (24.4%) |
| E-PP-DIRECTIVE | 557 (1.7%) |
| E-C11-SYNTAX | 272 (0.8%) |
| Other single-digit buckets | 21 (see breakdown) |

Other buckets: E-TYPE-STRUCT-FIELD 6, E-C11-DECLARATION 6,
E-PP-BUDGET 3, E-C11-CALL-TYPE 2, E-TYPE-PTR-ARITH 1, E-PP-EXPR 1,
E-PP-DEPTH 1, E-IR-AGGREGATE-SIZE 1, E-CHECK-UNINIT-READ 1.

## Classification (honest attribution)

1. **E-UNSUPPORTED-FEATURE (24,218)** — sampled 12 random hits; all
   carry the inline-asm signature (`asm_inline (ALTERNATIVE(...))`
   reached via `<linux/bitops.h>` → `asm/bitops.h` →
   `arch/x86/include/asm/arch_hweight.h:19`; the diagnostic text is the
   known misleading wording, root cause confirmed in L1). This is a
   **structural rejection by design**: the c11/0.2 profile has no
   inline-asm grammar and the VM backend executes no machine code.
2. **E-PP-INCLUDE-NOT-FOUND (8,136)** — concentrated in non-x86
   `arch/*` directories (powerpc 572, mips 503, arm 463, sh 209,
   s390 155, arm64 162 …) plus drivers referencing arch-only headers.
   Probe-config artifact: the manifest configures only the x86 include
   set; a per-arch include map would be required to validate other
   arches. Not attributed to the compiler.
3. **E-PP-DIRECTIVE (557) / E-C11-SYNTAX (272)** — real compiler-gap
   candidates for later rounds (macro include operands, GNU C syntax
   beyond currently supported extensions). Not sampled exhaustively
   this round; classification UNKNOWN beyond the L1 samples
   (`define_trace.h:115` macro include operand).
4. **PASS (67)** — dominated by freestanding leaf files (parisc
   math-emu software float, mips boot stubs, vdso config shims). All
   pass through the real utiny front end and VM mid end.

## L3 gate assessment

L3 admission requires “minimal-config kernel TUs all pass utiny
front/mid, and the link produces a bootable image”. The x86 tinyconfig
C TUs include `<linux/bitops.h>` chains and therefore terminate at the
inline-asm structural rejection (463 of `arch/x86` TUs alone; `kernel/`
443, `fs/` 1183 of the sampled big dirs). **The L3 gate is not
reachable without a product-scope change** (an inline-asm-capable
profile, or a documented fallback path). Escalated to the user per the
goal's stop-and-ask rule before any L3 work.

## Command trail

- `bash /tmp/utiny-kverify/l2-probe.sh` (managed background job,
  `L2_DONE` sentinel in `/tmp/utiny-kverify/l2/l2-results.tsv`).
- Garbled-row verification:
  `arch/parisc/math-emu/dfdiv.c` rerun → `EXIT=0` with warning-only
  output, so the 23 warning-first rows are passes (runner recorded the
  first output line instead of the exit code; known `PIPESTATUS`
  lesson).