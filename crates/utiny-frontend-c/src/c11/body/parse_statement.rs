use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn parse_statement(&mut self) -> C11Result<bool> {
        self.last_stmt_had_fallthrough_attr = false;
        if self.peek_kw("_Static_assert") || self.peek_kw("static_assert") {
            parse_static_assert_decl(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?;
            return Ok(false);
        }
        if matches!(
            (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
            (
                Some(Token { kind: TokenKind::Symbol(a), .. }),
                Some(Token { kind: TokenKind::Symbol(b), .. })
            ) if a == "[" && b == "["
        ) {
            let attrs =
                parse_c23_attributes(self.tokens, &mut self.index, self.file, self.source_len)?;
            if self.consume_sym(";") {
                self.last_stmt_had_fallthrough_attr = attrs.fallthrough;
                return Ok(false);
            }
            if is_type_specifier_start(self.peek(), self.env) {
                self.parse_local_decl_with_attrs(attrs)?;
                self.expect_sym(";")?;
                return Ok(false);
            }
        }
        if self.peek_sym("{") {
            return self.parse_block(true);
        }
        if self.consume_sym(";") {
            return Ok(false);
        }
        if self.consume_kw("goto") {
            let goto_span = self.tokens[self.index - 1].span.clone();
            let (label, _) = self.expect_ident()?;
            self.expect_sym(";")?;
            let target = self.get_or_create_label(&label);
            self.jump(target);
            self.current = None;
            self.last_terminator_span = Some(goto_span);
            return Ok(true);
        }
        if matches!(
            (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
            (
                Some(Token { kind: TokenKind::Ident(_), .. }),
                Some(Token { kind: TokenKind::Symbol(s), .. })
            ) if s == ":"
        ) {
            let (label, _) = self.expect_ident()?;
            self.index += 1; // consume `:`
            let target = self.get_or_create_label(&label);
            self.jump(target);
            self.current = target;
            if self.peek_sym("}") {
                return Ok(false);
            }
            if is_type_specifier_start(self.peek(), self.env) {
                self.parse_local_decl()?;
                self.expect_sym(";")?;
                return Ok(false);
            }
            return self.parse_statement();
        }
        if self.consume_kw("if") {
            let if_span = self.tokens[self.index - 1].span.clone();
            self.expect_sym("(")?;
            let cond = self.parse_expr()?;
            self.expect_sym(")")?;
            if self.in_recovery_mode() {
                if let Some(cv) = cond.const_int_value(self.env) {
                    let truth = if cv != 0 { "true" } else { "false" };
                    let mut w = Diagnostic::warning_with_span(
                        "W-CONST-CONDITION",
                        "type_check",
                        format!("`if` condition is always {truth}"),
                        self.span(&cond.span()),
                        "simplify the branch or replace the constant condition with a runtime check",
                    );
                    w.anchor = Some(format!(
                        "fn:{}/const_cond:{}",
                        self.function,
                        cond.span().start
                    ));
                    self.push_warning(w);
                }
            }
            self.lower_condition(&cond)?;
            let (yes, no) = self.branch();
            let pre_inits = self.snapshot_inits();
            self.current = yes;
            let then_term = self.parse_statement()?;
            let then_exit = self.current;
            let then_inits = self.snapshot_inits();
            self.restore_inits(&pre_inits);
            self.current = no;
            let else_term = if self.consume_kw("else") {
                self.parse_statement()?
            } else {
                false
            };
            let else_inits = self.snapshot_inits();
            self.merge_branch_inits(&then_inits, &else_inits, then_term, else_term, &if_span);
            self.current = match (then_exit, self.current) {
                (Some(y), Some(n)) => {
                    let join = self.new_block();
                    self.blocks[y].terminator = TerminatorV2::Jump { target: join };
                    self.blocks[n].terminator = TerminatorV2::Jump { target: join };
                    Some(join)
                }
                (y, n) => y.or(n),
            };
            return Ok(then_term && else_term);
        }
        if self.consume_kw("do") {
            let body_blk = self.new_reachable_block();
            let cond_blk = self.new_reachable_block();
            self.jump(body_blk);
            self.loops.push(LoopCtx {
                continue_block: cond_blk,
                breaks: Vec::new(),
                has_break: false,
            });
            self.current = body_blk;
            self.parse_statement()?;
            self.jump(cond_blk);
            self.current = cond_blk;
            self.expect_kw("while")?;
            self.expect_sym("(")?;
            let cond = self.parse_expr()?;
            self.expect_sym(")")?;
            self.expect_sym(";")?;
            self.lower_condition(&cond)?;
            let (yes, mut exit) = self.branch();
            if let (Some(y), Some(b)) = (yes, body_blk) {
                self.blocks[y].terminator = TerminatorV2::Jump { target: b };
            }
            let ctx = self.loops.pop().expect("loop ctx");
            if !ctx.breaks.is_empty() {
                let target = *exit.get_or_insert_with(|| self.new_block());
                for b in ctx.breaks {
                    self.blocks[b].terminator = TerminatorV2::Jump { target };
                }
            }
            self.current = exit;
            return Ok(false);
        }
        if self.consume_kw("switch") {
            let switch_span = self.tokens[self.index - 1].span.clone();
            self.expect_sym("(")?;
            let scrut = self.parse_expr()?;
            self.expect_sym(")")?;
            let scrut_ty = self.lower_expr(&scrut)?;
            let scrut_slot = self.alloc_slot(&scrut_ty, scrut.span())?;
            self.emit(InstructionV2::StoreLocal(scrut_slot));
            let scrut_ir = self.env.intern_ir(&scrut_ty);
            self.expect_sym("{")?;
            let mut breaks: Vec<usize> = Vec::new();
            let mut next_test_blk = self.current;
            let mut prev_fallthrough: Option<usize> = None;
            let mut prev_case_fell_through_stmt: Option<Range<usize>> = None;
            let mut prev_case_had_ft_attr = false;
            let mut default_blk: Option<usize> = None;
            let mut has_default = false;
            let mut case_values: BTreeSet<i128> = BTreeSet::new();
            let mut case_blocks: Vec<usize> = Vec::new();
            self.loops.push(LoopCtx {
                continue_block: None,
                breaks: Vec::new(),
                has_break: false,
            });
            while !self.consume_sym("}") {
                if self.consume_kw("case") {
                    let case_kw_span = self.tokens[self.index - 1].span.clone();
                    let had_attr = std::mem::take(&mut prev_case_had_ft_attr);
                    if let Some(prev_end_span) = prev_case_fell_through_stmt.take() {
                        let has_ft_comment = had_attr
                            || self
                                .symbols
                                .sources
                                .get(self.file)
                                .and_then(|src| src.get(prev_end_span.end..case_kw_span.start))
                                .is_some_and(|gap| {
                                    let lo = gap.to_ascii_lowercase();
                                    lo.contains("fallthrough") || lo.contains("falls through")
                                });
                        if !has_ft_comment && self.in_recovery_mode() {
                            let mut w = Diagnostic::warning_with_span(
                                "W-C11-SWITCH-FALLTHROUGH",
                                "type_check",
                                "implicit fallthrough into next `case` label",
                                self.span(&case_kw_span),
                                "add `break;` or mark intentional fallthrough with `/* fallthrough */`",
                            );
                            w.anchor = Some(format!(
                                "fn:{}/fallthrough:{}",
                                self.function, case_kw_span.start
                            ));
                            w.related.push(
                                RelatedSpan::new(
                                    self.file,
                                    prev_end_span.start,
                                    prev_end_span.end,
                                    "previous non-empty case ends here without terminating",
                                )
                                .with_kind("fallthrough_source"),
                            );
                            self.push_warning(w);
                        }
                    }
                    let cexpr = self.parse_expr()?;
                    if let Some(cv) = cexpr.const_int_value(self.env) {
                        case_values.insert(cv);
                    }
                    self.expect_sym(":")?;
                    let body_blk = self.new_block();
                    case_blocks.push(body_blk);
                    if let Some(ft) = prev_fallthrough.take() {
                        self.blocks[ft].terminator = TerminatorV2::Jump { target: body_blk };
                    }
                    let next_test = self.new_block();
                    if let Some(tb) = next_test_blk {
                        self.current = Some(tb);
                        self.emit(InstructionV2::LoadLocal(scrut_slot));
                        self.lower_expr_converted(&cexpr, &scrut_ty)?;
                        self.emit(InstructionV2::CompareAt {
                            ty: scrut_ir,
                            op: CompareOpV2::Eq,
                            source: self.span(&cexpr.span()),
                        });
                        self.end(TerminatorV2::Branch {
                            if_true: body_blk,
                            if_false: next_test,
                        });
                    }
                    next_test_blk = Some(next_test);
                    self.current = Some(body_blk);
                    let mut stmt_count = 0usize;
                    let mut case_terminated = false;
                    let mut case_had_ft_attr = false;
                    let mut last_span: Option<Range<usize>> = None;
                    while !self.peek_sym("}") && !self.peek_kw("case") && !self.peek_kw("default") {
                        stmt_count += 1;
                        self.last_terminator_span = None;
                        let st_start = self.current_span();
                        let t = self.parse_statement()?;
                        if self.last_stmt_had_fallthrough_attr {
                            case_had_ft_attr = true;
                        }
                        let st_end = self
                            .tokens
                            .get(self.index.saturating_sub(1))
                            .map_or(st_start.end, |tok| tok.span.end);
                        last_span = Some(st_start.start..st_end);
                        if t || self.last_terminator_span.is_some() {
                            case_terminated = true;
                        }
                    }
                    prev_fallthrough = self.current.take();
                    if stmt_count > 0 && !case_terminated {
                        prev_case_fell_through_stmt = last_span;
                        prev_case_had_ft_attr = case_had_ft_attr;
                    }
                } else if self.consume_kw("default") {
                    let def_kw_span = self.tokens[self.index - 1].span.clone();
                    let had_attr = std::mem::take(&mut prev_case_had_ft_attr);
                    if let Some(prev_end_span) = prev_case_fell_through_stmt.take() {
                        let has_ft_comment = had_attr
                            || self
                                .symbols
                                .sources
                                .get(self.file)
                                .and_then(|src| src.get(prev_end_span.end..def_kw_span.start))
                                .is_some_and(|gap| {
                                    let lo = gap.to_ascii_lowercase();
                                    lo.contains("fallthrough") || lo.contains("falls through")
                                });
                        if !has_ft_comment && self.in_recovery_mode() {
                            let mut w = Diagnostic::warning_with_span(
                                "W-C11-SWITCH-FALLTHROUGH",
                                "type_check",
                                "implicit fallthrough into `default` label",
                                self.span(&def_kw_span),
                                "add `break;` or mark intentional fallthrough with `/* fallthrough */`",
                            );
                            w.anchor = Some(format!(
                                "fn:{}/fallthrough:{}",
                                self.function, def_kw_span.start
                            ));
                            w.related.push(
                                RelatedSpan::new(
                                    self.file,
                                    prev_end_span.start,
                                    prev_end_span.end,
                                    "previous non-empty case ends here without terminating",
                                )
                                .with_kind("fallthrough_source"),
                            );
                            self.push_warning(w);
                        }
                    }
                    self.expect_sym(":")?;
                    has_default = true;
                    let def_blk = self.new_block();
                    default_blk = Some(def_blk);
                    if let Some(ft) = prev_fallthrough.take() {
                        self.blocks[ft].terminator = TerminatorV2::Jump { target: def_blk };
                    }
                    self.current = Some(def_blk);
                    while !self.peek_sym("}") && !self.peek_kw("case") && !self.peek_kw("default") {
                        self.parse_statement()?;
                    }
                    prev_fallthrough = self.current.take();
                } else {
                    self.parse_statement()?;
                }
            }
            if !has_default && self.in_recovery_mode() {
                let exhaustive_enum = if let C11Type::Enum(eid) = scrut_ty {
                    self.env.enums.get(eid).is_some_and(|ed| {
                        !ed.variants.is_empty()
                            && ed.variants.iter().all(|(_, v)| case_values.contains(v))
                    })
                } else {
                    false
                };
                if !exhaustive_enum {
                    let mut w = Diagnostic::warning_with_span(
                        "W-C11-SWITCH-DEFAULT",
                        "type_check",
                        "`switch` statement is missing a `default` branch",
                        self.span(&switch_span),
                        "add a `default:` branch to handle unexpected values",
                    );
                    w.anchor = Some(format!(
                        "fn:{}/switch_default:{}",
                        self.function, switch_span.start
                    ));
                    self.push_warning(w);
                }
            }
            let ctx = self.loops.pop().expect("switch ctx");
            breaks.extend(ctx.breaks);
            if let Some(def_b) = default_blk {
                if prev_fallthrough.is_none() && breaks.is_empty() {
                    if let Some(tb) = next_test_blk {
                        self.blocks[tb].terminator = TerminatorV2::Jump { target: def_b };
                    }
                    self.current = None;
                    return Ok(true);
                }
            }
            let exit = self.new_block();
            if let Some(tb) = next_test_blk {
                let target = default_blk.unwrap_or(exit);
                self.blocks[tb].terminator = TerminatorV2::Jump { target };
            }
            if let Some(ft) = prev_fallthrough {
                self.blocks[ft].terminator = TerminatorV2::Jump { target: exit };
            }
            for b in breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target: exit };
            }
            self.current = Some(exit);
            return Ok(false);
        }
        if self.consume_kw("while") {
            self.expect_sym("(")?;
            let cond = self.parse_expr()?;
            self.expect_sym(")")?;
            // Idiomatic `while (1)` / `while (true)` is exempt; warn only on always-false `while (0)`
            if self.in_recovery_mode() && cond.const_int_value(self.env) == Some(0) {
                let mut w = Diagnostic::warning_with_span(
                    "W-CONST-CONDITION",
                    "type_check",
                    "`while` condition is always false",
                    self.span(&cond.span()),
                    "remove the dead loop or fix the loop condition",
                );
                w.anchor = Some(format!(
                    "fn:{}/const_cond:{}",
                    self.function,
                    cond.span().start
                ));
                self.push_warning(w);
            }
            let always_true = cond.const_int_value(self.env).is_some_and(|v| v != 0);
            let head = self.new_reachable_block();
            self.jump(head);
            self.current = head;
            self.lower_condition(&cond)?;
            let (body_blk, mut exit) = self.branch();
            self.loops.push(LoopCtx {
                continue_block: head,
                breaks: Vec::new(),
                has_break: false,
            });
            self.current = body_blk;
            self.parse_statement()?;
            self.jump(head);
            let ctx = self.loops.pop().expect("loop ctx");
            if !ctx.breaks.is_empty() {
                let target = *exit.get_or_insert_with(|| self.new_block());
                for b in ctx.breaks {
                    self.blocks[b].terminator = TerminatorV2::Jump { target };
                }
            }
            if always_true && !ctx.has_break {
                self.current = None;
                return Ok(true);
            }
            self.current = exit;
            return Ok(false);
        }
        if self.consume_kw("for") {
            self.scopes.push(BTreeMap::new());
            self.emit(InstructionV2::ScopeEnter);
            self.expect_sym("(")?;
            if !self.peek_sym(";") {
                if is_type_specifier_start(self.peek(), self.env) {
                    self.parse_local_decl()?;
                } else {
                    let init_expr = self.parse_expr()?;
                    let t = self.lower_expr(&init_expr)?;
                    if t != C11Type::Void {
                        self.emit(InstructionV2::Drop);
                    }
                }
            }
            self.expect_sym(";")?;
            let head = self.new_reachable_block();
            self.jump(head);
            self.current = head;
            let cond = if self.peek_sym(";") {
                None
            } else {
                Some(self.parse_expr()?)
            };
            self.expect_sym(";")?;
            let (body_blk, mut exit) = if let Some(ref c) = cond {
                self.lower_condition(c)?;
                self.branch()
            } else {
                (head, None)
            };
            let post_expr = if self.peek_sym(")") {
                None
            } else {
                Some(self.parse_expr()?)
            };
            self.expect_sym(")")?;
            let cont = if let Some(ref pe) = post_expr {
                let post_blk = head.map(|_| self.new_block());
                self.current = post_blk;
                let t = self.lower_expr(pe)?;
                if t != C11Type::Void {
                    self.emit(InstructionV2::Drop);
                }
                self.jump(head);
                post_blk
            } else {
                head
            };
            self.loops.push(LoopCtx {
                continue_block: cont,
                breaks: Vec::new(),
                has_break: false,
            });
            self.current = body_blk;
            self.parse_statement()?;
            self.jump(cont);
            let ctx = self.loops.pop().expect("loop ctx");
            if !ctx.breaks.is_empty() {
                let target = *exit.get_or_insert_with(|| self.new_block());
                for b in ctx.breaks {
                    self.blocks[b].terminator = TerminatorV2::Jump { target };
                }
            }
            self.current = exit;
            self.emit(InstructionV2::ScopeExit);
            if let Some(popped) = self.scopes.pop() {
                self.check_unused_scope(&popped);
            }
            return Ok(cond.is_none() && !ctx.has_break);
        }
        let span = self.current_span();
        if self.consume_kw("break") {
            self.expect_sym(";")?;
            let Some(ctx) = self.loops.last_mut() else {
                return Err(c11_error(
                    self.file,
                    span,
                    "E-C11-LOOP-CONTROL",
                    "type_check",
                    "break requires an enclosing loop",
                ));
            };
            ctx.has_break = true;
            ctx.breaks.extend(self.current.take());
            self.last_terminator_span = Some(span);
            return Ok(false);
        }
        if self.consume_kw("continue") {
            self.expect_sym(";")?;
            let Some(ctx) = self.loops.last() else {
                return Err(c11_error(
                    self.file,
                    span,
                    "E-C11-LOOP-CONTROL",
                    "type_check",
                    "continue requires an enclosing loop",
                ));
            };
            let target = ctx.continue_block;
            self.jump(target);
            self.last_terminator_span = Some(span);
            return Ok(false);
        }
        if self.consume_kw("return") {
            if self.consume_sym(";") {
                if self.return_type != C11Type::Void {
                    return Err(c11_error(
                        self.file,
                        span,
                        "E-TYPE-RETURN",
                        "type_check",
                        "non-void function must return a value",
                    ));
                }
                self.end(TerminatorV2::Return { count: 0 });
                self.last_terminator_span = Some(span);
                return Ok(true);
            }
            let expr = self.parse_expr()?;
            self.expect_sym(";")?;
            self.last_terminator_span = Some(span);
            if self.return_type == C11Type::Void {
                let mut err = c11_error(
                    self.file,
                    expr.span(),
                    "E-TYPE-RETURN",
                    "type_check",
                    "void function cannot return a value",
                );
                err.anchor = Some(format!("fn:{}/return", self.function));
                if self.in_recovery_mode() {
                    self.push_diag(err);
                    return Ok(true);
                }
                return Err(err);
            }
            self.check_escaping_local_return(&expr)?;
            let ret_ty = self.return_type.clone();
            if let Err(mut err) = self.lower_expr_converted(&expr, &ret_ty) {
                if err.anchor.is_none() {
                    err.anchor = Some(format!("fn:{}/return", self.function));
                }
                if self.in_recovery_mode() {
                    self.push_diag(err);
                    return Ok(true);
                }
                return Err(err);
            }
            self.end(TerminatorV2::Return { count: 1 });
            return Ok(true);
        }

        let expr = self.parse_expr()?;
        self.expect_sym(";")?;
        // Standard C idiom `(void)x;` suppresses unused local/param warnings without emitting IR
        if let Expr::Cast(C11Type::Void, inner, _) = &expr {
            if let Expr::Var(vname, _) = inner.as_ref() {
                if let Some(loc) = self.find_local_mut(vname) {
                    loc.suppressed_unused = true;
                    loc.read_count += 1;
                    return Ok(false);
                }
            }
        }
        // ISO C23 §6.7.12.7: warn if return value of a `[[nodiscard]]` function is discarded
        if let Expr::Call(callee, _, cspan) = &expr {
            if let Expr::Var(fname, _) = callee.as_ref() {
                if self.in_recovery_mode()
                    && self.env.fn_attrs.get(fname).is_some_and(|a| a.nodiscard)
                {
                    let mut w = Diagnostic::warning_with_span(
                        "W-C23-NODISCARD",
                        "type_check",
                        format!("ignoring return value of `[[nodiscard]]` function `{fname}`"),
                        self.span(cspan),
                        format!("assign the return value or explicitly cast `(void){fname}(...)`"),
                    );
                    w.anchor = Some(format!(
                        "fn:{}/nodiscard:{fname}:{}",
                        self.function, cspan.start
                    ));
                    self.push_warning(w);
                }
            }
        }
        match self.lower_expr(&expr) {
            Ok(ty) => {
                if ty != C11Type::Void {
                    self.emit(InstructionV2::Drop);
                }
            }
            Err(err) if self.in_recovery_mode() => {
                self.push_diag(err);
            }
            Err(err) => return Err(err),
        }
        Ok(false)
    }
}
