//! Synthetic module-level global initializer (R2-01/R2-02 rework).
//!
//! Mutable file-scope globals must run their initializer EXACTLY ONCE at
//! program start. Per-function prologue replay would reset mutations made by
//! earlier calls, and the entry function only sees its own TU's globals
//! (single-TU view), so cross-TU initializers never ran (found via the
//! DaveGamble/cJSON acceptance case: `static internal_hooks global_hooks` in
//! cJSON.c stayed zero-filled and the first indirect call crashed with
//! E-VM-NULL-CALL). Instead the module emits one synthetic
//! `__utiny_globals_init` function; the linker collects
//! `module.init_functions`, remaps the indices, and prepends a `CallDirect`
//! to each before the linked entry function's first instruction. The linked
//! program does not retain the init list, so runtimes execute it exactly
//! once and the dormant VM `__utiny_globals_init` hook never fires in
//! addition.
//!
//! Const globals also replay their initializer here (their per-function
//! prologue replay stays: constant expressions are idempotent and
//! `mem.mark_readonly` is idempotent), so cross-TU const cells are
//! non-zero even for functions of the entry TU that never reference them.

use super::*;

pub(in crate::c11) const GLOBALS_INIT_FN_NAME: &str = "__utiny_globals_init";

pub(in crate::c11) fn build_global_init_function(
    symbols: &Symbols<'_>,
    env: &mut C11TypeEnv,
    file: &str,
    bag: Option<&mut DiagnosticBag>,
    recovery_steps: usize,
) -> C11Result<(Option<FunctionIrV2>, usize)> {
    // N-01d (2026-12-18): extern-only interface declarations own no storage
    // in this TU — binding them here would put their GlobalCell into the
    // init-segment run and make the emitters treat a cell the next TU owns
    // as TU-defined. Keep them out (order_all_globals dedups by name
    // last-wins, so this preserves the pre-existing tentative-decl order).
    // W9M-3: an initializer may still reference such an object
    // (`global_init_refs_fn`); the reference never makes it TU-defined.
    let ordered = super::order_globals_fn::order_all_globals(symbols.globals)
        .into_iter()
        .filter(|gv| !gv.is_extern_interface)
        .collect::<Vec<_>>();
    if ordered.is_empty() {
        return Ok((None, recovery_steps));
    }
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
        function: GLOBALS_INIT_FN_NAME,
        return_type: C11Type::Void,
        function_is_variadic: false,
        variadic_last_param: None,
        visible: &visible_view,
        symbols,
        env,
        facts: None,
        emit_ir: true,
        addressed: BTreeSet::new(),
        scopes: vec![BTreeMap::new()],
        loops: Vec::new(),
        loop_control_depth: 0,
        next_slot: 0,
        blocks: Vec::new(),
        current: None,
        labels: BTreeMap::new(),
        reachable_labels: BTreeSet::new(),
        label_scopes: Vec::new(),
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
        flag_implies: BTreeMap::new(),
        asm_goto: AsmGotoCtx::default(),
        block_fn_scopes: vec![BTreeMap::new()],
    };
    lowerer.current = Some(lowerer.new_block());
    // W9M-3: the interface objects the initializers name get their slots
    // first, so the initializer lowering sees them; the reads turn back into
    // cell references once the body is lowered.
    let interface_cells = super::global_init_refs_fn::bind_interface_refs(
        &mut lowerer,
        &super::global_init_refs_fn::referenced_interfaces(&ordered, symbols.globals),
    )?;
    // Bind EVERY global to its program-level cell before lowering any
    // initializer: cyclic initializer references (`console <-> uart_driver`,
    // `init_signals <-> init_task`) fall back to declaration order, so an
    // initializer may name a cell whose own initializer runs later.
    for gv in &ordered {
        if lowerer.scopes[0].contains_key(&gv.name) {
            continue;
        }
        let cell_ptr_ty = C11Type::Pointer {
            target: Box::new(gv.ty.clone()),
            quals: Qualifiers::default(),
        };
        let cell_ptr_ir = lowerer.env.intern_ir(&cell_ptr_ty);
        let slot = lowerer.alloc_slot(&cell_ptr_ty, gv.span.clone())?;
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
    for gv in &ordered {
        let Some(slot) = lowerer.scopes[0].get(&gv.name).map(|loc| loc.slot) else {
            continue;
        };
        let cell_ptr_ty = C11Type::Pointer {
            target: Box::new(gv.ty.clone()),
            quals: Qualifiers::default(),
        };
        let cell_ptr_ir = lowerer.env.intern_ir(&cell_ptr_ty);
        if let Some(init_toks) = &gv.init_tokens {
            let saved_tokens = std::mem::replace(&mut lowerer.tokens, init_toks.as_slice());
            let saved_index = std::mem::replace(&mut lowerer.index, 0);
            let saved_len = std::mem::replace(
                &mut lowerer.source_len,
                init_toks.last().map_or(gv.span.end, |t| t.span.end),
            );
            let init_item = lowerer.parse_initializer();
            lowerer.tokens = saved_tokens;
            lowerer.index = saved_index;
            lowerer.source_len = saved_len;
            let init_item = init_item?;
            lowerer.emit(InstructionV2::LoadLocal(slot));
            lowerer.lower_initializer(&init_item, &gv.ty, &gv.span)?;
            lowerer.emit(InstructionV2::StorePtrAt {
                ptr_ty: cell_ptr_ir,
                volatile: gv.quals.is_volatile,
                atomic: gv.quals.is_atomic,
                source: lowerer.span(&gv.span),
            });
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
    if let Some(entry) = blocks.first_mut() {
        entry.instructions = super::global_init_refs_fn::rewrite_interface_refs(
            std::mem::take(&mut entry.instructions),
            &interface_cells,
        );
    }
    Ok((
        Some(FunctionIrV2 {
            name: GLOBALS_INIT_FN_NAME.to_owned(),
            params: Vec::new(),
            results: Vec::new(),
            entry: 0,
            blocks,
        }),
        rem,
    ))
}
