use super::*;

pub(super) fn emit_site<'a>(
    prog: &'a ProgView,
    functions: &mut [FunctionIrV2],
    modules: &[LowerModule<'a>],
    site_idx: usize,
    site: &FnSite<'a>,
) {
    let module = &modules[site.module_idx];
    let env_ptr_ty = prog.site_env_ptr_ty[site_idx];
    let is_gen = site.is_generator;
    if is_gen {
        // Factory: bind args into the shared env, allocate hidden temp cells, wrap the step fn.
        let mut ctx = make_ctx(
            prog,
            site.ir_name.clone(),
            &module.file,
            site.module_idx,
            site_idx as i64,
            env_ptr_ty,
            site.scope.cell_index.clone(),
            site.scope.globals.clone(),
            site.scope.n_cells,
        );
        // Fresh per-call frame env (locals persist in it for the generator's lifetime).
        let frame = emit_fresh_frame_env(&mut ctx, prog, site_idx, 0);
        ctx.env_local = frame;
        emit_param_binding(&mut ctx, prog, site_idx, site);
        // Create the step closure and the generator object (env = the per-call frame env).
        let frame_env_local = ctx.env_local;
        ctx.fb.emit(InstructionV2::LoadLocal(frame_env_local));
        ctx.fb.emit(InstructionV2::MakeClosure {
            func_ty: ctx.types.fn_closure_ty,
            function: site.step_index,
            env_ptr_ty: Some(env_ptr_ty),
        });
        ctx.fb.emit(InstructionV2::DynBox {
            from_ty: ctx.types.fn_closure_ty,
        });
        let cl = ctx.temp_alloc();
        ctx.t_store(cl);
        let gen_obj = ctx.emit_intrinsic("__ut_make_generator", &[cl]);
        ctx.t_load(gen_obj);
        ctx.fb.ret(1);
        functions[site.fn_index] = ctx.fb.finish();
        // Step function.
        let mut step = make_ctx(
            prog,
            format!("{}$step", site.ir_name),
            &module.file,
            site.module_idx,
            site_idx as i64,
            env_ptr_ty,
            site.scope.cell_index.clone(),
            site.scope.globals.clone(),
            site.scope.n_cells,
        );
        step.enclosing_class = site.enclosing_class.clone();
        step.self_name = site
            .scope
            .params
            .pos_names
            .first()
            .filter(|_| site.enclosing_class.is_some())
            .cloned();
        let gen_local = step.fb.alloc_local(step.types.dyn_ty);
        let body_blk = step.fb.new_block();
        step.fb.switch_to(body_blk);
        step.gstate = Some(GenState {
            gen_local,
            args_local: 1,
            next_yield: 0,
            resume_blocks: Vec::new(),
            temp_next: site.scope.n_cells - GEN_TEMP_CELLS,
            temp_free: Vec::new(),
        });
        match &site.body {
            FnBody::Def(fd) => step.emit_stmts(&fd.body),
            FnBody::GenExp(elt, generators) => {
                emit_genexp_body(&mut step, elt, generators, 0);
            }
            FnBody::Lambda(..) => unreachable!("lambdas are never generators"),
        }
        step.emit_set_gen_state(-1);
        step.emit_raise_stop_iteration();
        // Dispatch prologue in block 1.
        let (next_yield, resume_blocks) = {
            let g = step.gstate.as_ref().expect("gen state");
            (g.next_yield, g.resume_blocks.clone())
        };
        step.fb.switch_to(1);
        step.fb.emit(InstructionV2::LoadLocal(1));
        step.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        step.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: step.sp(),
        });
        step.fb.emit(InstructionV2::StoreLocal(gen_local));
        let state_local = step.fb.alloc_local(step.types.i64_ty);
        step.fb.emit(InstructionV2::LoadLocal(gen_local));
        step.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__state__".to_vec()),
        });
        step.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: step.sp(),
        });
        step.fb.emit(InstructionV2::DynUnboxAt {
            to_ty: step.types.i64_ty,
            source: step.sp(),
        });
        step.fb.emit(InstructionV2::StoreLocal(state_local));
        let finish_blk = step.fb.new_block();
        for (k, rb) in resume_blocks.iter().enumerate().take(next_yield) {
            let cont = step.fb.new_block();
            step.fb.emit(InstructionV2::LoadLocal(state_local));
            step.fb.emit(InstructionV2::ConstInt {
                ty: step.types.i64_ty,
                bits: (k + 1) as u64,
            });
            step.fb.emit(InstructionV2::CompareAt {
                ty: step.types.i64_ty,
                op: CompareOpV2::Eq,
                source: step.sp(),
            });
            step.fb.branch(*rb, cont);
            step.fb.switch_to(cont);
        }
        step.fb.emit(InstructionV2::LoadLocal(state_local));
        step.fb.emit(InstructionV2::ConstInt {
            ty: step.types.i64_ty,
            bits: (-1_i64) as u64,
        });
        step.fb.emit(InstructionV2::CompareAt {
            ty: step.types.i64_ty,
            op: CompareOpV2::Eq,
            source: step.sp(),
        });
        step.fb.branch(finish_blk, body_blk);
        step.fb.switch_to(finish_blk);
        step.emit_raise_stop_iteration();
        functions[site.step_index] = step.fb.finish();
        return;
    }
    // Regular function or lambda.
    let mut ctx = make_ctx(
        prog,
        site.ir_name.clone(),
        &module.file,
        site.module_idx,
        site_idx as i64,
        env_ptr_ty,
        site.scope.cell_index.clone(),
        site.scope.globals.clone(),
        site.scope.n_cells,
    );
    ctx.enclosing_class = site.enclosing_class.clone();
    ctx.self_name = site
        .scope
        .params
        .pos_names
        .first()
        .filter(|_| site.enclosing_class.is_some())
        .cloned();
    // Fresh per-call frame env so recursive/re-entrant calls get independent locals.
    let frame = emit_fresh_frame_env(&mut ctx, prog, site_idx, 0);
    ctx.env_local = frame;
    emit_param_binding(&mut ctx, prog, site_idx, site);
    match &site.body {
        FnBody::Def(fd) => {
            ctx.emit_stmts(&fd.body);
            ctx.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Null,
            });
            ctx.fb.ret(1);
        }
        FnBody::Lambda(_, body) => {
            let v = ctx.emit_expr(body);
            ctx.t_load(v);
            ctx.fb.ret(1);
            ctx.temp_free(v);
        }
        FnBody::GenExp(..) => unreachable!("genexp handled as generator"),
    }
    functions[site.fn_index] = ctx.fb.finish();
}

