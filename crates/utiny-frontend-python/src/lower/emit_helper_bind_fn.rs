use super::*;

/// Full signature-descriptor binding via the `__py_bind_args` runtime helper.
pub(super) fn emit_helper_bind<'a>(ctx: &mut FnCtx<'a>, prog: &'a ProgView, site_idx: usize) {
    let (has_defaults, has_kw_defaults) = prog.site_param_flags[site_idx];
    let scope_params = &prog.site_params(site_idx);
    let posonly_t = ctx.int_const(scope_params.posonly as i64);
    let pnames = ctx.temp_alloc();
    for name in &scope_params.pos_names {
        let s = ctx.str_const(name);
        ctx.t_load(s);
        ctx.temp_free(s);
    }
    ctx.fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeTuple,
        arity: scope_params.pos_names.len(),
        source: ctx.sp(),
    });
    ctx.t_store(pnames);
    let defs = ctx.temp_alloc();
    if has_defaults {
        ctx.emit_cell_read(3);
    } else {
        ctx.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeTuple,
            arity: 0,
            source: ctx.sp(),
        });
    }
    ctx.t_store(defs);
    let kwnames = ctx.temp_alloc();
    for name in &scope_params.kwonly_names {
        let s = ctx.str_const(name);
        ctx.t_load(s);
        ctx.temp_free(s);
    }
    ctx.fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeTuple,
        arity: scope_params.kwonly_names.len(),
        source: ctx.sp(),
    });
    ctx.t_store(kwnames);
    let kwdefs = ctx.temp_alloc();
    if has_kw_defaults {
        let slot = if has_defaults { 4 } else { 3 };
        ctx.emit_cell_read(slot);
    } else {
        ctx.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeTuple,
            arity: 0,
            source: ctx.sp(),
        });
    }
    ctx.t_store(kwdefs);
    let has_va = ctx.bool_const(scope_params.has_vararg);
    let has_kw = ctx.bool_const(scope_params.has_kwarg);
    let sig = ctx.temp_alloc();
    ctx.t_load(posonly_t);
    ctx.t_load(pnames);
    ctx.t_load(defs);
    ctx.t_load(kwnames);
    ctx.t_load(kwdefs);
    ctx.t_load(has_va);
    ctx.t_load(has_kw);
    ctx.fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeTuple,
        arity: 7,
        source: ctx.sp(),
    });
    ctx.t_store(sig);
    let args_t = ctx.temp_alloc();
    ctx.fb.emit(InstructionV2::LoadLocal(1));
    ctx.t_store(args_t);
    let kwargs_t = ctx.temp_alloc();
    ctx.fb.emit(InstructionV2::LoadLocal(2));
    ctx.t_store(kwargs_t);
    let bound = ctx.emit_helper_call("__py_bind_args", &[sig, args_t, kwargs_t]);
    for (i, name) in scope_params.canonical.iter().enumerate() {
        let slot = ctx.cell_index[name];
        ctx.t_load(bound);
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt(i.to_string()),
        });
        ctx.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: ctx.sp(),
        });
        ctx.emit_cell_write_from_stack(slot);
    }
    ctx.temp_free(posonly_t);
    ctx.temp_free(bound);
    ctx.temp_free(sig);
    ctx.temp_free(args_t);
    ctx.temp_free(kwargs_t);
    ctx.temp_free(pnames);
    ctx.temp_free(defs);
    ctx.temp_free(kwnames);
    ctx.temp_free(kwdefs);
    ctx.temp_free(has_va);
    ctx.temp_free(has_kw);
}

// ============================================================================
// Module init & main bootstrap emission
// ============================================================================

