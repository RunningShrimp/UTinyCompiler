use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_named_statement(&mut self) -> Go1Result<()> {
        let first = self.cursor.expect_identifier()?;
        if first.text == "close" && self.cursor.consume("(") {
            let ch_expr = self.parse_expr(1)?;
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect(")")?;
            let cty = ch_expr.concrete_ty();
            let GoType::Chan(_, dir) = self.env.underlying(&cty).clone() else {
                return Err(go1_error(
                    self.cursor.file,
                    ch_expr.span,
                    "E-TYPE-ARGUMENT",
                    "type_check",
                    "close() requires a channel argument",
                ));
            };
            if dir == ChanDir::RecvOnly {
                return Err(go1_error(
                    self.cursor.file,
                    first.span.start..end,
                    "E-TYPE-CHAN-DIR",
                    "type_check",
                    "cannot close receive-only channel",
                ));
            }
            if let ExprKind::Load(slot) | ExprKind::LoadCell { slot, .. } = ch_expr.kind {
                self.set_slot_closed(slot, true, Some(first.span.start..end));
            }
            if self.emit_ir && self.current_block.is_some() {
                self.emit_expr(&ch_expr, &cty)?;
                let u = self.emit_unwrap_to_underlying(&cty);
                let cir = self.env.intern_ir(&u);
                self.emit(InstructionV2::ChanCloseAt {
                    chan_ty: cir,
                    source: self.span(&(first.span.start..end)),
                });
            }
            return Ok(());
        }
        if first.text == "clear" && self.cursor.consume("(") {
            let arg = self.parse_expr(1)?;
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect(")")?;
            let ty = arg.concrete_ty();
            let sp = self.span(&(first.span.start..end));
            match self.env.underlying(&ty).clone() {
                GoType::Map(kty, vty) => {
                    if self.emit_ir && self.current_block.is_some() {
                        let map_under = GoType::Map(kty.clone(), vty.clone());
                        let map_ir = self.env.intern_ir(&map_under);
                        let keys_slice_ty = GoType::Slice(kty);
                        let vals_slice_ty = GoType::Slice(vty);
                        let keys_ir = self.env.intern_ir(&keys_slice_ty);
                        let vals_ir = self.env.intern_ir(&vals_slice_ty);
                        let i64_id = self.env.table.i64_id();
                        let map_slot = self.new_local(&map_under, arg.span.clone())?;
                        self.emit_expr(&arg, &ty)?;
                        self.emit_unwrap_to_underlying(&ty);
                        self.emit(InstructionV2::StoreLocal(map_slot));
                        let keys_slot = self.new_local(&keys_slice_ty, arg.span.clone())?;
                        let vals_slot = self.new_local(&vals_slice_ty, arg.span.clone())?;
                        self.emit(InstructionV2::LoadLocal(map_slot));
                        self.emit(InstructionV2::MapEntriesAt {
                            map_ty: map_ir,
                            keys_slice_ty: keys_ir,
                            vals_slice_ty: vals_ir,
                            source: sp.clone(),
                        });
                        self.emit(InstructionV2::StoreLocal(vals_slot));
                        self.emit(InstructionV2::StoreLocal(keys_slot));
                        let len_slot = self.new_local(&GoType::Int, arg.span.clone())?;
                        self.emit(InstructionV2::LoadLocal(keys_slot));
                        self.emit(InstructionV2::SliceLen(keys_ir));
                        self.emit(InstructionV2::StoreLocal(len_slot));
                        let idx_slot = self.new_local(&GoType::Int, arg.span.clone())?;
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: 0,
                        });
                        self.emit(InstructionV2::StoreLocal(idx_slot));
                        let head = self.current_block.map(|_| self.new_block());
                        let body_b = self.current_block.map(|_| self.new_block());
                        let done_b = self.current_block.map(|_| self.new_block());
                        self.jump_to(head);
                        self.current_block = head;
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        self.emit(InstructionV2::LoadLocal(len_slot));
                        self.emit(InstructionV2::CompareAt {
                            ty: i64_id,
                            op: CompareOpV2::Lt,
                            source: sp.clone(),
                        });
                        if let (Some(b), Some(d)) = (body_b, done_b) {
                            self.end_block(TerminatorV2::Branch {
                                if_true: b,
                                if_false: d,
                            });
                        }
                        self.current_block = body_b;
                        self.emit(InstructionV2::LoadLocal(map_slot));
                        self.emit(InstructionV2::LoadLocal(keys_slot));
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        self.emit(InstructionV2::SliceGetAt {
                            slice_ty: keys_ir,
                            source: sp.clone(),
                        });
                        self.emit(InstructionV2::MapDeleteAt {
                            map_ty: map_ir,
                            source: sp.clone(),
                        });
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: 1,
                        });
                        self.emit(InstructionV2::IntOpAt {
                            ty: i64_id,
                            op: IntOp::Add,
                            overflow: OverflowMode::Wrapping,
                            source: sp,
                        });
                        self.emit(InstructionV2::StoreLocal(idx_slot));
                        self.jump_to(head);
                        self.current_block = done_b;
                    }
                    return Ok(());
                }
                GoType::Slice(ety) => {
                    if self.emit_ir && self.current_block.is_some() {
                        let sir = self.env.intern_ir(&GoType::Slice(ety.clone()));
                        let eir = self.env.intern_ir(&ety);
                        let i64_id = self.env.table.i64_id();
                        let s_slot = self.new_local(&GoType::Slice(ety), arg.span.clone())?;
                        self.emit_expr(&arg, &ty)?;
                        self.emit_unwrap_to_underlying(&ty);
                        self.emit(InstructionV2::StoreLocal(s_slot));
                        let len_slot = self.new_local(&GoType::Int, arg.span.clone())?;
                        self.emit(InstructionV2::LoadLocal(s_slot));
                        self.emit(InstructionV2::SliceLen(sir));
                        self.emit(InstructionV2::StoreLocal(len_slot));
                        let idx_slot = self.new_local(&GoType::Int, arg.span.clone())?;
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: 0,
                        });
                        self.emit(InstructionV2::StoreLocal(idx_slot));
                        let head = self.current_block.map(|_| self.new_block());
                        let body_b = self.current_block.map(|_| self.new_block());
                        let done_b = self.current_block.map(|_| self.new_block());
                        self.jump_to(head);
                        self.current_block = head;
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        self.emit(InstructionV2::LoadLocal(len_slot));
                        self.emit(InstructionV2::CompareAt {
                            ty: i64_id,
                            op: CompareOpV2::Lt,
                            source: sp.clone(),
                        });
                        if let (Some(b), Some(d)) = (body_b, done_b) {
                            self.end_block(TerminatorV2::Branch {
                                if_true: b,
                                if_false: d,
                            });
                        }
                        self.current_block = body_b;
                        self.emit(InstructionV2::LoadLocal(s_slot));
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        self.emit(InstructionV2::ZeroInit(eir));
                        self.emit(InstructionV2::SliceSetAt {
                            slice_ty: sir,
                            source: sp.clone(),
                        });
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: 1,
                        });
                        self.emit(InstructionV2::IntOpAt {
                            ty: i64_id,
                            op: IntOp::Add,
                            overflow: OverflowMode::Wrapping,
                            source: sp,
                        });
                        self.emit(InstructionV2::StoreLocal(idx_slot));
                        self.jump_to(head);
                        self.current_block = done_b;
                    }
                    return Ok(());
                }
                _ => {
                    return Err(go1_error(
                        self.cursor.file,
                        arg.span,
                        "E-TYPE-ARGUMENT",
                        "type_check",
                        "clear() requires a map or slice argument",
                    ));
                }
            }
        }
        if first.text == "panic" && self.cursor.consume("(") {
            let msg = self.parse_expr(1)?;
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect(")")?;
            let any_ty = GoType::Interface(0);
            if self.emit_ir && self.current_block.is_some() {
                self.emit_expr(&msg, &any_ty)?;
                let any_ir = self.env.intern_ir(&any_ty);
                self.emit(InstructionV2::PanicAt {
                    any_ty: any_ir,
                    source: self.span(&(first.span.start..end)),
                });
            }
            return Ok(());
        }
        if first.text == "copy" && self.cursor.consume("(") {
            let dst = self.parse_expr(1)?;
            self.cursor.expect(",")?;
            let src = self.parse_expr(1)?;
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect(")")?;
            let dty = dst.concrete_ty();
            let sty = src.concrete_ty();
            if dty != sty || !matches!(self.env.underlying(&dty), GoType::Slice(_)) {
                return Err(go1_error(
                    self.cursor.file,
                    first.span.start..end,
                    "E-TYPE-ARGUMENT",
                    "type_check",
                    "copy() requires matching slice types",
                ));
            }
            let copy_expr = Expr {
                span: first.span.start..end,
                ty: Some(GoType::Int),
                multi: Vec::new(),
                kind: ExprKind::BuiltinCopy {
                    dst: Box::new(dst),
                    src: Box::new(src),
                    slice_ty: dty,
                },
            };
            self.emit_expr(&copy_expr, &GoType::Int)?;
            self.emit(InstructionV2::Drop);
            return Ok(());
        }
        if first.text == "delete" && self.cursor.consume("(") {
            let map_expr = self.parse_expr(1)?;
            self.cursor.expect(",")?;
            let key_expr = self.parse_expr(1)?;
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect(")")?;
            let mty = map_expr.concrete_ty();
            let GoType::Map(kty, _) = self.env.underlying(&mty).clone() else {
                return Err(go1_error(
                    self.cursor.file,
                    map_expr.span,
                    "E-TYPE-ARGUMENT",
                    "type_check",
                    "delete() first argument must be a map",
                ));
            };
            self.check_assignable(&key_expr, &kty, None, "E-TYPE-ARGUMENT")?;
            if self.emit_ir && self.current_block.is_some() {
                self.emit_expr(&map_expr, &mty)?;
                self.emit_unwrap_to_underlying(&mty);
                self.emit_expr(&key_expr, &kty)?;
                let map_under = self.env.underlying(&mty).clone();
                let map_ir = self.env.intern_ir(&map_under);
                self.emit(InstructionV2::MapDeleteAt {
                    map_ty: map_ir,
                    source: self.span(&(first.span.start..end)),
                });
            }
            return Ok(());
        }
        if self.templates.funcs.contains_key(first.text)
            && self
                .cursor
                .peek()
                .is_some_and(|t| matches!(t.text, "(" | "["))
        {
            let call = self.parse_generic_call(first)?;
            self.emit_multi_expr(&call)?;
            let drop_count = if !call.multi.is_empty() {
                call.multi.len()
            } else if call.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
                1
            } else {
                0
            };
            for _ in 0..drop_count {
                self.emit(InstructionV2::Drop);
            }
            return Ok(());
        }
        if self.cursor.consume("(") {
            let call = if let Some(local) = self.find_local(first.text) {
                self.mark_local_read(first.text);
                let callee = Expr {
                    span: first.span.clone(),
                    ty: Some(local.ty.clone()),
                    multi: Vec::new(),
                    kind: if local.is_heap_cell {
                        ExprKind::LoadCell {
                            slot: local.slot,
                            ty: local.ty,
                        }
                    } else {
                        ExprKind::Load(local.slot)
                    },
                };
                self.parse_indirect_call(callee)?
            } else {
                self.parse_call(first)?
            };
            self.emit_multi_expr(&call)?;
            let drop_count = if !call.multi.is_empty() {
                call.multi.len()
            } else if call.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
                1
            } else {
                0
            };
            for _ in 0..drop_count {
                self.emit(InstructionV2::Drop);
            }
            return Ok(());
        }
        if self.cursor.consume(",") {
            return self.parse_multi_assign_rest(vec![Some(first)]);
        }
        if self.cursor.consume(":=") {
            let expr_start = self.cursor.tokens.as_slice();
            let expr = match self.parse_expr(1) {
                Ok(e) => e,
                Err(mut err) if self.in_recovery_mode() => {
                    if err.anchor.is_none() {
                        err.anchor = Some(format!("fn:{}/var:{}", self.function, first.text));
                    }
                    let fp = self.push_diag(err);
                    self.poison_local_symbol(first.text, &fp);
                    self.skip_failed_expr_tail(expr_start);
                    return self.bind_poisoned_local(first, Some(fp));
                }
                Err(err) => return Err(err),
            };
            if expr.is_poisoned() {
                let (root_fp, _) = expr.poison_info();
                if let Some(ref fp) = root_fp {
                    self.poison_local_symbol(first.text, fp);
                }
                return self.bind_poisoned_local(first, root_fp);
            }
            let ty = self.resolve_expr_type(&expr, None)?;
            return self.declare_local(first, ty, Some(&expr));
        }

        // Parse optional postfix selector/index/call chain on `first` (supports locals AND package-level vars!)
        let pkgvar_name = format!("__utiny_pkgvar_{}", first.text);
        if self.find_local(first.text).is_none() {
            if let Some(vdecl) = self.definitions.get(&pkgvar_name) {
                if let Some(&vidx) = self.indices.get(&pkgvar_name) {
                    let ty = vdecl.results.first().cloned().unwrap_or(GoType::Unit);
                    let mut lhs = Expr {
                        span: first.span.clone(),
                        ty: Some(ty),
                        multi: Vec::new(),
                        kind: ExprKind::CallDirectTyped {
                            function: vidx,
                            param_tys: Vec::new(),
                            args: Vec::new(),
                        },
                    };
                    lhs = self.parse_postfix(lhs)?;
                    if matches!(
                        lhs.kind,
                        ExprKind::CallMethod { .. }
                            | ExprKind::CallInterface { .. }
                            | ExprKind::CallIndirect { .. }
                            | ExprKind::CallDirectTyped { .. }
                    ) {
                        self.emit_multi_expr(&lhs)?;
                        let drop_count = if !lhs.multi.is_empty() {
                            lhs.multi.len()
                        } else if lhs.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
                            1
                        } else {
                            0
                        };
                        for _ in 0..drop_count {
                            self.emit(InstructionV2::Drop);
                        }
                        return Ok(());
                    }
                }
            }
        }
        let loc = self.lookup_local(first)?;
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.local(self.cursor.file, &first.span, &loc.declaration);
        }
        let mut lhs = if loc.ty.is_poisoned() {
            Expr::error_expr(first.span.clone(), loc.poison_root.clone(), false)
        } else {
            Expr {
                span: first.span.clone(),
                ty: Some(loc.ty.clone()),
                multi: Vec::new(),
                kind: if loc.is_heap_cell {
                    ExprKind::LoadCell {
                        slot: loc.slot,
                        ty: loc.ty.clone(),
                    }
                } else {
                    ExprKind::Load(loc.slot)
                },
            }
        };
        lhs = self.parse_postfix(lhs)?;

        if self.cursor.consume(",") {
            // General multi-lvalue assignment: e.g. `arr[index], arr[i] = arr[i], arr[index]`
            let mut lhs_items: Vec<(Expr, Local)> = vec![(lhs, loc)];
            loop {
                let next_tok = self.cursor.expect_identifier()?;
                let next_loc = self.lookup_local(next_tok)?;
                let base = Expr {
                    span: next_tok.span.clone(),
                    ty: Some(next_loc.ty.clone()),
                    multi: Vec::new(),
                    kind: if next_loc.is_heap_cell {
                        ExprKind::LoadCell {
                            slot: next_loc.slot,
                            ty: next_loc.ty.clone(),
                        }
                    } else {
                        ExprKind::Load(next_loc.slot)
                    },
                };
                let full_lhs = self.parse_postfix(base)?;
                lhs_items.push((full_lhs, next_loc));
                if !self.cursor.consume(",") {
                    break;
                }
            }
            self.cursor.expect("=")?;
            let mut rhs_list = Vec::new();
            loop {
                rhs_list.push(self.parse_expr(1)?);
                if !self.cursor.consume(",") {
                    break;
                }
            }
            if rhs_list.len() == 1 && rhs_list[0].multi.len() == lhs_items.len() {
                let r_expr = &rhs_list[0];
                let mut temp_slots = Vec::with_capacity(lhs_items.len());
                for ((l_expr, _), actual_ty) in lhs_items.iter().zip(&r_expr.multi) {
                    let lty = l_expr.concrete_ty();
                    if actual_ty != &lty {
                        return Err(type_mismatch(
                            self.cursor.file,
                            r_expr.span.clone(),
                            "E-TYPE-ASSIGN",
                            &lty,
                            actual_ty,
                            self.env,
                            "type.assign.exact",
                            "type.assign.exact",
                        ));
                    }
                    temp_slots.push((self.new_local(&lty, r_expr.span.clone())?, lty));
                }
                self.emit_multi_expr(r_expr)?;
                for (slot, _) in temp_slots.iter().rev() {
                    self.emit(InstructionV2::StoreLocal(*slot));
                }
                for ((l_expr, l_loc), (slot, lty)) in lhs_items.iter().zip(temp_slots) {
                    let tmp = Expr {
                        span: r_expr.span.clone(),
                        ty: Some(lty),
                        multi: Vec::new(),
                        kind: ExprKind::Load(slot),
                    };
                    self.store_lvalue(l_expr, &tmp, l_loc)?;
                }
                return Ok(());
            }
            if rhs_list.len() != lhs_items.len() {
                return Err(go1_error(
                    self.cursor.file,
                    rhs_list[0].span.clone(),
                    "E-TYPE-ASSIGN",
                    "type_check",
                    format!(
                        "assignment count mismatch: {} targets but {} values",
                        lhs_items.len(),
                        rhs_list.len()
                    ),
                ));
            }
            let mut temp_loads = Vec::with_capacity(lhs_items.len());
            for ((l_expr, _), r_expr) in lhs_items.iter().zip(&rhs_list) {
                let lty = l_expr.concrete_ty();
                self.check_assignable(r_expr, &lty, None, "E-TYPE-ASSIGN")?;
                let slot = self.new_local(&lty, r_expr.span.clone())?;
                self.emit_expr(r_expr, &lty)?;
                self.emit(InstructionV2::StoreLocal(slot));
                temp_loads.push(Expr {
                    span: r_expr.span.clone(),
                    ty: Some(lty),
                    multi: Vec::new(),
                    kind: ExprKind::Load(slot),
                });
            }
            for ((l_expr, l_loc), tmp) in lhs_items.iter().zip(&temp_loads) {
                self.store_lvalue(l_expr, tmp, l_loc)?;
            }
            return Ok(());
        }

        if self.cursor.consume("<-") {
            let raw_val = self.parse_expr(1)?;
            let cty = lhs.concrete_ty();
            let GoType::Chan(elem_ty, dir) = self.env.underlying(&cty).clone() else {
                return Err(go1_error(
                    self.cursor.file,
                    lhs.span,
                    "E-TYPE-OPERATOR",
                    "type_check",
                    format!(
                        "cannot send to non-channel type {}",
                        self.env.display_name(&cty)
                    ),
                ));
            };
            let val = self.resolve_generic_func_ref(raw_val, &elem_ty)?;
            if dir == ChanDir::RecvOnly {
                return Err(go1_error(
                    self.cursor.file,
                    lhs.span.start..val.span.end,
                    "E-TYPE-CHAN-DIR",
                    "type_check",
                    "cannot send to receive-only channel",
                ));
            }
            if let ExprKind::Load(slot) | ExprKind::LoadCell { slot, .. } = lhs.kind {
                self.mark_slot_read(slot);
                if let Some((cname, cloc)) = self.find_local_by_slot(slot) {
                    if cloc.definitely_closed {
                        let cspan = cloc.close_span.clone();
                        let mut err = go1_error(
                            self.cursor.file,
                            lhs.span.start..val.span.end,
                            "E-CHECK-CHAN-CLOSED-SEND",
                            "type_check",
                            format!("send on closed channel `{cname}`"),
                        );
                        err.anchor = Some(format!("fn:{}/closed_send:{cname}", self.function));
                        if let Some(sp) = cspan {
                            err.related.push(
                                RelatedSpan::new(
                                    self.cursor.file,
                                    sp.start,
                                    sp.end,
                                    format!("channel `{cname}` closed here"),
                                )
                                .with_kind("close"),
                            );
                        }
                        if self.in_recovery_mode() {
                            self.push_diag(err);
                            return Ok(());
                        }
                        return Err(err);
                    }
                }
            }
            self.check_assignable(&val, &elem_ty, None, "E-TYPE-ASSIGN")?;
            if self.emit_ir && self.current_block.is_some() {
                let sp = self.span(&(lhs.span.start..val.span.end));
                self.emit_expr(&lhs, &cty)?;
                let u = self.emit_unwrap_to_underlying(&cty);
                let cir = self.env.intern_ir(&u);
                self.emit_expr(&val, &elem_ty)?;
                self.emit(InstructionV2::ChanSendAt {
                    chan_ty: cir,
                    source: sp,
                });
            }
            return Ok(());
        }

        if matches!(
            lhs.kind,
            ExprKind::CallMethod { .. }
                | ExprKind::CallInterface { .. }
                | ExprKind::CallIndirect { .. }
        ) {
            self.mark_local_read(first.text);
            self.emit_multi_expr(&lhs)?;
            let drop_count = if !lhs.multi.is_empty() {
                lhs.multi.len()
            } else if lhs.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
                1
            } else {
                0
            };
            for _ in 0..drop_count {
                self.emit(InstructionV2::Drop);
            }
            return Ok(());
        }

        if let Some(inc_op) = match self.cursor.peek().map(|t| t.text) {
            Some("++") => Some(BinOp::Add),
            Some("--") => Some(BinOp::Sub),
            _ => None,
        } {
            self.mark_local_read(first.text);
            let op_span = self.cursor.tokens.next().unwrap().span.clone();
            let lty = lhs.concrete_ty();
            if !self.env.underlying(&lty).is_numeric() {
                return Err(go1_error(
                    self.cursor.file,
                    lhs.span,
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "inc/dec requires numeric operand",
                ));
            }
            let one = Expr {
                span: op_span.clone(),
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::Const(ConstValue::Int(BigInt::one())),
            };
            let bin = self.check_binary(inc_op, op_span, lhs.clone(), one)?;
            return self.store_lvalue(&lhs, &bin, &loc);
        }

        let compound = match self.cursor.peek().map(|t| t.text) {
            Some("+=") => Some(BinOp::Add),
            Some("-=") => Some(BinOp::Sub),
            Some("*=") => Some(BinOp::Mul),
            Some("/=") => Some(BinOp::Div),
            Some("%=") => Some(BinOp::Rem),
            Some("&=") => Some(BinOp::BitAnd),
            Some("|=") => Some(BinOp::BitOr),
            Some("^=") => Some(BinOp::BitXor),
            Some("&^=") => Some(BinOp::BitClear),
            Some("<<=") => Some(BinOp::Shl),
            Some(">>=") => Some(BinOp::Shr),
            _ => None,
        };
        if let Some(op) = compound {
            self.mark_local_read(first.text);
            let op_span = self.cursor.tokens.next().unwrap().span.clone();
            let rhs = self.parse_expr(1)?;
            let bin = self.check_binary(op, op_span, lhs.clone(), rhs)?;
            return self.store_lvalue(&lhs, &bin, &loc);
        }

        self.cursor.expect("=")?;
        let rhs = self.parse_expr(1)?;
        let is_bare_local = matches!(lhs.kind, ExprKind::Load(_) | ExprKind::LoadCell { .. });
        if is_bare_local {
            let rhs_is_nil = matches!(rhs.kind, ExprKind::Const(ConstValue::Nil));
            self.set_slot_nil(
                loc.slot,
                rhs_is_nil,
                if rhs_is_nil {
                    Some(rhs.span.clone())
                } else {
                    None
                },
            );
            self.set_slot_closed(loc.slot, false, None);
        } else {
            self.mark_local_read(first.text);
        }
        self.store_lvalue(&lhs, &rhs, &loc)
    }
}
