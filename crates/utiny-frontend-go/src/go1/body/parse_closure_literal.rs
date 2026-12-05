use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_closure_literal(&mut self, start_span: Range<usize>) -> Go1Result<Expr> {
        self.cursor.expect("(")?;
        let mut param_tokens: Vec<(&'a Token<'a>, GoType)> = Vec::new();
        while !self.cursor.consume(")") {
            let mut names = vec![self.cursor.expect_identifier()?];
            while self.cursor.consume(",") {
                names.push(self.cursor.expect_identifier()?);
            }
            let ty = self.cursor.expect_type(self.env)?;
            for n in names {
                param_tokens.push((n, ty.clone()));
            }
            if self.cursor.consume(")") {
                break;
            }
            self.cursor.expect(",")?;
        }
        let mut results = Vec::new();
        let mut result_names: Vec<Option<&'a Token<'a>>> = Vec::new();
        if self.cursor.consume("(") {
            while !self.cursor.consume(")") {
                let mut rnames: Vec<&'a Token<'a>> = Vec::new();
                let saved = self.cursor.clone();
                if let Some(first) = self.cursor.peek() {
                    if is_identifier(first.text)
                        && GoType::from_builtin_name(first.text).is_none()
                        && self.env.lookup_type(first.text).is_none()
                        && !self.templates.types.contains_key(first.text)
                    {
                        while self.cursor.peek().is_some_and(|t| is_identifier(t.text)) {
                            rnames.push(self.cursor.tokens.next().unwrap());
                            if !self.cursor.consume(",") {
                                break;
                            }
                        }
                        if self
                            .cursor
                            .peek()
                            .is_some_and(|t| t.text != ")" && t.text != ",")
                        {
                            // named return parameter(s)
                        } else {
                            self.cursor = saved;
                            rnames.clear();
                        }
                    }
                }
                let ty = self
                    .consume_type_with_generics()?
                    .ok_or_else(|| self.cursor.error("expected closure return type"))?;
                if rnames.is_empty() {
                    results.push(ty);
                    result_names.push(None);
                } else {
                    for rn in rnames {
                        results.push(ty.clone());
                        result_names.push(Some(rn));
                    }
                }
                if self.cursor.consume(")") {
                    break;
                }
                self.cursor.expect(",")?;
            }
        } else if let Some(ty) = self.consume_type_with_generics()? {
            results.push(ty);
            result_names.push(None);
        }

        // Capture body token slice `{ ... }`
        let remaining = self.cursor.tokens.as_slice();
        self.cursor.expect("{")?;
        let mut depth = 1_usize;
        while depth != 0 {
            let tok = self
                .cursor
                .tokens
                .next()
                .ok_or_else(|| self.cursor.error("expected '}' in closure literal"))?;
            match tok.text {
                "{" => depth += 1,
                "}" => depth -= 1,
                _ => {}
            }
        }
        let body_tokens = &remaining[..remaining.len() - self.cursor.tokens.len()];
        let end = body_tokens.last().map_or(start_span.end, |t| t.span.end);

        // Identify free outer variables referenced inside closure body
        let param_names: BTreeSet<&str> = param_tokens
            .iter()
            .map(|(t, _)| t.text)
            .chain(result_names.iter().flatten().map(|t| t.text))
            .collect();
        let mut referenced: BTreeSet<&str> = BTreeSet::new();
        for tok in body_tokens {
            if is_identifier(tok.text) && !param_names.contains(tok.text) {
                referenced.insert(tok.text);
            }
        }
        let mut captured: Vec<(String, Local)> = Vec::new();
        for name in referenced {
            if let Some(loc) = self.find_local(name) {
                captured.push((name.to_owned(), loc));
            }
        }

        // Build optional capture environment struct `*CaptureEnv`
        let (env_struct, env_ptr_ty) = if captured.is_empty() {
            (None, None)
        } else {
            let env_name = format!("__closure_env_{}", self.env.structs.len());
            let mut fields = Vec::with_capacity(captured.len());
            let mut ir_fields = Vec::with_capacity(captured.len());
            let mut cap_slots = Vec::with_capacity(captured.len());
            for (idx, (cname, loc)) in captured.iter().enumerate() {
                let cptr_ty = GoType::Pointer(Box::new(loc.ty.clone()));
                let cptr_ir = self.env.intern_ir(&cptr_ty);
                let off = (idx as u64) * 8;
                fields.push(GoStructField {
                    name: cname.clone(),
                    ty: cptr_ty.clone(),
                    embedded: false,
                    byte_offset: off,
                });
                ir_fields.push(StructFieldDef {
                    name: cname.clone(),
                    ty: cptr_ir,
                    byte_offset: off,
                    bitfield: None,
                    embedded: false,
                });
                cap_slots.push((loc.slot, cptr_ty));
            }
            let size = (captured.len() as u64) * 8;
            let def_digest = digest_bytes(format!("go1.cenv:{env_name}:{ir_fields:?}").as_bytes());
            let ir_id = self.env.table.intern(TypeKind::Struct {
                nominal_id: NominalId {
                    profile: GO1_PROFILE.to_owned(),
                    file: self.cursor.file.to_owned(),
                    name: env_name.clone(),
                    def_digest: def_digest.clone(),
                },
                fields: ir_fields,
                size,
                align: 8,
                has_flex_array: false,
            });
            let sid = self.env.structs.len();
            self.env.structs.push(GoStructDef {
                name: env_name,
                file: self.cursor.file.to_owned(),
                span: start_span.clone(),
                fields,
                size,
                align: 8,
                ir_id,
                def_digest,
            });
            let ptr_ty = GoType::Pointer(Box::new(GoType::Struct(sid)));
            self.env.intern_ir(&ptr_ty);
            (Some((sid, ptr_ty.clone(), cap_slots)), Some(ptr_ty))
        };

        let func_ty = GoType::Func {
            params: param_tokens.iter().map(|(_, ty)| ty.clone()).collect(),
            results: results.clone(),
        };
        self.env.intern_ir(&func_ty);

        // Lower closure body with child FnLowerer
        let (child_escaped, child_cap) = collect_escaped_names(body_tokens, self.env);
        let param_offset = usize::from(env_ptr_ty.is_some());
        let closure_name = format!(
            "__closure${}${}",
            self.function,
            self.env.extra_functions.len()
        );
        let mut child = FnLowerer {
            cursor: Cursor::new(body_tokens, self.cursor.file, end),
            definitions: self.definitions,
            indices: self.indices,
            pkg_consts: self.pkg_consts,
            templates: self.templates,
            env: self.env,
            results: &results,
            function: self.function,
            facts: None,
            emit_ir: self.emit_ir,
            escaped: child_escaped,
            captured_in_closure: child_cap,
            scopes: vec![BTreeMap::new()],
            local_consts: vec![BTreeMap::new()],
            loops: Vec::new(),
            blocks: Vec::new(),
            current_block: None,
            next_slot: param_offset + param_tokens.len(),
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
        for (rname_opt, rty) in result_names.iter().zip(&results) {
            if let Some(rtok) = rname_opt {
                child.declare_local(rtok, rty.clone(), None)?;
                child.named_results.push(rtok.text.to_owned());
            }
        }
        // Unpack captured cell pointers from env_ptr (slot 0) into child locals
        if let Some(ref ept) = env_ptr_ty {
            let ept_ir = child.env.intern_ir(ept);
            for (idx, (cname, outer_loc)) in captured.iter().enumerate() {
                let cptr_ty = GoType::Pointer(Box::new(outer_loc.ty.clone()));
                let cptr_ir = child.env.intern_ir(&cptr_ty);
                let cell_slot = child.new_local(&cptr_ty, start_span.clone())?;
                child.emit(InstructionV2::LoadLocal(0));
                child.emit(InstructionV2::FieldPtr {
                    ptr_ty: ept_ir,
                    field_idx: idx,
                    out_ptr_ty: cptr_ir,
                });
                let ptr_to_cptr = child.env.intern_ir(&GoType::Pointer(Box::new(cptr_ty)));
                let _ = ptr_to_cptr;
                // Wait: FieldPtr yields *(*T) i.e. pointer to the field storing *T!
                let field_ptr_ty =
                    GoType::Pointer(Box::new(GoType::Pointer(Box::new(outer_loc.ty.clone()))));
                let field_ptr_ir = child.env.intern_ir(&field_ptr_ty);
                // Replace last FieldPtr out_ptr_ty with field_ptr_ir
                if let Some(blk_idx) = child.current_block {
                    if let Some(InstructionV2::FieldPtr { out_ptr_ty, .. }) =
                        child.blocks[blk_idx].instructions.last_mut()
                    {
                        *out_ptr_ty = field_ptr_ir;
                    }
                }
                child.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: field_ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: child.span(&start_span),
                });
                child.emit(InstructionV2::StoreLocal(cell_slot));
                child.scopes[0].insert(
                    cname.clone(),
                    Local::param(
                        cell_slot,
                        outer_loc.ty.clone(),
                        true,
                        outer_loc.declaration.clone(),
                    ),
                );
            }
        }
        // Bind closure parameters
        for (i, (ptok, pty)) in param_tokens.iter().enumerate() {
            let pslot = param_offset + i;
            let final_slot = if child.escaped.contains(ptok.text) {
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
                child.emit(InstructionV2::LoadLocal(pslot));
                child.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: sp,
                });
                (cell_slot, true)
            } else {
                (pslot, false)
            };
            child.scopes[0].insert(
                ptok.text.to_owned(),
                Local::param(final_slot.0, pty.clone(), final_slot.1, ptok.span.clone()),
            );
        }
        let terminates = child.parse_block_contents()?;
        if !terminates && !results.is_empty() {
            return Err(go1_error(
                self.cursor.file,
                start_span.start..end,
                "E-CHECK-MISSING-RETURN",
                "type_check",
                "closure can end without returning a value",
            ));
        }
        if results.is_empty() && child.current_block.is_some() {
            child.end_block(TerminatorV2::Return { count: 0 });
        }
        let blocks = child.blocks;
        let mut ir_params = Vec::with_capacity(param_offset + param_tokens.len());
        if let Some(ref ept) = env_ptr_ty {
            ir_params.push(self.env.intern_ir(ept));
        }
        for (_, pty) in &param_tokens {
            ir_params.push(self.env.intern_ir(pty));
        }
        let ir_results: Vec<_> = results.iter().map(|r| self.env.intern_ir(r)).collect();
        let fn_idx = if self.emit_ir {
            self.env.alloc_extra_fn(FunctionIrV2 {
                name: closure_name,
                params: ir_params,
                results: ir_results,
                entry: 0,
                blocks,
            })
        } else {
            0
        };

        Ok(Expr {
            span: start_span.start..end,
            ty: Some(func_ty.clone()),
            multi: Vec::new(),
            kind: ExprKind::ClosureLit {
                func_ty,
                function: fn_idx,
                env_struct,
            },
        })
    }
}
