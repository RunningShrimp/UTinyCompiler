use super::*;

use utiny_frontends_common::DepthGuard;

#[allow(clippy::too_many_arguments)]
pub(super) fn lower_function_impl<'a>(
    decl: &FunctionDecl<'a>,
    definitions: &BTreeMap<String, FunctionDecl<'a>>,
    indices: &BTreeMap<String, usize>,
    pkg_consts: &BTreeMap<String, ConstDef>,
    templates: &GenericTemplates<'a>,
    env: &mut GoTypeEnv,
    emit_ir: bool,
    facts: Option<&mut AnalysisFacts>,
    mut bag: Option<&mut DiagnosticBag>,
    recovery_steps: usize,
) -> Go1Result<(Option<FunctionIrV2>, usize)> {
    if let Some(init_toks) = decl.synth_init {
        let source_len = init_toks.last().map_or(decl.name.span.end, |t| t.span.end);
        let mut lowerer = FnLowerer {
            cursor: Cursor::new(init_toks, decl.file, source_len),
            definitions,
            indices,
            pkg_consts,
            templates,
            env,
            results: &decl.results,
            function: &decl.canonical_name,
            facts,
            emit_ir,
            escaped: BTreeSet::new(),
            captured_in_closure: BTreeSet::new(),
            scopes: vec![BTreeMap::new()],
            local_consts: vec![BTreeMap::new()],
            loops: Vec::new(),
            blocks: Vec::new(),
            current_block: None,
            next_slot: 0,
            next_select_site: 0,
            iota: None,
            named_results: Vec::new(),
            bag: bag.as_deref_mut(),
            recovery_steps,
            expr_depth: DepthGuard::new(MAX_PARSE_DEPTH),
            block_depth: DepthGuard::new(MAX_PARSE_DEPTH),
            has_defer: false,
            recover_block: None,
            in_yield_range: false,
            pending_label: None,
        };
        if emit_ir {
            lowerer.current_block = Some(lowerer.new_block());
        }
        let target_ty = decl.results[0].clone();
        if init_toks.is_empty() {
            let ir_ty = lowerer.env.intern_ir(&target_ty);
            lowerer.emit(InstructionV2::ZeroInit(ir_ty));
        } else {
            let expr = lowerer.parse_expr(1)?;
            lowerer.emit_expr(&expr, &target_ty)?;
        }
        lowerer.end_block(TerminatorV2::Return { count: 1 });
        let rem = lowerer.recovery_steps;
        let results_ir = vec![lowerer.env.intern_ir(&target_ty)];
        return Ok((
            emit_ir.then(|| FunctionIrV2 {
                name: decl.canonical_name.clone(),
                params: Vec::new(),
                results: results_ir,
                entry: 0,
                blocks: lowerer.blocks,
            }),
            rem,
        ));
    }
    let source_len = decl.body.last().expect("body").span.end;
    let has_defer = decl.body.iter().any(|t| t.text == "defer");
    let (mut escaped, captured_in_closure) = collect_escaped_names(decl.body, env);
    if has_defer {
        for rname in decl.result_names.iter().flatten() {
            escaped.insert(rname.text.to_owned());
        }
    }
    let bag_err_before = bag.as_ref().map_or(0, |b| b.error_count());
    let mut lowerer = FnLowerer {
        cursor: Cursor::new(decl.body, decl.file, source_len),
        definitions,
        indices,
        pkg_consts,
        templates,
        env,
        results: &decl.results,
        function: &decl.canonical_name,
        facts,
        emit_ir,
        escaped,
        captured_in_closure,
        scopes: vec![BTreeMap::new()],
        local_consts: vec![BTreeMap::new()],
        loops: Vec::new(),
        blocks: Vec::new(),
        current_block: None,
        next_slot: decl.params.len(),
        next_select_site: 0,
        iota: None,
        named_results: Vec::new(),
        bag,
        recovery_steps,
        expr_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        block_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        has_defer,
        recover_block: None,
        in_yield_range: false,
        pending_label: None,
    };

    if emit_ir {
        lowerer.current_block = Some(lowerer.new_block());
    }

    for (slot, param) in decl.params.iter().enumerate() {
        let is_unnamed_recv = slot == 0
            && decl.receiver.is_some()
            && (param.name.text == "*" || lowerer.env.lookup_type(param.name.text).is_some());
        if param.name.text == "_" || is_unnamed_recv {
            continue;
        }
        let param_escapes = lowerer.escaped.contains(param.name.text);
        let (final_slot, is_heap_cell) = if param_escapes {
            let ptr_ty = GoType::Pointer(Box::new(param.ty.clone()));
            let ptr_ir = lowerer.env.intern_ir(&ptr_ty);
            let cell_slot = lowerer.new_local(&ptr_ty, param.name.span.clone())?;
            let sp = lowerer.span(&param.name.span);
            lowerer.emit(InstructionV2::HeapAllocAt {
                ptr_ty: ptr_ir,
                count_on_stack: false,
                source: sp.clone(),
            });
            lowerer.emit(InstructionV2::StoreLocal(cell_slot));
            lowerer.emit(InstructionV2::LoadLocal(cell_slot));
            lowerer.emit(InstructionV2::LoadLocal(slot));
            lowerer.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: sp,
            });
            (cell_slot, true)
        } else {
            (slot, false)
        };
        let local = Local::param(
            final_slot,
            param.ty.clone(),
            is_heap_cell,
            param.name.span.clone(),
        );
        if let Some(prev) = lowerer.scopes[0].insert(param.name.text.to_owned(), local) {
            let mut err = go1_error(
                decl.file,
                param.name.span.clone(),
                "E-GO1-BIND",
                "bind",
                format!("duplicate parameter {:?}", param.name.text),
            );
            err.anchor = Some(format!(
                "fn:{}/param:{}",
                decl.canonical_name, param.name.text
            ));
            err.related.push(RelatedSpan::new(
                decl.file,
                prev.declaration.start,
                prev.declaration.end,
                "first declared here",
            ));
            if lowerer.in_recovery_mode() {
                lowerer.push_diag(err);
                continue;
            }
            return Err(err);
        }
        if let Some(facts) = lowerer.facts.as_deref_mut() {
            facts.declare(
                param.name.text,
                decl.file,
                &param.name.span,
                EntityKind::ParameterV2(lowerer.env.display_name(&param.ty)),
            );
        }
    }

    // Bind named return parameters as zero-initialized locals in function scope
    for (rname_opt, rty) in decl.result_names.iter().zip(&decl.results) {
        if let Some(rtok) = rname_opt {
            lowerer.declare_local(rtok, rty.clone(), None)?;
            if let Some(loc) = lowerer.scopes[0].get_mut(rtok.text) {
                loc.is_named_result = true;
                loc.read_count += 1;
            }
            lowerer.named_results.push(rtok.text.to_owned());
        }
    }

    let terminates = lowerer.parse_block_contents()?;
    if let Some(root_scope) = lowerer.scopes.first().cloned() {
        lowerer.check_unused_scope(&root_scope)?;
    }
    let had_fn_errors = lowerer
        .bag
        .as_ref()
        .is_some_and(|b| b.error_count() > bag_err_before);
    if !terminates && !decl.results.is_empty() && !had_fn_errors && !lowerer.has_defer {
        let ret_list: Vec<String> = decl
            .results
            .iter()
            .map(|r| lowerer.env.display_name(r))
            .collect();
        let ret_s = ret_list.join(", ");
        let mut err = go1_error(
            decl.file,
            decl.body.last().expect("closing brace").span.clone(),
            "E-CHECK-MISSING-RETURN",
            "type_check",
            format!(
                "not all control paths in function {:?} return a value",
                decl.name.text
            ),
        );
        err.constraint_id = Some("return.paths".to_owned());
        err.anchor = Some(format!("fn:{}/return", decl.canonical_name));
        err.related.push(
            RelatedSpan::new(
                decl.file,
                decl.name.span.start,
                decl.name.span.end,
                format!("expected `{ret_s}` return value on all paths"),
            )
            .with_kind("declaration"),
        );
        *err.help = vec![format!(
            "add a `return` statement returning `{ret_s}` on all control-flow paths"
        )];
        if lowerer.in_recovery_mode() {
            lowerer.push_diag(err);
        } else {
            return Err(err);
        }
    }
    if decl.results.is_empty() && lowerer.current_block.is_some() {
        if lowerer.has_defer {
            let end_sp = decl.body.last().map_or(0..0, |t| t.span.clone());
            let src = lowerer.span(&end_sp);
            lowerer.emit(InstructionV2::DeferRun { source: src });
        }
        lowerer.end_block(TerminatorV2::Return { count: 0 });
    } else if !decl.results.is_empty() && lowerer.current_block.is_some() && lowerer.has_defer {
        // Function ends after panic() with defer: emit unreachable recover/return tail
        lowerer.emit_named_or_zero_return(&decl.body.last().map_or(0..0, |t| t.span.clone()));
    }

    let rem = lowerer.recovery_steps;
    let should_emit = lowerer.emit_ir && !had_fn_errors;
    let blocks = lowerer.blocks;
    let params = decl.params.iter().map(|p| env.intern_ir(&p.ty)).collect();
    let results = decl.results.iter().map(|r| env.intern_ir(r)).collect();

    Ok((
        should_emit.then(|| FunctionIrV2 {
            name: decl.canonical_name.clone(),
            params,
            results,
            entry: 0,
            blocks,
        }),
        rem,
    ))
}
