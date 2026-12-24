use super::*;

/// Name-resolution view for one function body: fold the per-unit signature
/// log prefix recorded at declaration time into a borrowed lookup map. The
/// values are shared (no `Signature` clone); only the map shell is built.
/// Later log entries overwrite earlier ones, matching the previous
/// `BTreeMap::insert` snapshot semantics for redeclared names.
pub(super) fn fold_visible<'a>(
    log: &'a [(String, Signature)],
    upto: usize,
) -> BTreeMap<&'a str, &'a Signature> {
    let mut map: BTreeMap<&'a str, &'a Signature> = BTreeMap::new();
    for (name, sig) in log.iter().take(upto.min(log.len())) {
        map.insert(name.as_str(), sig);
    }
    map
}

#[allow(clippy::too_many_arguments)]
pub(super) fn lower_impl(
    def: &FunctionDecl,
    sig_logs: &[Vec<(String, Signature)>],
    symbols: &Symbols<'_>,
    env: &mut C11TypeEnv,
    emit_ir: bool,
    mut facts: Option<&mut AnalysisFacts>,
    bag: Option<&mut DiagnosticBag>,
    recovery_steps: usize,
) -> C11Result<(Option<FunctionIrV2>, usize)> {
    let log = sig_logs
        .get(def.unit_log)
        .expect("declaration references its own unit signature log");
    let visible_map = fold_visible(log, def.visible_upto);
    if let Some(facts) = facts.as_deref_mut() {
        for param in &def.params {
            facts.declare(
                &param.name,
                &def.file,
                &param.span,
                EntityKind::ParameterV2(env.display_name(&param.ty)),
            );
        }
    }
    let body_tokens = def.body.as_deref().expect("definition has body");
    let source_len = body_tokens.last().map_or(0, |t| t.span.end);
    let addressed = collect_addressed_names(body_tokens);
    let bag_err_before = bag.as_ref().map_or(0, |b| b.error_count());
    let macro_ranges = env
        .macro_expansion_ranges
        .get(&def.file)
        .map_or(&[][..], Vec::as_slice);
    let predicate_paths_enabled = loop_gate_fn::function_loop_free(body_tokens, macro_ranges);
    let predicate_arg_vars = if predicate_paths_enabled {
        predicate_path_fn::collect_predicate_arg_vars(body_tokens, &env.predicate_summaries)
    } else {
        BTreeMap::new()
    };

    let origin_proofs_enabled = predicate_paths_enabled && pointer_origins_enabled(body_tokens);
    let mut initial_scope = BTreeMap::new();
    for (slot, param) in def.params.iter().enumerate() {
        let mut loc = Local::new(
            slot,
            param.ty.clone(),
            param.quals,
            false,
            true,
            false,
            param.span.clone(),
            InitState::Initialized,
        );
        loc.suppressed_unused = param.maybe_unused;
        initial_scope.insert(param.name.clone(), loc);
    }

    let mut lowerer = BodyLowerer {
        tokens: body_tokens,
        index: 0,
        source_len,
        file: &def.file,
        function: &def.signature.name,
        return_type: def.signature.return_type.clone(),
        function_is_variadic: def.signature.is_variadic,
        variadic_last_param: if def.signature.is_variadic {
            def.params
                .last()
                .map(|p| (p.name.clone(), (def.params.len() - 1) as u32))
        } else {
            None
        },
        visible: &visible_map,
        symbols,
        env,
        facts,
        emit_ir,
        addressed,
        guard_escapes: guard_escapes(body_tokens),
        scopes: vec![initial_scope],
        loops: Vec::new(),
        loop_control_depth: 0,
        slot_alloc: SlotAllocator::new(def.params.len()),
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
        predicate_paths_enabled,
        predicate_arg_vars,
        shadow_saves: vec![BTreeMap::new()],
        asm_goto: AsmGotoCtx::default(),
        block_fn_scopes: vec![BTreeMap::new()],
        origin_proofs_enabled,
        origin_fact_frames: Vec::new(),
        conditional_expr_depth: 0,
    };
    // r18-c54: keep control-flow reachability (`current`) live even in the
    // diagnostic-only pass (`emit_ir == false`). Label goto snapshots,
    // fallthrough reachability and `&&` guard propagation all depend on it;
    // `emit` is already a no-op when `emit_ir` is false.
    lowerer.current = Some(lowerer.new_block());
    // W13-A: a variadic definition's entry block starts with the marker
    // the LIR/c11-emit signature writers turn into `...`.
    if emit_ir && def.signature.is_variadic {
        lowerer.emit(InstructionV2::MarkVariadic);
    }
    // Spill any function parameter whose address is taken (`&param`) into a stack cell
    lowerer.spill_addressed_params(def)?;
    // Shared global cells (R2-01 rework, 2026-12-13): every function binds
    // each referenced file-scope variable to program-level storage via
    // GlobalCell plus a local pointer slot, so all frames observe the same
    // cell. Const globals replay their initializer in EVERY function
    // prologue: C11 6.7.9 makes file-scope initializers constant
    // expressions (no side effects), so replay is idempotent, and the entry
    // TU may not define (nor reference) a const global that a non-entry TU
    // reads — entry-only replay left such cells zero-filled (found via
    // kokke/tiny-AES-c and jibsen/tinf acceptance cases). mem.mark_readonly
    // is idempotent, so re-marking const cells is safe.
    if !symbols.globals.is_empty() {
        let ordered_globals = super::order_globals_fn::order_globals(symbols.globals, body_tokens);
        for gv in ordered_globals {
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
            // Mutable globals initialize exactly once in the synthetic
            // module init function (see body/global_init_fn.rs and the
            // module.init_functions wiring in compile_tu); the per-function
            // prologue only binds the cell pointer so every frame shares the
            // same storage.
            // Const globals replay there too (constant expressions are
            // idempotent and the cell is marked read-only right after the
            // single initializer pass), so the prologue performs NO replay:
            // writing again here would hit the read-only cell (E-VM-CONST-
            // WRITE).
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
    }
    // Mirror parameter declared types into the env scope stack while the body
    // lowers: `typeof(expr)` synthesis (kernel READ_ONCE
    // `typeof(_Generic((v)->counter, ...))` / `__typeof_unqual__((v)->counter)`)
    // resolves identifiers via `local_type_scopes`, which held only block
    // locals before, so parameters fell back to `int` and member access
    // failed. Popped on both exits so a failed body cannot leak names.
    lowerer.env.local_type_scopes.push(
        def.params
            .iter()
            .map(|p| (p.name.clone(), p.ty.clone()))
            .collect(),
    );
    lowerer.env.push_local_enum_scope();
    // The function body is a block scope for tags too (C11 6.2.1): push one
    // layer so every function's local record definitions stay independent.
    lowerer.env.push_local_tag_scope();
    let parsed_block = lowerer.parse_block(false);
    lowerer.env.pop_local_tag_scope();
    lowerer.env.local_type_scopes.pop();
    lowerer.env.pop_local_enum_scope();
    let terminates = parsed_block?;
    if let Some(root_scope) = lowerer.scopes.first().cloned() {
        lowerer.check_unused_scope(&root_scope);
    }
    let had_fn_errors = lowerer
        .bag
        .as_ref()
        .is_some_and(|b| b.error_count() > bag_err_before);
    if !terminates && lowerer.return_type != C11Type::Void && !def.is_entry() && !had_fn_errors {
        let close_span = body_tokens
            .last()
            .map_or_else(|| def.span.clone(), |t| t.span.clone());
        let ret_name = lowerer.env.display_name(&lowerer.return_type);
        let mut err = c11_error(
            &def.file,
            close_span,
            "E-CHECK-MISSING-RETURN",
            "type_check",
            format!("not all control paths return a value of type `{ret_name}`"),
        );
        err.constraint_id = Some("return.paths".to_owned());
        err.anchor = Some(format!("fn:{}/return", def.signature.name));
        err.related.push(
            RelatedSpan::new(
                &def.file,
                def.span.start,
                def.span.end,
                format!("expected `{ret_name}` return value on all paths"),
            )
            .with_kind("declaration"),
        );
        *err.help = vec![format!(
            "add a `return` statement returning `{ret_name}` on all control-flow paths"
        )];
        if lowerer.in_recovery_mode() {
            lowerer.push_diag(err);
        } else {
            return Err(err);
        }
    }
    if def.is_entry() && lowerer.current.is_some() {
        let i32_id = lowerer.env.table.i32_id();
        lowerer.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 0,
        });
        lowerer.end(TerminatorV2::Return { count: 1 });
    } else if lowerer.current.is_some() {
        lowerer.end(TerminatorV2::Return { count: 0 });
    }
    let rem = lowerer.recovery_steps;
    let should_emit = lowerer.emit_ir && !had_fn_errors;
    let blocks = lowerer.blocks;
    let params = def
        .signature
        .params
        .iter()
        .map(|t| env.intern_ir(t))
        .collect();
    let results = if def.signature.return_type == C11Type::Void {
        Vec::new()
    } else {
        vec![env.intern_ir(&def.signature.return_type)]
    };

    Ok((
        should_emit.then(|| FunctionIrV2 {
            name: def.signature.name.clone(),
            params,
            results,
            entry: 0,
            blocks,
        }),
        rem,
    ))
}
