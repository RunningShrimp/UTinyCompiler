use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_call_arg_list(
        &mut self,
        param_tys: &[GoType],
        callee_span: &Range<usize>,
    ) -> Go1Result<(Vec<Expr>, usize)> {
        self.parse_call_arg_list_variadic(param_tys, false, callee_span)
    }

    pub(super) fn parse_call_arg_list_variadic(
        &mut self,
        param_tys: &[GoType],
        variadic: bool,
        callee_span: &Range<usize>,
    ) -> Go1Result<(Vec<Expr>, usize)> {
        let mut raw_args = Vec::new();
        let mut spread_last = false;
        let closing = loop {
            if let Some(t) = self.cursor.peek().filter(|t| t.text == ")") {
                self.cursor.tokens.next();
                break t;
            }
            let arg = self.parse_expr(1)?;
            let is_spread = self.cursor.consume("...");
            raw_args.push(arg);
            if is_spread {
                spread_last = true;
            }
            if self.cursor.peek().is_none_or(|t| t.text != ")") {
                self.cursor.expect(",")?;
            }
        };
        let call_span = callee_span.start..closing.span.end;
        if variadic && !param_tys.is_empty() {
            let fixed = param_tys.len() - 1;
            let var_slice_ty = param_tys[fixed].clone();
            let GoType::Slice(var_elem_ty) = self.env.underlying(&var_slice_ty).clone() else {
                unreachable!("variadic parameter is always a slice")
            };
            if spread_last {
                if raw_args.len() != param_tys.len() {
                    return Err(go1_error(
                        self.cursor.file,
                        call_span,
                        "E-GO1-CALL-ARITY",
                        "type_check",
                        format!(
                            "expected {} arguments with `...`, found {}",
                            param_tys.len(),
                            raw_args.len()
                        ),
                    ));
                }
                let mut out = Vec::with_capacity(raw_args.len());
                for (arg, pty) in raw_args.into_iter().zip(param_tys) {
                    let arg = self.resolve_generic_func_ref(arg, pty)?;
                    self.check_assignable(&arg, pty, None, "E-TYPE-ARGUMENT")?;
                    out.push(arg);
                }
                return Ok((out, closing.span.end));
            }
            if raw_args.len() < fixed {
                return Err(go1_error(
                    self.cursor.file,
                    call_span,
                    "E-GO1-CALL-ARITY",
                    "type_check",
                    format!(
                        "expected at least {fixed} arguments, found {}",
                        raw_args.len()
                    ),
                ));
            }
            let mut out = Vec::with_capacity(param_tys.len());
            let mut rest_elems = Vec::new();
            for (idx, arg) in raw_args.into_iter().enumerate() {
                if idx < fixed {
                    let arg = self.resolve_generic_func_ref(arg, &param_tys[idx])?;
                    self.check_assignable(&arg, &param_tys[idx], None, "E-TYPE-ARGUMENT")?;
                    out.push(arg);
                } else {
                    let arg = self.resolve_generic_func_ref(arg, &var_elem_ty)?;
                    self.check_assignable(&arg, &var_elem_ty, None, "E-TYPE-ARGUMENT")?;
                    rest_elems.push(arg);
                }
            }
            out.push(Expr {
                span: call_span,
                ty: Some(var_slice_ty.clone()),
                multi: Vec::new(),
                kind: ExprKind::SliceLit {
                    slice_ty: var_slice_ty,
                    elems: rest_elems,
                },
            });
            return Ok((out, closing.span.end));
        }
        if raw_args.len() != param_tys.len() {
            return Err(go1_error(
                self.cursor.file,
                call_span,
                "E-GO1-CALL-ARITY",
                "type_check",
                format!(
                    "expected {} arguments, found {}",
                    param_tys.len(),
                    raw_args.len()
                ),
            ));
        }
        let mut out = Vec::with_capacity(raw_args.len());
        for (arg, pty) in raw_args.into_iter().zip(param_tys) {
            let arg = self.resolve_generic_func_ref(arg, pty)?;
            self.check_assignable(&arg, pty, None, "E-TYPE-ARGUMENT")?;
            out.push(arg);
        }
        Ok((out, closing.span.end))
    }

    pub(super) fn parse_indirect_call(&mut self, callee: Expr) -> Go1Result<Expr> {
        let fty = callee.concrete_ty();
        let GoType::Func { params, results } = self.env.underlying(&fty).clone() else {
            return Err(go1_error(
                self.cursor.file,
                callee.span,
                "E-TYPE-CALL",
                "type_check",
                format!(
                    "cannot call non-function type {}",
                    self.env.display_name(&fty)
                ),
            ));
        };
        let (args, end) = self.parse_call_arg_list(&params, &callee.span)?;
        let (ty, multi) = match results.as_slice() {
            [] => (Some(GoType::Unit), Vec::new()),
            [single] => (Some(single.clone()), Vec::new()),
            many => (None, many.to_vec()),
        };
        Ok(Expr {
            span: callee.span.start..end,
            ty,
            multi,
            kind: ExprKind::CallIndirect {
                callee: Box::new(callee),
                func_ty: fty,
                args,
            },
        })
    }

    pub(super) fn parse_primary(&mut self) -> Go1Result<Expr> {
        if self.expr_depth.depth() >= MAX_PARSE_DEPTH {
            return Err(self
                .cursor
                .error("expression nesting exceeds maximum depth"));
        }
        let tok = self
            .cursor
            .tokens
            .next()
            .ok_or_else(|| self.cursor.error("expected expression"))?;
        if tok.text == "(" {
            let start = tok.span.start;
            let mut inner = self.parse_expr(1)?;
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect(")")?;
            inner.span = start..end;
            return Ok(inner);
        }
        self.parse_primary_non_paren(tok)
    }
}
