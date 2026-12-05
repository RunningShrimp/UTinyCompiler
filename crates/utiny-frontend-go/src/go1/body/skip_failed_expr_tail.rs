use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Consumes leftover tokens of an expression whose parsing aborted mid-way
    /// (e.g. inside `S{Y: 1}`) up to, but not consuming, the statement separator `;`
    /// or enclosing block `}`.
    pub(super) fn skip_failed_expr_tail(&mut self, expr_start: &[Token<'a>]) {
        let consumed = expr_start.len().saturating_sub(self.cursor.tokens.len());
        let mut brace_depth = 0usize;
        let mut paren_depth = 0usize;
        for tok in &expr_start[..consumed] {
            match tok.text {
                "{" => brace_depth += 1,
                "}" => brace_depth = brace_depth.saturating_sub(1),
                "(" => paren_depth += 1,
                ")" => paren_depth = paren_depth.saturating_sub(1),
                _ => {}
            }
        }
        while let Some(tok) = self.cursor.peek() {
            match tok.text {
                "{" => {
                    brace_depth += 1;
                    self.cursor.tokens.next();
                }
                "}" => {
                    if brace_depth == 0 {
                        break;
                    }
                    brace_depth -= 1;
                    self.cursor.tokens.next();
                }
                "(" => {
                    paren_depth += 1;
                    self.cursor.tokens.next();
                }
                ")" => {
                    if paren_depth == 0 && brace_depth == 0 {
                        break;
                    }
                    paren_depth = paren_depth.saturating_sub(1);
                    self.cursor.tokens.next();
                }
                ";" if brace_depth == 0 && paren_depth == 0 => {
                    break;
                }
                _ => {
                    self.cursor.tokens.next();
                }
            }
        }
    }

    pub(super) fn parse_block(&mut self) -> Go1Result<bool> {
        if self.block_depth >= MAX_PARSE_DEPTH {
            return Err(self.cursor.error("block nesting exceeds maximum depth"));
        }
        self.block_depth += 1;
        self.scopes.push(BTreeMap::new());
        self.local_consts.push(BTreeMap::new());
        let term = self.parse_block_contents();
        let unused_res = self.pop_scope_checked();
        self.local_consts.pop();
        self.block_depth -= 1;
        let term = term?;
        unused_res?;
        Ok(term)
    }

    pub(super) fn parse_block_contents(&mut self) -> Go1Result<bool> {
        self.cursor.expect("{")?;
        let mut terminates = false;
        let mut terminated_at: Option<Range<usize>> = None;
        let mut warned_unreachable = false;
        while !self.cursor.consume("}") {
            if self.cursor.peek().is_none() {
                if self.in_recovery_mode() {
                    let err = self.cursor.error("expected '}'");
                    self.push_diag(err);
                    break;
                }
                return Err(self.cursor.error("expected '}'"));
            }
            if self.cursor.consume(";") {
                continue;
            }
            if let Some(ref tspan) = terminated_at {
                if !warned_unreachable && self.in_recovery_mode() {
                    warned_unreachable = true;
                    let stmt_span = self
                        .cursor
                        .peek()
                        .map_or(self.cursor.source_len..self.cursor.source_len, |t| {
                            t.span.clone()
                        });
                    let mut w = Diagnostic::warning_with_span(
                        "W-UNREACHABLE-CODE",
                        "type_check",
                        "unreachable statement after terminating control flow",
                        self.span(&stmt_span),
                        "remove the dead statement or adjust control flow",
                    );
                    w.anchor = Some(format!(
                        "fn:{}/unreachable:{}",
                        self.function, stmt_span.start
                    ));
                    w.related.push(
                        RelatedSpan::new(
                            self.cursor.file,
                            tspan.start,
                            tspan.end,
                            "control flow terminates here",
                        )
                        .with_kind("terminator"),
                    );
                    self.push_warning(w);
                }
            }
            let stmt_start_tok = self.cursor.peek().map(|t| (t.text, t.span.clone()));
            let prev_slice = self.cursor.tokens.as_slice();
            match self.parse_statement() {
                Ok(t) => {
                    if t {
                        terminates = true;
                    }
                    if terminated_at.is_none()
                        && (t
                            || matches!(
                                stmt_start_tok.as_ref().map(|(txt, _)| *txt),
                                Some("break" | "continue")
                            ))
                    {
                        terminated_at = stmt_start_tok.map(|(_, sp)| sp);
                    }
                    if self.cursor.consume("}") {
                        break;
                    }
                    if let Err(err) = self.cursor.expect(";") {
                        if self.in_recovery_mode() {
                            self.push_diag(err);
                            if !self.recover_to_stmt_boundary(prev_slice) {
                                break;
                            }
                        } else {
                            return Err(err);
                        }
                    }
                }
                Err(err) => {
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        if !self.recover_to_stmt_boundary(prev_slice) {
                            break;
                        }
                    } else {
                        return Err(err);
                    }
                }
            }
        }
        Ok(terminates)
    }

    pub(super) fn parse_statement(&mut self) -> Go1Result<bool> {
        // Labeled statement: `label: stmt` (used for labeled break/continue)
        if matches!(
            self.cursor.tokens.as_slice(),
            [id, colon, ..] if is_identifier(id.text) && colon.text == ":"
        ) {
            let lbl = self.cursor.expect_identifier()?;
            self.cursor.expect(":")?;
            self.pending_label = Some(lbl.text.to_owned());
            let _ = self.cursor.consume(";");
            return self.parse_statement();
        }
        match self.cursor.peek().map(|t| t.text) {
            Some("{") => self.parse_block(),
            Some("if") => self.parse_if(),
            Some("switch") => self.parse_switch(),
            Some("for") => self.parse_for(),
            Some("break" | "continue") => self.parse_loop_control().map(|()| false),
            Some("var") => self.parse_var().map(|()| false),
            Some("const") => self.parse_local_const().map(|()| false),
            Some("return") => self.parse_return().map(|()| true),
            Some("go") => self.parse_go_stmt().map(|()| false),
            Some("defer") => self.parse_defer_stmt().map(|()| false),
            Some("select") => self.parse_select(),
            Some("<-") => {
                let expr = self.parse_expr(1)?;
                let ty = expr.concrete_ty();
                self.emit_expr(&expr, &ty)?;
                if ty != GoType::Unit {
                    self.emit(InstructionV2::Drop);
                }
                Ok(false)
            }
            Some("_") => self.parse_blank_assign().map(|()| false),
            Some("*") => self.parse_deref_assign().map(|()| false),
            Some(name) if is_identifier(name) => self.parse_named_statement().map(|()| false),
            _ => Err(self.cursor.error("expected Go statement")),
        }
    }

    fn parse_local_const(&mut self) -> Go1Result<()> {
        self.cursor.expect("const")?;
        let name = self.cursor.expect_identifier()?;
        let explicit_ty = self.cursor.consume_type(self.env)?;
        self.cursor.expect("=")?;
        let expr = self.parse_expr(1)?;
        let val = match expr.kind {
            ExprKind::Const(v) => v,
            _ => {
                return Err(go1_error(
                    self.cursor.file,
                    expr.span,
                    "E-GO1-CONST",
                    "type_check",
                    "const initializer must be a constant expression",
                ));
            }
        };
        let final_ty = match (explicit_ty, expr.ty) {
            (Some(e), Some(a)) if e != a => {
                return Err(type_mismatch(
                    self.cursor.file,
                    expr.span,
                    "E-TYPE-ASSIGN",
                    &e,
                    &a,
                    self.env,
                    "go1/0.2.assign.exact-type",
                    "type.assign.exact",
                ));
            }
            (Some(e), None) => {
                validate_const_representable(
                    self.cursor.file,
                    &expr.span,
                    &val,
                    &e,
                    self.env,
                    "E-TYPE-ASSIGN",
                )?;
                Some(e)
            }
            (Some(e), Some(_)) => Some(e),
            (None, a) => a,
        };
        self.local_consts.last_mut().expect("scope").insert(
            name.text.to_owned(),
            ConstDef {
                ty: final_ty,
                value: val,
                file: self.cursor.file.to_owned(),
                span: name.span.clone(),
            },
        );
        Ok(())
    }

    fn parse_blank_assign(&mut self) -> Go1Result<()> {
        self.cursor.expect("_")?;
        if self.cursor.consume(",") {
            return self.parse_multi_assign_rest(vec![None]);
        }
        self.cursor.expect("=")?;
        let expr = self.parse_expr(1)?;
        if expr.is_poisoned() {
            return Ok(());
        }
        let ty = self.resolve_expr_type(&expr, None)?;
        self.emit_expr(&expr, &ty)?;
        if ty != GoType::Unit {
            self.emit(InstructionV2::Drop);
        }
        Ok(())
    }
}