pub(super) fn emit_modinit<'a>(
    prog: &'a ProgView,
    functions: &mut [FunctionIrV2],
    modules: &[LowerModule<'a>],
    module_idx: usize,
    fn_idx: usize,
    ir_name: &str,
) {
    let module = &modules[module_idx];
    let d = prog.types.dyn_ty;
    // Env layout: [globals, registry, builtins] (3 cells; type interned in the program table).
    let env3_ptr_ty = prog.env3_ptr_ty;
    let fb = FnBuilder::new(ir_name, vec![d, d], vec![d], d);
    let mut ctx = FnCtx {
        prog,
        fb,
        types: prog.types,
        ptr_ptr_dyn: prog.ptr_ptr_dyn,
        packet_ty: prog.packet_ty,
        env_local: 0,
        env_ptr_ty: env3_ptr_ty,
        env_n_cells: 3,
        cell_index: BTreeMap::new(),
        globals: BTreeSet::new(),
        class_mode: None,
        enclosing_class: None,
        self_name: None,
        module_idx,
        site_key: -1,
        loop_stack: Vec::new(),
        finally_stack: Vec::new(),
        gstate: None,
        cur_file: module.file.clone(),
        cur_span: 0..0,
    };
    let env_local = ctx.fb.alloc_local(env3_ptr_ty);
    ctx.env_local = env_local;
    ctx.fb.emit(InstructionV2::HeapAllocAt {
        ptr_ty: env3_ptr_ty,
        count_on_stack: false,
        source: ctx.sp(),
    });
    ctx.fb.emit(InstructionV2::StoreLocal(env_local));
    // Slot 0: globals cell = module object (param 0)
    ctx.fb.emit(InstructionV2::LoadLocal(0));
    emit_env_init_slot(&mut ctx, env3_ptr_ty, 0);
    // Slot 1: registry cell = registry dict (param 1)
    ctx.fb.emit(InstructionV2::LoadLocal(1));
    emit_env_init_slot(&mut ctx, env3_ptr_ty, 1);
    // Slot 2: builtins cell = registry["builtins"]
    ctx.fb.emit(InstructionV2::LoadLocal(1));
    ctx.fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(BUILTINS_MODULE.as_bytes().to_vec()),
    });
    ctx.fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::GetItem,
        source: ctx.sp(),
    });
    emit_env_init_slot(&mut ctx, env3_ptr_ty, 2);
    // Module body.
    ctx.emit_stmts(&module.ast.body);
    // Package linking: register this module as an attribute on its parent package
    // (skipped gracefully when the parent package is not part of this build).
    if let Some((parent, leaf)) = module.id.rsplit_once('.') {
        let has_parent = ctx.temp_alloc();
        ctx.fb.emit(InstructionV2::LoadLocal(1));
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(parent.as_bytes().to_vec()),
        });
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        ctx.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::DictGetDefault,
            arity: 3,
            source: ctx.sp(),
        });
        ctx.t_store(has_parent);
        let skip_blk = ctx.fb.new_block();
        let link_blk = ctx.fb.new_block();
        ctx.t_load(has_parent);
        ctx.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Truthy,
            source: ctx.sp(),
        });
        ctx.fb.branch(link_blk, skip_blk);
        ctx.fb.switch_to(link_blk);
        ctx.t_load(has_parent);
        ctx.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(leaf.as_bytes().to_vec()),
        });
        ctx.fb.emit(InstructionV2::LoadLocal(0));
        ctx.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: ctx.sp(),
        });
        ctx.fb.jump(skip_blk);
        ctx.fb.switch_to(skip_blk);
        ctx.temp_free(has_parent);
    }
    ctx.fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Null,
    });
    ctx.fb.ret(1);
    functions[fn_idx] = ctx.fb.finish();
}

/// Expects a DynValue on the stack; creates a cell holding it and installs the
/// cell pointer into the current env's `slot`.
pub(super) fn emit_env_init_slot(ctx: &mut FnCtx<'_>, env_ptr_ty: TypeId, slot: usize) {
    let cp = ctx.emit_new_cell_from_stack();
    ctx.fb.emit(InstructionV2::LoadLocal(ctx.env_local));
    ctx.fb.emit(InstructionV2::FieldPtr {
        ptr_ty: env_ptr_ty,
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
