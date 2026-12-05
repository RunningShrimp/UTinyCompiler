use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_select(&mut self) -> Go1Result<bool> {
        let sel_tok = self.cursor.tokens.next().expect("select");
        self.cursor.expect("{")?;
        enum ParsedSelectClause<'a> {
            Send {
                chan_expr: Expr,
                val_expr: Box<Expr>,
                chan_ty: GoType,
                elem_ty: GoType,
                body: &'a [Token<'a>],
            },
            Recv {
                chan_expr: Expr,
                chan_ty: GoType,
                elem_ty: GoType,
                var_tok: Option<&'a Token<'a>>,
                ok_tok: Option<&'a Token<'a>>,
                is_short: bool,
                body: &'a [Token<'a>],
            },
            Default {
                body: &'a [Token<'a>],
            },
        }
        let mut clauses: Vec<ParsedSelectClause<'a>> = Vec::new();
        while !self.cursor.consume("}") {
            if self.cursor.consume(";") {
                continue;
            }
            if self.cursor.consume("default") {
                self.cursor.expect(":")?;
                let body = self.capture_select_case_body();
                clauses.push(ParsedSelectClause::Default { body });
                continue;
            }
            self.cursor.expect("case")?;
            // Detect recv vs send:
            // `case <-ch:`
            // `case v := <-ch:` / `case v, ok := <-ch:` / `case v = <-ch:` / `case v, ok = <-ch:`
            // `case ch <- val:`
            let clause = if self.cursor.consume("<-") {
                let ch_expr = self.parse_expr(1)?;
                self.cursor.expect(":")?;
                let body = self.capture_select_case_body();
                let cty = ch_expr.concrete_ty();
                let GoType::Chan(elem, dir) = self.env.underlying(&cty).clone() else {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "select case requires channel receive",
                    ));
                };
                if dir == ChanDir::SendOnly {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-CHAN-DIR",
                        "type_check",
                        "cannot receive from send-only channel",
                    ));
                }
                ParsedSelectClause::Recv {
                    chan_expr: ch_expr,
                    chan_ty: cty,
                    elem_ty: *elem,
                    var_tok: None,
                    ok_tok: None,
                    is_short: false,
                    body,
                }
            } else if matches!(
                self.cursor.tokens.as_slice(),
                [a, op, ..] if (is_identifier(a.text) || a.text == "_") && matches!(op.text, ":=" | "=" | ",")
            ) {
                let var_tok = if self.cursor.consume("_") {
                    None
                } else {
                    Some(self.cursor.expect_identifier()?)
                };
                let ok_tok = if self.cursor.consume(",") {
                    if self.cursor.consume("_") {
                        None
                    } else {
                        Some(self.cursor.expect_identifier()?)
                    }
                } else {
                    None
                };
                let is_short = self.cursor.consume(":=");
                if !is_short {
                    self.cursor.expect("=")?;
                }
                self.cursor.expect("<-")?;
                let ch_expr = self.parse_expr(1)?;
                self.cursor.expect(":")?;
                let body = self.capture_select_case_body();
                let cty = ch_expr.concrete_ty();
                let GoType::Chan(elem, dir) = self.env.underlying(&cty).clone() else {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "select case requires channel receive",
                    ));
                };
                if dir == ChanDir::SendOnly {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-CHAN-DIR",
                        "type_check",
                        "cannot receive from send-only channel",
                    ));
                }
                ParsedSelectClause::Recv {
                    chan_expr: ch_expr,
                    chan_ty: cty,
                    elem_ty: *elem,
                    var_tok,
                    ok_tok,
                    is_short,
                    body,
                }
            } else {
                let ch_expr = self.parse_expr(1)?;
                self.cursor.expect("<-")?;
                let val_expr = self.parse_expr(1)?;
                self.cursor.expect(":")?;
                let body = self.capture_select_case_body();
                let cty = ch_expr.concrete_ty();
                let GoType::Chan(elem, dir) = self.env.underlying(&cty).clone() else {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "select send requires a channel",
                    ));
                };
                if dir == ChanDir::RecvOnly {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-CHAN-DIR",
                        "type_check",
                        "cannot send to receive-only channel",
                    ));
                }
                self.check_assignable(&val_expr, &elem, None, "E-TYPE-ASSIGN")?;
                ParsedSelectClause::Send {
                    chan_expr: ch_expr,
                    val_expr: Box::new(val_expr),
                    chan_ty: cty,
                    elem_ty: *elem,
                    body,
                }
            };
            clauses.push(clause);
        }

        // Separate channel cases and optional default
        let mut default_body: Option<&'a [Token<'a>]> = None;
        let mut chan_clauses: Vec<ParsedSelectClause<'a>> = Vec::new();
        for c in clauses {
            match c {
                ParsedSelectClause::Default { body } => default_body = Some(body),
                other => chan_clauses.push(other),
            }
        }

        let mut ops: Vec<SelectCaseOp> = Vec::with_capacity(chan_clauses.len());
        let mut recv_slots: Vec<(Option<usize>, Option<usize>)> =
            Vec::with_capacity(chan_clauses.len());

        for clause in &chan_clauses {
            match clause {
                ParsedSelectClause::Send {
                    chan_expr,
                    val_expr,
                    chan_ty,
                    elem_ty,
                    ..
                } => {
                    self.emit_expr(chan_expr, chan_ty)?;
                    let u = self.emit_unwrap_to_underlying(chan_ty);
                    let cir = self.env.intern_ir(&u);
                    self.emit_expr(val_expr, elem_ty)?;
                    ops.push(SelectCaseOp::Send { chan_ty: cir });
                    recv_slots.push((None, None));
                }
                ParsedSelectClause::Recv {
                    chan_expr,
                    chan_ty,
                    elem_ty,
                    var_tok,
                    ok_tok,
                    ..
                } => {
                    let dst_slot = if var_tok.is_some() {
                        let eir = self.env.intern_ir(elem_ty);
                        let s = self.new_local(elem_ty, chan_expr.span.clone())?;
                        self.emit(InstructionV2::ZeroInit(eir));
                        self.emit(InstructionV2::StoreLocal(s));
                        Some(s)
                    } else {
                        None
                    };
                    let ok_slot = if ok_tok.is_some() {
                        let bir = self.env.table.bool_id();
                        let s = self.new_local(&GoType::Bool, chan_expr.span.clone())?;
                        self.emit(InstructionV2::ZeroInit(bir));
                        self.emit(InstructionV2::StoreLocal(s));
                        Some(s)
                    } else {
                        None
                    };
                    self.emit_expr(chan_expr, chan_ty)?;
                    let u = self.emit_unwrap_to_underlying(chan_ty);
                    let cir = self.env.intern_ir(&u);
                    ops.push(SelectCaseOp::Recv {
                        chan_ty: cir,
                        dst_slot,
                        ok_slot,
                    });
                    recv_slots.push((dst_slot, ok_slot));
                }
                ParsedSelectClause::Default { .. } => unreachable!(),
            }
        }

        let site_id = self.next_select_site;
        self.next_select_site += 1;
        let pick_slot = self.new_local(&GoType::Int, sel_tok.span.clone())?;
        self.emit(InstructionV2::SelectAt {
            cases: ops,
            has_default: default_body.is_some(),
            site_id,
            source: self.span(&sel_tok.span),
        });
        self.emit(InstructionV2::StoreLocal(pick_slot));

        let i64_id = self.env.table.i64_id();
        let mut join_ends = Vec::new();
        for (idx, (clause, (dst_slot, ok_slot))) in
            chan_clauses.into_iter().zip(recv_slots).enumerate()
        {
            let body_blk = self.current_block.map(|_| self.new_block());
            let next_blk = self.current_block.map(|_| self.new_block());
            self.emit(InstructionV2::LoadLocal(pick_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: idx as u64,
            });
            self.emit(InstructionV2::CompareAt {
                ty: i64_id,
                op: CompareOpV2::Eq,
                source: self.span(&sel_tok.span),
            });
            if let (Some(b), Some(n)) = (body_blk, next_blk) {
                self.end_block(TerminatorV2::Branch {
                    if_true: b,
                    if_false: n,
                });
            }
            self.current_block = body_blk;
            self.scopes.push(BTreeMap::new());
            self.local_consts.push(BTreeMap::new());
            let body_tokens = match clause {
                ParsedSelectClause::Send { body, .. } => body,
                ParsedSelectClause::Recv {
                    elem_ty,
                    var_tok,
                    ok_tok,
                    is_short,
                    body,
                    ..
                } => {
                    if let (Some(vtok), Some(ds)) = (var_tok, dst_slot) {
                        self.emit(InstructionV2::LoadLocal(ds));
                        if is_short {
                            self.store_new_local_from_stack(vtok, elem_ty)?;
                        } else {
                            let loc = self.lookup_local(vtok)?;
                            self.store_existing_local_from_stack(&loc, &vtok.span)?;
                        }
                    }
                    if let (Some(otok), Some(os)) = (ok_tok, ok_slot) {
                        self.emit(InstructionV2::LoadLocal(os));
                        if is_short {
                            self.store_new_local_from_stack(otok, GoType::Bool)?;
                        } else {
                            let loc = self.lookup_local(otok)?;
                            self.store_existing_local_from_stack(&loc, &otok.span)?;
                        }
                    }
                    body
                }
                ParsedSelectClause::Default { .. } => unreachable!(),
            };
            self.parse_inline_stmt_slice(body_tokens)?;
            self.scopes.pop();
            self.local_consts.pop();
            if let Some(end_b) = self.current_block.take() {
                join_ends.push(end_b);
            }
            self.current_block = next_blk;
        }
        if let Some(def_tokens) = default_body {
            self.scopes.push(BTreeMap::new());
            self.local_consts.push(BTreeMap::new());
            self.parse_inline_stmt_slice(def_tokens)?;
            self.scopes.pop();
            self.local_consts.pop();
        }
        if let Some(end_b) = self.current_block.take() {
            join_ends.push(end_b);
        }
        if !join_ends.is_empty() {
            let join = self.new_block();
            for b in join_ends {
                self.blocks[b].terminator = TerminatorV2::Jump { target: join };
            }
            self.current_block = Some(join);
        }
        Ok(false)
    }
}
