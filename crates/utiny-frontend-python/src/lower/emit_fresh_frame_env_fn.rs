use super::*;

/// Builds a fresh per-call frame env: aliases the prefix (globals/registry/builtins/
/// defaults/captured) from the closure-provided env in `src_local` (usually param 0)
/// and installs fresh cells for all own locals. Returns the new env's IR local slot.
pub(super) fn emit_fresh_frame_env<'a>(
    ctx: &mut FnCtx<'a>,
    prog: &'a ProgView,
    site_idx: usize,
    src_local: usize,
) -> usize {
    let n_cells = ctx.env_n_cells;
    let frame = ctx.fb.alloc_local(ctx.env_ptr_ty);
    ctx.fb.emit(InstructionV2::HeapAllocAt {
        ptr_ty: ctx.env_ptr_ty,
        count_on_stack: false,
        source: ctx.sp(),
    });
    ctx.fb.emit(InstructionV2::StoreLocal(frame));
    let prefix = local_cells_start(prog, site_idx);
    for slot in 0..prefix {
        // frame[slot] = closure_env[slot] (aliased cell pointer)
        ctx.fb.emit(InstructionV2::LoadLocal(frame));
        ctx.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: ctx.env_ptr_ty,
            field_idx: slot,
            out_ptr_ty: ctx.ptr_ptr_dyn,
        });
        ctx.fb.emit(InstructionV2::LoadLocal(src_local));
        ctx.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: ctx.env_ptr_ty,
            field_idx: slot,
            out_ptr_ty: ctx.ptr_ptr_dyn,
        });
        ctx.fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: ctx.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: ctx.sp(),
        });
        ctx.fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: ctx.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: ctx.sp(),
        });
    }
    let old_env = ctx.env_local;
    ctx.env_local = frame;
    emit_alloc_cell_range(ctx, prefix, n_cells);
    ctx.env_local = old_env;
    frame
}

/// First env slot after the fixed + defaults + captured region (start of own locals).
pub(super) fn local_cells_start(prog: &ProgView, site_idx: usize) -> usize {
    let (has_defaults, has_kw_defaults) = prog.site_param_flags[site_idx];
    3 + usize::from(has_defaults)
        + usize::from(has_kw_defaults)
        + prog.site_captured[site_idx].len()
}

pub(super) fn emit_param_binding<'a>(
    ctx: &mut FnCtx<'a>,
    prog: &'a ProgView,
    site_idx: usize,
    site: &FnSite<'a>,
) {
    let params = &site.scope.params;
    if params.canonical.is_empty() {
        return;
    }
    let npos = params.pos_names.len();
    if params.simple {
        // Fast path: exact positional match with no kwargs; else full binding.
        let fast_blk = ctx.fb.new_block();
        let full_blk = ctx.fb.new_block();
        let end_blk = ctx.fb.new_block();
        ctx.fb.emit(InstructionV2::LoadLocal(1));
        ctx.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: ctx.sp(),
        });
        ctx.fb.emit(InstructionV2::ConstInt {
            ty: ctx.types.i64_ty,
            bits: npos as u64,
        });
        ctx.fb.emit(InstructionV2::CompareAt {
            ty: ctx.types.i64_ty,
            op: CompareOpV2::Eq,
            source: ctx.sp(),
        });
        ctx.fb.branch(fast_blk, full_blk);
        ctx.fb.switch_to(fast_blk);
        ctx.fb.emit(InstructionV2::LoadLocal(2));
        ctx.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: ctx.sp(),
        });
        ctx.fb.emit(InstructionV2::ConstInt {
            ty: ctx.types.i64_ty,
            bits: 0,
        });
        ctx.fb.emit(InstructionV2::CompareAt {
            ty: ctx.types.i64_ty,
            op: CompareOpV2::Eq,
            source: ctx.sp(),
        });
        let really_fast = ctx.fb.new_block();
        ctx.fb.branch(really_fast, full_blk);
        ctx.fb.switch_to(really_fast);
        for (i, name) in params.pos_names.iter().enumerate() {
            let slot = ctx.cell_index[name];
            ctx.fb.emit(InstructionV2::LoadLocal(1));
            ctx.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::BigInt(i.to_string()),
            });
            ctx.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::GetItem,
                source: ctx.sp(),
            });
            ctx.emit_cell_write_from_stack(slot);
        }
        ctx.fb.jump(end_blk);
        ctx.fb.switch_to(full_blk);
        emit_full_bind(ctx, prog, site_idx);
        ctx.fb.jump(end_blk);
        ctx.fb.switch_to(end_blk);
    } else {
        emit_full_bind(ctx, prog, site_idx);
    }
}

pub(super) fn emit_full_bind<'a>(ctx: &mut FnCtx<'a>, prog: &'a ProgView, site_idx: usize) {
    // Native fast path (covers the overwhelmingly common `kwargs == {}` case):
    // fill positionals (defaults for the missing suffix), pack `*args`, fill
    // keyword-only params from their defaults, and use an empty `**kwargs` dict.
    // Only actual keyword-argument calls fall back to the `__py_bind_args` helper.
    let native_blk = ctx.fb.new_block();
    let full_blk = ctx.fb.new_block();
    let end_blk = ctx.fb.new_block();
    ctx.fb.emit(InstructionV2::LoadLocal(2));
    ctx.fb.emit(InstructionV2::DynUnaryAt {
        op: DynUnaryOp::Len,
        source: ctx.sp(),
    });
    ctx.fb.emit(InstructionV2::ConstInt {
        ty: ctx.types.i64_ty,
        bits: 0,
    });
    ctx.fb.emit(InstructionV2::CompareAt {
        ty: ctx.types.i64_ty,
        op: CompareOpV2::Eq,
        source: ctx.sp(),
    });
    ctx.fb.branch(native_blk, full_blk);
    ctx.fb.switch_to(native_blk);
    emit_native_bind(ctx, prog, site_idx);
    ctx.fb.jump(end_blk);
    ctx.fb.switch_to(full_blk);
    emit_helper_bind(ctx, prog, site_idx);
    ctx.fb.jump(end_blk);
    ctx.fb.switch_to(end_blk);
}
