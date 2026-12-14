# L1 kernel probe — gap classification (linux-7.3.8, 22 TU sample)

- Probe: `/tmp/utiny-kverify/l1-probe14.sh`, release `utiny` binary at commit
  after the multi-line-invocation + named-variadic fixes. 22 first-level
  `.c` files under `fs/` (see `/tmp/utiny-kverify/l1v14/tu-list.txt`),
  `c11/0.3` explicit manifest with `forced_includes=[linux/kconfig.h]`,
  compiler-baseline defines only (no CONFIG_* fakes).
- Results: `/tmp/utiny-kverify/l1v14/l1-results-v14.tsv` (per-TU stderr
  alongside). Histogram: **0 PASS / 19 E-UNSUPPORTED-FEATURE /
  2 E-PP-DIRECTIVE / 1 E-PP-INCLUDE-NOT-FOUND**.

## Resolved by this round (no longer blocks any sampled TU)

- `include/linux/skbuff.h:969` `struct_group(headers,` — multi-line
  invocation spanning conditional groups (~118 lines to the closing `);`):
  fixed by the join cursor (`join_invocation_fn.rs`) plus the raised span
  bound (`MAX_MULTI_LINE_INVOCATION_LINES = 256`,
  `crates/utiny-frontend-cpreproc/src/limits.rs:7`). Zero
  `unterminated invocation` occurrences remain in the sample.
- GNU named variadic parameters (`#define struct_group(NAME, MEMBERS...)`):
  normalized to `__VA_ARGS__` at definition time
  (`handle_define_va_rename.rs`). The 3-param wrapper
  `__struct_group(TAG, NAME, ATTRS, MEMBERS...)` also expands: only the
  last parameter is variadic; empty trailing macro arguments
  (`__struct_group(, headers, , ...)`) flow through `parse_macro_args`
  as empty strings and substitute to nothing.

## Structural, by design (correct E-UNSUPPORTED-FEATURE, not to fix)

- 19/22 TUs stop at `arch/x86/include/asm/arch_hweight.h:19`
  `asm_inline (ALTERNATIVE(...))`: inline assembly text inside a macro.
  The utiny VM backend executes no machine code, so inline `asm` is
  out of scope for c11/0.2; the diagnostic is the honest terminal state.
  Progress on these TUs requires a different profile, not a fix here.

## Real gaps (candidates for a later round, smallest first)

1. `include/trace/define_trace.h:115` `#include TRACE_INCLUDE(TRACE_INCLUDE_FILE)`
   — a `#include` whose operand is a macro invocation. C11 6.10.2 requires
   macro-expanding the include operand before searching; utiny rejects the
   syntax outright (`invalid #include syntax`, E-PP-DIRECTIVE). Blocks
   `fs/coredump.c`, `fs/dax.c`.
2. `fs/compat_binfmt_elf.c:153` `#include "binfmt_elf.c"` — quoted include
   of a sibling `.c` file (kernel text-inclusion idiom). The probe manifest
   lists one TU per run, so the sibling file is not in `files`; needs either
   manifest multi-file support for quoted same-dir includes or a documented
   probe/manifest limitation. (E-PP-INCLUDE-NOT-FOUND.)

## Pre-existing known gaps carried forward (unverified here)

- `capture_workspace` walks the whole tree hashing every header
  (27,277 `.h` / 713 MB in this tree → ~50 s per check in debug):
  must be narrowed before any full-tree (L2) run.
- Cross-TU same-name `static` collisions; `.utiny` cache is not
  compiler-version-aware; C++ mutable static locals gate; `printf`
  variadic support capped at 1 argument.