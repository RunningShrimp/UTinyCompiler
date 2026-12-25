//! r18-c50: build one synthetic global-initializer function for a slice of
//! the dependency-ordered globals. Globals owned by another chunk (and
//! extern-interface objects) are bound as transient reference cells and then
//! rewritten by `global_init_refs_fn` into bare `GlobalCell`s at point of
//! use, so this function's ownership triples only name its own chunk.

use super::*;

pub(super) fn build_global_init_chunk(
    name: &str,
    owned: &[&GlobalVarDecl],
    symbols: &Symbols<'_>,
    env: &mut C11TypeEnv,
    file: &str,
    bag: Option<&mut DiagnosticBag>,
    recovery_steps: usize,
) -> C11Result<(FunctionIrV2, usize)> {
    // Global initializers run with the final signature set visible (same
    // set as `symbols.signatures`), borrowed into the resolution-view shape.
    let visible_view: BTreeMap<&str, &Signature> = symbols
        .signatures
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    let mut lowerer = BodyLowerer {
        tokens: &[],
        index: 0,
        source_len: 0,
        file,
        function: name,
        return_type: C11Type::Void,
        function_is_variadic: false,
        variadic_last_param: None,
        visible: &visible_view,
        symbols,
        env,
        facts: None,
        emit_ir: true,
        addressed: BTreeSet::new(),
        guard_escapes: GuardEscapes::default(),
        scopes: vec![BTreeMap::new()],
        loops: Vec::new(),
        loop_control_depth: 0,
        slot_alloc: SlotAllocator::new(0),
        pushed_scope_starts: Vec::new(),
        blocks: Vec::new(),
        current: None,
        labels: BTreeMap::new(),
        reachable_labels: BTreeSet::new(),
        label_scopes: Vec::new(),
        label_positions: Vec::new(),
        goto_edges: BTreeMap::new(),
        bag,
        recovery_steps,
        last_poison_root: None,
        cascade_recorded_in_expr: false,
        expr_depth: 0,
        block_depth: 0,
        last_terminator_span: None,
        last_stmt_had_fallthrough_attr: false,
        stmt_expr_depth: usize::MAX,
        stmt_expr_result_ty: None,
        int128_reported: false,
        const_dead: 0,
        flow_restored_fallthrough: false,
        truthy_locals: Vec::new(),
        flow_truthy: Vec::new(),
        flag_implies: BTreeMap::new(),
        predicate_paths_enabled: false,
        predicate_arg_vars: BTreeMap::new(),
        shadow_saves: vec![BTreeMap::new()],
        asm_goto: AsmGotoCtx::default(),
        block_fn_scopes: vec![BTreeMap::new()],
        origin_proofs_enabled: false,
        origin_fact_frames: Vec::new(),
        conditional_expr_depth: 0,
    };
    lowerer.current = Some(lowerer.new_block());
    let refs = super::global_init_refs_fn::referenced_cells(owned, symbols.globals);
    let ref_cells = super::global_init_refs_fn::bind_interface_refs(&mut lowerer, &refs)?;
    // Bind EVERY owned global to its program-level cell before lowering any
    // initializer: cyclic initializer references (`console <-> uart_driver`,
    // `init_signals <-> init_task`) fall back to declaration order, so an
    // initializer may name a cell whose own initializer runs later.
    for gv in owned {
        if lowerer.scopes[0].contains_key(&gv.name) {
            continue;
        }
        let cell_ptr_ty = C11Type::Pointer {
            target: Box::new(gv.ty.clone()),
            quals: Qualifiers::default(),
        };
        let cell_ptr_ir = lowerer.env.intern_ir(&cell_ptr_ty);
        let slot = lowerer.alloc_persistent_slot(&cell_ptr_ty, gv.span.clone())?;
        lowerer.emit(InstructionV2::GlobalCell {
            name: gv.name.clone(),
            ptr_ty: cell_ptr_ir,
            source: lowerer.span(&gv.span),
        });
        lowerer.emit(InstructionV2::StoreLocal(slot));
        // C11 6.2.1p7: a file-scope declarator is in scope from the end of
        // its own declarator, so a self-referential initializer
        // (`LIST_HEAD(name)`, `DECLARE_WORK`, `DEFINE_SRCU`, ...) must bind
        // the global cell before the initializer is lowered.
        lowerer.scopes[0].insert(
            gv.name.clone(),
            Local::new(
                slot,
                gv.ty.clone(),
                gv.quals,
                true,
                false,
                true,
                gv.span.clone(),
                InitState::Initialized,
            ),
        );
    }
    // Run initializers in dependency order (order_all_globals), mirroring the
    // per-function prologue in `lower_impl_fn`.
    for gv in owned {
        let Some(slot) = lowerer.scopes[0].get(&gv.name).map(|loc| loc.slot) else {
            continue;
        };
        let cell_ptr_ty = C11Type::Pointer {
            target: Box::new(gv.ty.clone()),
            quals: Qualifiers::default(),
        };
        let cell_ptr_ir = lowerer.env.intern_ir(&cell_ptr_ty);
        // r18-c88: re-bind the cell pointer at the head of this cell's
        // initializer run. All bindings are hoisted above (for cyclic and
        // forward initializers), so this idempotent pair carries the per-cell
        // boundary LIR uses to classify const replay segments.
        lowerer.emit(InstructionV2::GlobalCell {
            name: gv.name.clone(),
            ptr_ty: cell_ptr_ir,
            source: lowerer.span(&gv.span),
        });
        lowerer.emit(InstructionV2::StoreLocal(slot));
        if let Some(init_toks) = &gv.init_tokens {
            let saved_tokens = std::mem::replace(&mut lowerer.tokens, init_toks.as_slice());
            let saved_index = std::mem::replace(&mut lowerer.index, 0);
            let saved_len = std::mem::replace(
                &mut lowerer.source_len,
                init_toks.last().map_or(gv.span.end, |t| t.span.end),
            );
            // r18-c74: label token indices are relative to the active token
            // slice, so do not carry them across initializer token swaps.
            let saved_label_positions = std::mem::take(&mut lowerer.label_positions);
            let init_item = lowerer.parse_initializer();
            lowerer.tokens = saved_tokens;
            lowerer.index = saved_index;
            lowerer.source_len = saved_len;
            lowerer.label_positions = saved_label_positions;
            let init_item = init_item?;
            if !lowerer.lower_global_flex_initializer(&init_item, gv, slot, cell_ptr_ir)? {
                lowerer.emit(InstructionV2::LoadLocal(slot));
                lowerer.lower_initializer(&init_item, &gv.ty, &gv.span)?;
                lowerer.emit(InstructionV2::StorePtrAt {
                    ptr_ty: cell_ptr_ir,
                    volatile: gv.quals.is_volatile,
                    atomic: gv.quals.is_atomic,
                    source: lowerer.span(&gv.span),
                });
            }
        }
        if gv.quals.is_const {
            lowerer.emit(InstructionV2::LoadLocal(slot));
            lowerer.emit(InstructionV2::MarkReadonly {
                ptr_ty: cell_ptr_ir,
            });
        }
    }
    lowerer.end(TerminatorV2::Return { count: 0 });
    let rem = lowerer.recovery_steps;
    let mut blocks = lowerer.blocks;
    for block in blocks.iter_mut() {
        block.instructions = super::global_init_refs_fn::rewrite_interface_refs(
            std::mem::take(&mut block.instructions),
            &ref_cells,
        );
    }
    Ok((
        FunctionIrV2 {
            name: name.to_owned(),
            params: Vec::new(),
            results: Vec::new(),
            entry: 0,
            blocks,
        },
        rem,
    ))
}
