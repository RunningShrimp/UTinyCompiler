use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_call(&mut self, name: &Token<'a>) -> Go1Result<Expr> {
        let Some(callee) = self.definitions.get(name.text) else {
            return Err(go1_error(
                self.cursor.file,
                name.span.clone(),
                "E-GO1-BIND",
                "bind",
                format!("unknown function {:?}", name.text),
            ));
        };
        let is_variadic = callee.variadic;
        let param_tys: Vec<GoType> = callee.params.iter().map(|p| p.ty.clone()).collect();
        let param_spans: Vec<(&str, Range<usize>)> = callee
            .params
            .iter()
            .map(|p| (callee.file, p.name.span.clone()))
            .collect();
        let callee_results = callee.results.clone();
        let mut raw_args = Vec::new();
        let mut spread_last = false;
        let closing = loop {
            if let Some(t) = self.cursor.peek().filter(|t| t.text == ")") {
                self.cursor.tokens.next();
                break t;
            }
            raw_args.push(self.parse_expr(1)?);
            if self.cursor.consume("...") {
                spread_last = true;
            }
            if self.cursor.peek().is_none_or(|t| t.text != ")") {
                self.cursor.expect(",")?;
            }
        };
        let span = name.span.start..closing.span.end;
        let args = if is_variadic && !param_tys.is_empty() {
            let fixed = param_tys.len() - 1;
            let var_slice_ty = param_tys[fixed].clone();
            let GoType::Slice(var_elem_ty) = self.env.underlying(&var_slice_ty).clone() else {
                unreachable!()
            };
            if spread_last {
                if raw_args.len() != param_tys.len() {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-GO1-CALL-ARITY",
                        "type_check",
                        format!(
                            "function {:?} expects {} arguments with `...`, found {}",
                            name.text,
                            param_tys.len(),
                            raw_args.len()
                        ),
                    ));
                }
                let mut out = Vec::with_capacity(raw_args.len());
                for (arg, pty) in raw_args.into_iter().zip(&param_tys) {
                    let arg = self.resolve_generic_func_ref(arg, pty)?;
                    self.check_assignable(&arg, pty, None, "E-TYPE-ARGUMENT")?;
                    out.push(arg);
                }
                out
            } else {
                if raw_args.len() < fixed {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-GO1-CALL-ARITY",
                        "type_check",
                        format!(
                            "function {:?} expects at least {fixed} arguments, found {}",
                            name.text,
                            raw_args.len()
                        ),
                    ));
                }
                let mut out = Vec::with_capacity(param_tys.len());
                let mut rest = Vec::new();
                for (idx, arg) in raw_args.into_iter().enumerate() {
                    if idx < fixed {
                        let arg = self.resolve_generic_func_ref(arg, &param_tys[idx])?;
                        self.check_assignable(&arg, &param_tys[idx], None, "E-TYPE-ARGUMENT")?;
                        out.push(arg);
                    } else {
                        let arg = self.resolve_generic_func_ref(arg, &var_elem_ty)?;
                        self.check_assignable(&arg, &var_elem_ty, None, "E-TYPE-ARGUMENT")?;
                        rest.push(arg);
                    }
                }
                out.push(Expr {
                    span: span.clone(),
                    ty: Some(var_slice_ty.clone()),
                    multi: Vec::new(),
                    kind: ExprKind::SliceLit {
                        slice_ty: var_slice_ty,
                        elems: rest,
                    },
                });
                out
            }
        } else {
            if raw_args.len() != param_tys.len() {
                let mut err = go1_error(
                    self.cursor.file,
                    span,
                    "E-GO1-CALL-ARITY",
                    "type_check",
                    format!(
                        "function {:?} expects {} arguments, found {}",
                        name.text,
                        param_tys.len(),
                        raw_args.len()
                    ),
                );
                err.expected = Some(Box::new(param_tys.len().into()));
                err.actual = Some(Box::new(raw_args.len().into()));
                return Err(err);
            }
            let mut out = Vec::with_capacity(raw_args.len());
            for (arg_idx, (arg, pty)) in raw_args.into_iter().zip(&param_tys).enumerate() {
                let arg = self.resolve_generic_func_ref(arg, pty)?;
                if let Err(mut err) = self.check_assignable(&arg, pty, None, "E-TYPE-ARGUMENT") {
                    err.anchor = Some(format!(
                        "fn:{}/call:{}/arg:{arg_idx}",
                        self.function, name.text
                    ));
                    let (pfile, psp) = &param_spans[arg_idx];
                    err.related.push(
                        RelatedSpan::new(*pfile, psp.start, psp.end, "parameter declared here")
                            .with_kind("parameter"),
                    );
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        out.push(arg);
                        continue;
                    }
                    return Err(err);
                }
                out.push(arg);
            }
            out
        };
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.call(self.cursor.file, &name.span, self.function, name.text);
        }
        let (ty, multi) = match callee_results.as_slice() {
            [] => (Some(GoType::Unit), Vec::new()),
            [single] => (Some(single.clone()), Vec::new()),
            many => (None, many.to_vec()),
        };
        Ok(Expr {
            span,
            ty,
            multi,
            kind: ExprKind::Call {
                function: self.indices[name.text],
                args,
            },
        })
    }

    pub(super) fn check_conversion(
        &mut self,
        target: GoType,
        inner: Expr,
        span: Range<usize>,
    ) -> Go1Result<Expr> {
        let inner = self.resolve_generic_func_ref(inner, &target)?;
        if inner.is_poisoned() || target.is_poisoned() {
            let (root, rec) = inner.poison_info();
            return Ok(Expr::error_expr(span, root, rec));
        }
        let tgt_u = self.env.underlying(&target);
        let is_bytes_slice = |t: &GoType| matches!(t, GoType::Slice(e) if **e == GoType::Uint8);
        let is_runes_slice = |t: &GoType| matches!(t, GoType::Slice(e) if **e == GoType::Int32);
        if let ExprKind::Const(ref val) = inner.kind {
            if inner.ty.is_none() {
                let is_runtime_str_conv = (matches!(val, ConstValue::Str(_))
                    && (is_bytes_slice(tgt_u) || is_runes_slice(tgt_u)))
                    || (matches!(val, ConstValue::Int(_) | ConstValue::Rune(_))
                        && *tgt_u == GoType::String);
                if !is_runtime_str_conv {
                    validate_const_representable(
                        self.cursor.file,
                        &span,
                        val,
                        &target,
                        self.env,
                        "E-TYPE-CONVERSION",
                    )?;
                    return Ok(Expr {
                        span,
                        ty: Some(target),
                        multi: Vec::new(),
                        kind: ExprKind::Const(val.clone()),
                    });
                }
            }
        }
        let src_ty = inner.concrete_ty();
        if src_ty == target {
            return Ok(Expr {
                span,
                ty: Some(target),
                multi: Vec::new(),
                kind: inner.kind,
            });
        }
        let src_u = self.env.underlying(&src_ty);
        let valid = src_u == tgt_u
            || ((src_u.is_integer() || src_u.is_float())
                && (tgt_u.is_integer() || tgt_u.is_float()))
            || (src_u.is_complex() && tgt_u.is_complex())
            || (*src_u == GoType::String && (is_bytes_slice(tgt_u) || is_runes_slice(tgt_u)))
            || (*tgt_u == GoType::String
                && (is_bytes_slice(src_u) || is_runes_slice(src_u) || src_u.is_integer()));
        if !valid {
            return Err(type_mismatch(
                self.cursor.file,
                span,
                "E-TYPE-CONVERSION",
                &target,
                &src_ty,
                self.env,
                "go1/0.2.conversion.explicit",
                "type.conversion.go_explicit",
            ));
        }
        Ok(Expr {
            span,
            ty: Some(target.clone()),
            multi: Vec::new(),
            kind: ExprKind::Convert {
                target,
                inner: Box::new(inner),
            },
        })
    }
}
