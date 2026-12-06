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
    # 2026-12-06, the code generator of the backend, stage 1c (T12). The file is
    # cut into 19 pieces behind a 61-line module root; the compiler errors this
    # entry anticipates are the ones of `utiny-core/numerics.rs` and `utiny-lir/lib.rs`
    # (E0616 private field, E0624 private method): the five types below are each
    # written in one piece while their `impl` blocks live in pieces all over the
    # module. The list is not from a build yet: it is the cross-piece use read off
    # the rendered tree (fields read as `self.<field>` or `self.<field>.<member>`,
    # methods called as `self.<m>`, `<param>.<m>`, `<field>.<m>` or `Type::<m>`).
    # The members' reach stays inside the `codegen` module.
    "crates/utiny-backend/src/codegen.rs": spec.Fix(
        fields=spec.members(
            ClosurePlan="expects_env trampoline",
            Emitter="cleanup_frame_fns datalayout decls defer_recover_blocks dwarf_files dwarf_line0 dwarf_next dwarf_nodes dyn_call_fns entry_policy eq_fns_emitted idesc_types line_indices module_imports opts plan spawn_stubs strings table triple uses_rt",
            EqGen="buf ctr table",
            FuncCodegen="cleanup_marker_slot ctx cur_dbg dbg_scope em fn_idx fn_slot_to_idx fn_val_to_idx has_defer_frame ir locals needs_cleanup_frame out trap_counter vcounter vstack",
            TyLower="cache table",
        ),
        methods=spec.members(
            Emitter="clear_decls decl decl_malloc dwarf_file dwarf_location dwarf_location_line0 dwarf_subprogram emit_dwarf_footer emit_dyn_call_dispatch emit_entry_wrapper emit_function emit_header emit_iface_deep_eq emit_itables emit_runtime_decls emit_spawn_stubs emit_string_globals flush_decls fn_sig gen_eq_fn intern_string llvm_fn_name new next_dwarf_node rt scan_closures",
            EqGen="align_of gen_bytes_eq gen_bytes_eq_offset gen_eq gen_root int_bits kind line new size_of v",
            FuncCodegen="build_slice_value canon_nan coerce_int dyn_ty emit_builtin emit_call_direct emit_call_indirect emit_cast emit_complex_op emit_concrete_assert_comma_ok emit_defer_frame_setup emit_dyn_box emit_dyn_call emit_dyn_const emit_dyn_container emit_dyn_unbox emit_iface_assert_comma_ok emit_inst emit_int_op emit_select emit_spawn_stub_direct emit_spawn_stub_indirect emit_terminator find_float_ty find_int_ty find_type_id fn_ref_clo_name fn_ref_name gep_byte_offset guard line llvm_ty load_struct_field_bytes map_kind_info map_kv_tys null_guard pop push push_call_result rt_str_fn spill store_struct_field_bytes v widen_i32 widen_i64",
            TyLower="align_of int_bits_signed kind new resolved ret_ty size_of ty",
        ),
    ),
}
