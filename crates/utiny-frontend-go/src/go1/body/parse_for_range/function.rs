use super::*;

use utiny_frontends_common::DepthGuard;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn parse_range_function(
        &mut self,
        coll: &Expr,
        coll_ty: GoType,
        under: GoType,
        rspan: std::ops::Range<usize>,
        _i64_id: TypeId,
        key_var: Option<Option<&'a Token<'a>>>,
        val_var: Option<Option<&'a Token<'a>>>,
        _is_short: bool,
    ) -> Go1Result<Option<bool>> {
        // Go 1.23: Range-over-function iterators (`iter.Seq[V]` / `iter.Seq2[K, V]` / `func(func(...) bool)`)
        if let GoType::Func {
            params: ref seq_params,
            results: ref seq_results,
        } = under
        {
            if seq_params.len() == 1 && seq_results.is_empty() {
                if let GoType::Func {
                    params: yield_params,
                    results: yield_results,
                } = self.env.underlying(&seq_params[0]).clone()
                {
                    if yield_results == vec![GoType::Bool] && yield_params.len() <= 2 {
                        let yield_func_ty = seq_params[0].clone();
                        let yield_func_ir = self.env.intern_ir(&yield_func_ty);
                        // Capture loop body tokens `{ ... }`
                        let remaining = self.cursor.tokens.as_slice();
                        self.cursor.expect("{")?;
                        let mut depth = 1_usize;
                        while depth != 0 {
                            let t = self
                                .cursor
                                .tokens
                                .next()
                                .ok_or_else(|| self.cursor.error("expected '}'"))?;
                            match t.text {
                                "{" => depth += 1,
                                "}" => depth -= 1,
                                _ => {}
                            }
                        }
                        let body_tokens = &remaining[..remaining.len() - self.cursor.tokens.len()];

                        // Determine outer captured locals referenced in body_tokens
                        let mut referenced: BTreeSet<&str> = BTreeSet::new();
                        for t in body_tokens {
                            if is_identifier(t.text) {
                                referenced.insert(t.text);
                            }
                        }
                        let mut captured: Vec<(String, Local)> = Vec::new();
                        let mut seen_cap: BTreeSet<String> = BTreeSet::new();
                        let bound_k = key_var.flatten().map(|t| t.text);
                        let bound_v = val_var.flatten().map(|t| t.text);
                        for scope in self.scopes.iter().rev() {
                            for (name, loc) in scope {
                                if referenced.contains(name.as_str())
                                    && bound_k != Some(name.as_str())
                                    && bound_v != Some(name.as_str())
                                    && !seen_cap.contains(name)
                                {
                                    seen_cap.insert(name.clone());
                                    captured.push((name.clone(), loc.clone()));
                                }
                            }
                        }
                        captured.sort_by(|a, b| a.0.cmp(&b.0));

                        let env_info = self.build_yield_env(captured, rspan.clone());

                        let (child_escaped, child_captured) =
                            collect_escaped_names(body_tokens, self.env);
                        let end_pos = body_tokens.last().map_or(rspan.end, |t| t.span.end);
                        let child_results = vec![GoType::Bool];
                        let has_env = env_info.is_some();
                        let mut child = FnLowerer {
                            cursor: Cursor::new(body_tokens, self.cursor.file, end_pos),
                            definitions: self.definitions,
                            indices: self.indices,
                            pkg_consts: self.pkg_consts,
                            templates: self.templates,
                            env: self.env,
                            results: &child_results,
                            function: self.function,
                            facts: None,
                            emit_ir: self.emit_ir,
                            escaped: child_escaped,
                            captured_in_closure: child_captured,
                            scopes: vec![BTreeMap::new()],
                            local_consts: self.local_consts.clone(),
                            loops: Vec::new(),
                            blocks: Vec::new(),
                            current_block: None,
                            next_slot: (if has_env { 1 } else { 0 }) + yield_params.len(),
                            next_select_site: 0,
                            iota: self.iota,
                            named_results: Vec::new(),
                            bag: None,
                            recovery_steps: 0,
                            expr_depth: DepthGuard::new(MAX_PARSE_DEPTH),
                            block_depth: DepthGuard::new(MAX_PARSE_DEPTH),
                            has_defer: false,
                            recover_block: None,
                            in_yield_range: true,
                            pending_label: None,
                        };
                        if child.emit_ir {
                            child.current_block = Some(child.new_block());
                        }
                        if let Some((env_ptr_ir, _, ref caps)) = env_info {
                            for (idx, (cname, outer_loc)) in caps.iter().enumerate() {
                                let cptr_ty = GoType::Pointer(Box::new(outer_loc.ty.clone()));
                                let _cptr_ir = child.env.intern_ir(&cptr_ty);
                                let ptr_to_cptr =
                                    child.env.intern_ir(&GoType::Pointer(Box::new(cptr_ty)));
                                let local_cell_slot = child.new_local(
                                    &GoType::Pointer(Box::new(outer_loc.ty.clone())),
                                    outer_loc.declaration.clone(),
                                )?;
                                child.emit(InstructionV2::LoadLocal(0));
                                child.emit(InstructionV2::FieldPtr {
                                    ptr_ty: env_ptr_ir,
                                    field_idx: idx,
                                    out_ptr_ty: ptr_to_cptr,
                                });
                                child.emit(InstructionV2::LoadPtrAt {
                                    ptr_ty: ptr_to_cptr,
                                    volatile: false,
                                    atomic: false,
                                    source: child.span(&outer_loc.declaration),
                                });
                                child.emit(InstructionV2::StoreLocal(local_cell_slot));
                                child.scopes[0].insert(
                                    cname.clone(),
                                    Local::param(
                                        local_cell_slot,
                                        outer_loc.ty.clone(),
                                        true,
                                        outer_loc.declaration.clone(),
                                    ),
                                );
                            }
                        }
                        let param_base = if has_env { 1 } else { 0 };
                        if let Some(Some(ktok)) = key_var {
                            if let Some(kty) = yield_params.first() {
                                child.scopes[0].insert(
                                    ktok.text.to_owned(),
                                    Local::param(param_base, kty.clone(), false, ktok.span.clone()),
                                );
                            }
                        }
                        if let Some(Some(vtok)) = val_var {
                            if let Some(vty) = yield_params.get(1) {
                                child.scopes[0].insert(
                                    vtok.text.to_owned(),
                                    Local::param(
                                        param_base + 1,
                                        vty.clone(),
                                        false,
                                        vtok.span.clone(),
                                    ),
                                );
                            }
                        }
                        child.parse_block_contents()?;
                        if child.current_block.is_some() {
                            child.emit(InstructionV2::ConstBool(true));
                            child.end_block(TerminatorV2::Return { count: 1 });
                        }
                        let mut fn_params = Vec::new();
                        if let Some((env_ptr_ir, _, _)) = &env_info {
                            fn_params.push(*env_ptr_ir);
                        }
                        for pty in &yield_params {
                            fn_params.push(child.env.intern_ir(pty));
                        }
                        let bool_ir = child.env.table.bool_id();
                        let child_blocks = child.blocks;
                        let yield_fn_name =
                            format!("__yield_closure_{}", self.env.extra_functions.len());
                        let yield_fn_idx = if self.emit_ir {
                            self.env.alloc_extra_fn(FunctionIrV2 {
                                name: yield_fn_name,
                                params: fn_params,
                                results: vec![bool_ir],
                                entry: 0,
                                blocks: child_blocks,
                            })
                        } else {
                            0
                        };

                        // Emit `seq(yield_closure)` in outer function
                        self.emit_expr(coll, &coll_ty)?;
                        self.emit_unwrap_to_underlying(&coll_ty);
                        let env_ptr_ir_opt = if let Some((env_ptr_ir, env_ptr_ty, caps)) = env_info
                        {
                            let GoType::Pointer(ref inner_struct) = env_ptr_ty else {
                                unreachable!()
                            };
                            let env_struct_ir = self.env.intern_ir(inner_struct);
                            let env_slot = self.new_local(&env_ptr_ty, rspan.clone())?;
                            let sp = self.span(&rspan);
                            self.emit(InstructionV2::HeapAllocAt {
                                ptr_ty: env_ptr_ir,
                                count_on_stack: false,
                                source: sp.clone(),
                            });
                            self.emit(InstructionV2::StoreLocal(env_slot));
                            self.emit(InstructionV2::LoadLocal(env_slot));
                            for (_, outer_loc) in &caps {
                                self.emit(InstructionV2::LoadLocal(outer_loc.slot));
                            }
                            self.emit(InstructionV2::MakeStruct { ty: env_struct_ir });
                            self.emit(InstructionV2::StorePtrAt {
                                ptr_ty: env_ptr_ir,
                                volatile: false,
                                atomic: false,
                                source: sp,
                            });
                            self.emit(InstructionV2::LoadLocal(env_slot));
                            Some(env_ptr_ir)
                        } else {
                            None
                        };
                        self.emit(InstructionV2::MakeClosure {
                            func_ty: yield_func_ir,
                            function: yield_fn_idx,
                            env_ptr_ty: env_ptr_ir_opt,
                        });
                        let seq_ir = self.env.intern_ir(&under);
                        self.emit(InstructionV2::CallIndirectAt {
                            func_ty: seq_ir,
                            source: self.span(&rspan),
                        });
                        self.scopes.pop();
                        self.local_consts.pop();
                        return Ok(Some(false));
                    }
                }
            }
        }
        Ok(None)
    }
}
