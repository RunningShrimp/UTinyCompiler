use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn lower_instantiated_body(
        &mut self,
        file: &'a str,
        canonical_name: &str,
        params: &[(&'a Token<'a>, GoType)],
        results: &[GoType],
        result_names: &[Option<&'a Token<'a>>],
        body_tokens: &'a [Token<'a>],
    ) -> Go1Result<Option<FunctionIrV2>> {
        let end = body_tokens.last().map_or(0, |t| t.span.end);
        let (escaped, cap) = collect_escaped_names(body_tokens, self.env);
        let mut child = FnLowerer {
            cursor: Cursor::new(body_tokens, file, end),
            definitions: self.definitions,
            indices: self.indices,
            pkg_consts: self.pkg_consts,
            templates: self.templates,
            env: self.env,
            results,
            function: self.function,
            facts: None,
            emit_ir: self.emit_ir,
            escaped,
            captured_in_closure: cap,
            scopes: vec![BTreeMap::new()],
            local_consts: vec![BTreeMap::new()],
            loops: Vec::new(),
            blocks: Vec::new(),
            current_block: None,
            next_slot: params.len(),
            next_select_site: 0,
            iota: None,
            named_results: Vec::new(),
            bag: None,
            recovery_steps: 0,
            expr_depth: self.expr_depth,
            block_depth: self.block_depth,
            has_defer: false,
            recover_block: None,
            in_yield_range: false,
            pending_label: None,
        };
        if child.emit_ir {
            child.current_block = Some(child.new_block());
        }
        for (slot, (ptok, pty)) in params.iter().enumerate() {
            let (final_slot, is_heap_cell) = if child.escaped.contains(ptok.text) {
                let ptr_ty = GoType::Pointer(Box::new(pty.clone()));
                let ptr_ir = child.env.intern_ir(&ptr_ty);
                let cell_slot = child.new_local(&ptr_ty, ptok.span.clone())?;
                let sp = child.span(&ptok.span);
                child.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: ptr_ir,
                    count_on_stack: false,
                    source: sp.clone(),
                });
                child.emit(InstructionV2::StoreLocal(cell_slot));
                child.emit(InstructionV2::LoadLocal(cell_slot));
                child.emit(InstructionV2::LoadLocal(slot));
                child.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: sp,
                });
                (cell_slot, true)
            } else {
                (slot, false)
            };
            child.scopes[0].insert(
                ptok.text.to_owned(),
                Local::param(final_slot, pty.clone(), is_heap_cell, ptok.span.clone()),
            );
        }
        // Declare zero-initialized named return variables if present
        if result_names.iter().all(Option::is_some) && !result_names.is_empty() {
            for (opt_tok, rty) in result_names.iter().zip(results) {
                let rtok = opt_tok.expect("named result");
                let slot = child.new_local(rty, rtok.span.clone())?;
                let ir_ty = child.env.intern_ir(rty);
                child.emit(InstructionV2::ZeroInit(ir_ty));
                child.emit(InstructionV2::StoreLocal(slot));
                child.scopes[0].insert(
                    rtok.text.to_owned(),
                    Local::named_result(slot, rty.clone(), rtok.span.clone()),
                );
                child.named_results.push(rtok.text.to_owned());
            }
        }
        let terminates = child.parse_block_contents()?;
        if !terminates && !results.is_empty() {
            return Err(go1_error(
                file,
                body_tokens.last().expect("brace").span.clone(),
                "E-CHECK-MISSING-RETURN",
                "type_check",
                format!("generic function {canonical_name:?} can end without returning"),
            ));
        }
        if results.is_empty() && child.current_block.is_some() {
            child.end_block(TerminatorV2::Return { count: 0 });
        }
        let blocks = child.blocks;
        let ir_params = params.iter().map(|(_, t)| self.env.intern_ir(t)).collect();
        let ir_results = results.iter().map(|r| self.env.intern_ir(r)).collect();
        Ok(self.emit_ir.then(|| FunctionIrV2 {
            name: canonical_name.to_owned(),
            params: ir_params,
            results: ir_results,
            entry: 0,
            blocks,
        }))
    }

    pub(super) fn parse_bracket_expr(&mut self, open_span: Range<usize>) -> Go1Result<Expr> {
        if self.cursor.consume("]") {
            let elem_ty = self.cursor.expect_type(self.env)?;
            let slice_ty = GoType::Slice(Box::new(elem_ty.clone()));
            self.env.intern_ir(&slice_ty);
            if self.cursor.consume("(") {
                let inner = self.parse_expr(1)?;
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                return self.check_conversion(slice_ty, inner, open_span.start..end);
            }
            self.cursor.expect("{")?;
            let mut elems = Vec::new();
            while !self.cursor.consume("}") {
                if self.cursor.consume(";") {
                    continue;
                }
                let e = self.parse_composite_element(&elem_ty)?;
                self.check_assignable(&e, &elem_ty, None, "E-TYPE-ARRAY-INIT")?;
                elems.push(e);
                if self.cursor.consume("}") {
                    break;
                }
                self.cursor.expect(",")?;
                let _ = self.cursor.consume(";");
            }
            return Ok(Expr {
                span: open_span,
                ty: Some(slice_ty.clone()),
                multi: Vec::new(),
                kind: ExprKind::SliceLit { slice_ty, elems },
            });
        }
        let inferred = self.cursor.consume("...");
        let declared_len = if inferred {
            None
        } else {
            let ltok = self
                .cursor
                .tokens
                .next()
                .ok_or_else(|| self.cursor.error("expected array length"))?;
            Some(parse_go_array_len(ltok, self.cursor.file)?)
        };
        self.cursor.expect("]")?;
        let elem_ty = self.cursor.expect_type(self.env)?;
        self.cursor.expect("{")?;
        let mut elems = Vec::new();
        while !self.cursor.consume("}") {
            if self.cursor.consume(";") {
                continue;
            }
            let e = self.parse_composite_element(&elem_ty)?;
            self.check_assignable(&e, &elem_ty, None, "E-TYPE-ARRAY-INIT")?;
            elems.push(e);
            if self.cursor.consume("}") {
                break;
            }
            self.cursor.expect(",")?;
            let _ = self.cursor.consume(";");
        }
        let final_len = match declared_len {
            Some(n) => {
                if (elems.len() as u64) > n {
                    return Err(go1_error(
                        self.cursor.file,
                        open_span,
                        "E-TYPE-ARRAY-INIT",
                        "type_check",
                        format!(
                            "array literal has {} elements but declared length is {n}",
                            elems.len()
                        ),
                    ));
                }
                n
            }
            None => elems.len() as u64,
        };
        let arr_ty = GoType::Array(Box::new(elem_ty), final_len);
        self.env.intern_ir(&arr_ty);
        Ok(Expr {
            span: open_span,
            ty: Some(arr_ty.clone()),
            multi: Vec::new(),
            kind: ExprKind::ArrayLit {
                array_ty: arr_ty,
                elems,
            },
        })
    }
}