pub(super) fn emit_genexp_body<'a>(
    ctx: &mut FnCtx<'a>,
    elt: &'a Expr,
    generators: &'a [Comprehension],
    idx: usize,
) {
    if idx == generators.len() {
        let v = ctx.emit_expr(elt);
        let y = ctx.emit_yield_value(v);
        ctx.temp_free(y);
        return;
    }
    let g = &generators[idx];
    let it_val = ctx.emit_expr(&g.iter);
    let it = ctx.emit_helper_call("__utiny_iter", &[it_val]);
    ctx.temp_free(it_val);
    let loop_blk = ctx.fb.new_block();
    let exc_blk = ctx.fb.new_block();
    let done_blk = ctx.fb.new_block();
    let rethrow_blk = ctx.fb.new_block();
    ctx.fb.jump(loop_blk);
    ctx.fb.switch_to(loop_blk);
    ctx.fb.emit(InstructionV2::TryPush {
        catch_block: exc_blk,
        exc_ty: ctx.packet_ty,
    });
    let v = ctx.emit_helper_call("__utiny_next", &[it]);
    ctx.fb.emit(InstructionV2::TryPop);
    ctx.emit_assign_target(&g.target, v);
    ctx.temp_free(v);
    for cond in &g.ifs {
        let c = ctx.emit_expr(cond);
        let b = ctx.emit_truthy_local(c);
        ctx.temp_free(c);
        let cont_blk = ctx.fb.new_block();
        ctx.fb.emit(InstructionV2::LoadLocal(b));
        ctx.fb.branch(cont_blk, loop_blk);
        ctx.fb.switch_to(cont_blk);
    }
    emit_genexp_body(ctx, elt, generators, idx + 1);
    ctx.fb.jump(loop_blk);
    ctx.fb.switch_to(exc_blk);
    let exc = ctx.temp_alloc();
    ctx.fb.emit(InstructionV2::CatchValue {
        exc_ty: ctx.packet_ty,
    });
    ctx.fb.emit(InstructionV2::ProjectField {
        ty: ctx.packet_ty,
        field_idx: 0,
    });
    ctx.t_store(exc);
    ctx.emit_stop_iteration_check(exc, done_blk, rethrow_blk);
    ctx.temp_free(exc);
    ctx.fb.switch_to(rethrow_blk);
    ctx.fb.emit(InstructionV2::RethrowAt { source: ctx.sp() });
    ctx.fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Null,
    });
    ctx.fb.ret(1);
    ctx.fb.switch_to(done_blk);
    ctx.temp_free(it);
}

/// Allocates fresh heap cells (initialized to `None`) for every env slot in
/// `[from_slot, to_slot)`; used to install a function's own local cells at prologue.
pub(super) fn emit_alloc_cell_range<'a>(ctx: &mut FnCtx<'a>, from_slot: usize, to_slot: usize) {
    for slot in from_slot..to_slot {
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        let cp = ctx.emit_new_cell_from_stack();
        ctx.fb.emit(InstructionV2::LoadLocal(ctx.env_local));
        ctx.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: ctx.env_ptr_ty,
            field_idx: slot,
            out_ptr_ty: ctx.ptr_ptr_dyn,
        });
        ctx.fb.emit(InstructionV2::LoadLocal(cp));
        ctx.fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: ctx.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: ctx.sp(),
        });
    }
}
