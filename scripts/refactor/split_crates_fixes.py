"""What the compiler asked of the files outside the frontend crates (T12).

`split_crates.py` cuts a file with the counterpart of `split_fixes.FIXES`.
An entry is added only after a build or the lint of the transcribed cut
failed: one entry per diagnostic, saying which private item the parent has
to import (`uses`) or need not (`no_uses`), which piece gets or loses the
glob, and which private field or method had to be widened (a field of a
tuple struct by its position). An import the lint calls unused is one too:
`test_uses` names the items the module file imports under `#[cfg(test)]`,
for its inline tests alone. `stays` names the items the table keeps in the
module file, not moved at all: too long for a piece and not to be cut, so
the layout test registers that file. `names` calls a piece after what it
holds, by the name the cut gives it (the plan shows those); `globs` and
`no_globs` name a piece as the table calls it. The key is the path from the workspace root.
An entry is refused as soon as its file no longer holds what it names.
"""

from __future__ import annotations

import split_spec as spec

FIXES: dict[str, spec.Fix] = {
    # 2026-12-06, the lint error of the first transcription: the inline tests
    # of the file are the only user of the three renderers, so clippy calls
    # their import unused in the build without tests.
    "crates/utiny-cli/src/render.rs": spec.Fix(
        test_uses={"render_human", "render_json", "render_short"},
    ),
    # 2026-12-06, the 105 errors of the first transcription and what the next two
    # builds showed behind them (8, then 16: each level goes through a field that was
    # private itself): the `impl Cache` blocks and the free functions of the file are
    # pieces away from the structs whose private fields and methods they use.
    "crates/utiny-driver/src/cache.rs": spec.Fix(
        fields=spec.members(
            BodyAccess="cache environment generation mode pending reuse snapshot",
            BodyAccessV2="cache environment generation mode pending reuse snapshot synthetic_digests",
            BodyBaseline="entries generation snapshot",
            BodyBaselineV2="entries generation snapshot",
            BodyKey="collect_facts emit_ir environment file function source",
            Cache="bodies bodies_v2 entries ifaces_v3 modules_v3",
            CacheAccess="cache generation input mode",
            DiskBodyEntryV2="body digest key",
            DiskEntry="digest key spans",
            InterfaceRecord="digest",
            MemoryEntry="generation spans",
        ),
        methods=spec.members(
            BodyAccess="key remember",
            BodyAccessV2="commit",
            Cache="load_v3_body store_v3_body",
            CacheAccess="key read_disk record remember",
        ),
    ),
    # 2026-12-06, the 6 errors of the first transcription: `discover_compile_commands` is
    # a piece away from `CompileCommandEntry`, whose four fields it reads.
    "crates/utiny-core/src/workspace.rs": spec.Fix(
        fields=spec.members(CompileCommandEntry="arguments command directory file"),
    ),
    # 2026-12-06, the 12 errors of the first transcription: `impl LocalEffects`
    # is a piece away from its struct and from `Slots`, whose field 0 and
    # whose three methods it reads; `verify_block` calls `LocalEffects::write`.
    "crates/utiny-ir/src/verify.rs": spec.Fix(
        fields=spec.members(Slots="0", LocalEffects="writes initialized"),
        methods=spec.members(Slots="contains set intersect", LocalEffects="write"),
    ),
    # 2026-12-06, the 101 errors of the first transcription: `impl BigInt` and
    # `impl ExactFloat` are pieces away from their structs, whose seven fields
    # the sibling modules read.
    "crates/utiny-core/src/numerics.rs": spec.Fix(
        fields=spec.members(
            BigInt="negative limbs",
            ExactFloat="negative num den exp2 extreme",
        ),
    ),
    # 2026-12-06, the crate root of `utiny-lir`, stage 1b (T12). The 28 errors
    # of the first transcription (E0624): `verify_lir_ssa` is a piece away from
    # `impl LirInst` and `impl LirFunction`, whose four private methods it calls.
    # No diagnostic asked for the names: the entry calls the three pieces after
    # what they hold (`names`, as the plan of the day says) — the LIR definitions,
    # the `--explain` rules with the helpers that feed them, and the SSA check.
    "crates/utiny-lir/src/lib.rs": spec.Fix(
        names={"ptr_int_compatible_fn": "explain", "reg": "model", "verify_lir_ssa_fn": "verify_ssa"},
        methods=spec.members(LirInst="def result_ty uses", LirFunction="block"),
    ),
    # 2026-12-06, the binary crate root of `utiny-cli`, stage 1b (T12). The 50
    # errors of the first transcription: the commands are pieces away from
    # `CommonOpts` (seven fields and a method), `RunOptions` (five fields and five
    # methods) and `NativeOpts` (ten fields), and the root calls `Error::report`.
    # No diagnostic asked for the names: the entry calls the four pieces after
    # what they hold (`names`) — the parsed options, the `check` and `build`
    # commands, the `run`, `explain` and `graph` commands, and the command line.
    "crates/utiny-cli/src/main.rs": spec.Fix(
        names={
            "run_options_2": "options",
            "split_common_flags_fn": "check_build",
            "split_native_flags_fn": "run_commands",
            "usage": "command_line",
        },
        fields=spec.members(
            CommonOpts="cache_dir cache_max_bytes deny_warnings error_format jobs max_errors mode",
            NativeOpts="backend cc debug emit linker link_dirs link_libs opt_level safety_checks target",
            RunOptions="artifact digest max_frames max_steps snapshot",
        ),
        methods=spec.members(
            CommonOpts="effective_error_format",
            Error="report",
            RunOptions="digest limits max_frames path snapshot",
        ),
    ),
}
