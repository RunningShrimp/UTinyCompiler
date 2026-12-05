use super::*;

/// Native positional/vararg/keyword-only-default binding for `kwargs == {}`.
pub(super) fn emit_native_bind<'a>(ctx: &mut FnCtx<'a>, prog: &'a ProgView, site_idx: usize) {
    let (has_defaults, has_kw_defaults) = prog.site_param_flags[site_idx];
    let scope_params = &prog.site_params(site_idx);
    let npos = scope_params.pos_names.len();
    let ndefs = scope_params.n_defaults;
    // pos params: arg value when present, else default, else fall back to helper path.
    for (i, name) in scope_params.pos_names.iter().enumerate() {
        let slot = ctx.cell_index[name];
        if i + ndefs >= npos || i < npos - ndefs {
            // Definitely bound by position when nargs <= i only for i < npos - ndefs;
            // emit a runtime check: if i < nargs use args[i] else use default/slow.
            let use_arg = ctx.fb.new_block();
            let use_def = ctx.fb.new_block();
            let done = ctx.fb.new_block();
            ctx.fb.emit(InstructionV2::LoadLocal(1));
            ctx.fb.emit(InstructionV2::DynUnaryAt {
                op: DynUnaryOp::Len,
                source: ctx.sp(),
            });
            ctx.fb.emit(InstructionV2::ConstInt {
                ty: ctx.types.i64_ty,
                bits: i as u64,
            });
            ctx.fb.emit(InstructionV2::CompareAt {
                ty: ctx.types.i64_ty,
                op: CompareOpV2::Gt,
                source: ctx.sp(),
            });
            ctx.fb.branch(use_arg, use_def);
            ctx.fb.switch_to(use_arg);
            ctx.fb.emit(InstructionV2::LoadLocal(1));
            ctx.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::BigInt(i.to_string()),
            });
            ctx.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::GetItem,
                source: ctx.sp(),
            });
            ctx.emit_cell_write_from_stack(slot);
            ctx.fb.jump(done);
            ctx.fb.switch_to(use_def);
            if i + ndefs >= npos {
                // default from the defs tuple cell (slot 3)
                let di = i + ndefs - npos;
                ctx.emit_cell_read(3);
                ctx.fb.emit(InstructionV2::DynConst {
                    lit: DynLiteral::BigInt(di.to_string()),
                });
                ctx.fb.emit(InstructionV2::DynBinaryAt {
                    op: DynBinaryOp::GetItem,
                    source: ctx.sp(),
                });
                ctx.emit_cell_write_from_stack(slot);
                ctx.fb.jump(done);
            } else {
                // Missing required positional: raise a proper TypeError (never returns at runtime).
                let nm = ctx.str_const(name);
                let r = ctx.emit_helper_call("__py_missing_arg", &[nm]);
                ctx.temp_free(r);
                ctx.temp_free(nm);
                ctx.fb.jump(done);
            }
            ctx.fb.switch_to(done);
        } else {
            // Required positional: runtime check nargs > i else helper path.
            let use_arg = ctx.fb.new_block();
            let use_slow = ctx.fb.new_block();
            let done = ctx.fb.new_block();
            ctx.fb.emit(InstructionV2::LoadLocal(1));
            ctx.fb.emit(InstructionV2::DynUnaryAt {
                op: DynUnaryOp::Len,
                source: ctx.sp(),
            });
            ctx.fb.emit(InstructionV2::ConstInt {
                ty: ctx.types.i64_ty,
                bits: i as u64,
            });
            ctx.fb.emit(InstructionV2::CompareAt {
                ty: ctx.types.i64_ty,
                op: CompareOpV2::Gt,
                source: ctx.sp(),
            });
            ctx.fb.branch(use_arg, use_slow);
            ctx.fb.switch_to(use_arg);
            ctx.fb.emit(InstructionV2::LoadLocal(1));
            ctx.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::BigInt(i.to_string()),
            });
            ctx.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::GetItem,
                source: ctx.sp(),
            });
            ctx.emit_cell_write_from_stack(slot);
            ctx.fb.jump(done);
            ctx.fb.switch_to(use_slow);
            let nm = ctx.str_const(name);
            let r = ctx.emit_helper_call("__py_missing_arg", &[nm]);
            ctx.temp_free(r);
            ctx.temp_free(nm);
            ctx.fb.jump(done);
            ctx.fb.switch_to(done);
        }
    }
    // *args = tuple(args[npos:]) or empty tuple.
    if scope_params.has_vararg {
        let slot = ctx.cell_index[&scope_params.canonical[npos]];
        let extra = ctx.temp_alloc();
        ctx.fb.emit(InstructionV2::LoadLocal(1));
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt(npos.to_string()),
        });
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        ctx.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::SliceGet,
            arity: 4,
            source: ctx.sp(),
        });
        let tup = ctx.temp_alloc();
        ctx.t_store(extra);
        let t2 = ctx.emit_intrinsic("__ut_list_to_tuple", &[extra]);
        ctx.t_load(t2);
        ctx.t_store(tup);
        ctx.temp_free(t2);
        ctx.temp_free(extra);
        ctx.t_load(tup);
        ctx.emit_cell_write_from_stack(slot);
        ctx.temp_free(tup);
    }
    // keyword-only params: default from kwdefs tuple when kwargs is empty.
    for (ki, name) in scope_params.kwonly_names.iter().enumerate() {
        let slot = ctx.cell_index[name];
        if has_kw_defaults {
            let kwdefs_slot = if has_defaults { 4 } else { 3 };
            let kd = ctx.temp_alloc();
            ctx.emit_cell_read(kwdefs_slot);
            ctx.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::BigInt(ki.to_string()),
            });
            ctx.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::GetItem,
                source: ctx.sp(),
            });
            ctx.t_store(kd);
            // If the kwdef marker is _NO_KWDEF (required kwonly), raise a proper error.
            let marker = ctx.emit_builtin_fetch("_NO_KWDEF");
            let slow = ctx.fb.new_block();
            let done = ctx.fb.new_block();
            ctx.t_load(kd);
            ctx.t_load(marker);
            ctx.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::Is,
                source: ctx.sp(),
            });
            ctx.fb.branch(slow, done);
            ctx.fb.switch_to(slow);
            let nm = ctx.str_const(name);
            let r = ctx.emit_helper_call("__py_missing_arg", &[nm]);
            ctx.temp_free(r);
            ctx.temp_free(nm);
            ctx.fb.jump(done);
            ctx.fb.switch_to(done);
            ctx.t_load(kd);
            ctx.emit_cell_write_from_stack(slot);
            ctx.temp_free(marker);
            ctx.temp_free(kd);
        } else {
            let nm = ctx.str_const(name);
            let r = ctx.emit_helper_call("__py_missing_arg", &[nm]);
            ctx.temp_free(r);
            ctx.temp_free(nm);
        }
    }
    // **kwargs = empty dict.
    if scope_params.has_kwarg {
        let slot = ctx.cell_index[&scope_params.canonical[scope_params.canonical.len() - 1]];
        ctx.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: ctx.sp(),
        });
        ctx.emit_cell_write_from_stack(slot);
    }
}
