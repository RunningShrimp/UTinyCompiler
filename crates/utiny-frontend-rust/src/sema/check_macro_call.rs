use super::*;

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Built-in macros
    // ------------------------------------------------------------------

    pub(super) fn check_macro_call(
        &mut self,
        name: &str,
        args: &[super::super::lexer::Token],
        expr: &Expr,
        expected: Option<&Ty>,
    ) -> Ty {
        let file = expr.span.file.clone();
        match name {
            "println" | "print" | "eprintln" | "eprint" | "format" | "panic" => {
                let parsed = super::super::parser::parse_macro_arg_exprs(
                    &file,
                    args,
                    self.limits(),
                    self.bag_mut(),
                );
                for (i, a) in parsed.iter().enumerate() {
                    self.check_expr(a, None);
                    let _ = i;
                }
                // Verify the format string literal is present and a string.
                if let Some(first) = parsed.first() {
                    if name != "panic" || parsed.len() > 1 {
                        if !matches!(first.kind, ExprKind::Lit(LitExpr::Str(_))) {
                            self.error(err_span(
                                "E-RUST-MACRO-EXPAND",
                                "preprocess",
                                format!("`{name}!` requires a string literal as its format string"),
                                &expr.span,
                                "pass a string literal as the first argument",
                            ));
                        } else {
                            self.check_format_args(first, &parsed[1..], &expr.span);
                        }
                    }
                } else if name != "panic" {
                    self.error(err_span(
                        "E-RUST-MACRO-EXPAND",
                        "preprocess",
                        format!("`{name}!` requires at least a format string argument"),
                        &expr.span,
                        "pass a format string literal",
                    ));
                }
                match name {
                    "format" => Ty::String,
                    "panic" => {
                        self.diverges = true;
                        Ty::Never
                    }
                    _ => Ty::Unit,
                }
            }
            "vec" => {
                let parsed = super::super::parser::parse_vec_macro_args(
                    &file,
                    args,
                    self.limits(),
                    self.bag_mut(),
                );
                let elem_expected = match expected {
                    Some(Ty::Vec(e)) => Some((**e).clone()),
                    Some(Ty::Ref { inner, .. }) => match inner.as_ref() {
                        Ty::Slice(e) => Some((**e).clone()),
                        _ => None,
                    },
                    _ => None,
                };
                match parsed {
                    super::super::parser::VecMacroArgs::Elements(elems) => {
                        let mut elem_ty = elem_expected.clone().unwrap_or(Ty::Infer);
                        for e in &elems {
                            let t = self.check_expr(e, elem_expected.as_ref());
                            elem_ty = self.unify_or_report_origin(&elem_ty, &t, &e.span, &e.origin);
                        }
                        Ty::Vec(Box::new(elem_ty.resolve_defaults()))
                    }
                    super::super::parser::VecMacroArgs::Repeat { elem, count } => {
                        let t = self.check_expr(&elem, elem_expected.as_ref());
                        self.check_expr(&count, None);
                        Ty::Vec(Box::new(t.resolve_defaults()))
                    }
                }
            }
            "assert" => {
                let parsed = super::super::parser::parse_macro_arg_exprs(
                    &file,
                    args,
                    self.limits(),
                    self.bag_mut(),
                );
                if let Some(cond) = parsed.first() {
                    let t = self.check_expr(cond, None);
                    self.unify_or_report(&Ty::Bool, &t, &cond.span);
                }
                for extra in parsed.iter().skip(1) {
                    self.check_expr(extra, None);
                }
                Ty::Unit
            }
            "assert_eq" | "assert_ne" => {
                let parsed = super::super::parser::parse_macro_arg_exprs(
                    &file,
                    args,
                    self.limits(),
                    self.bag_mut(),
                );
                if parsed.len() >= 2 {
                    let lt = self.check_expr(&parsed[0], None);
                    let rt = self.check_expr(&parsed[1], Some(&lt));
                    self.unify_or_report(&lt, &rt, &parsed[1].span);
                }
                for extra in parsed.iter().skip(2) {
                    self.check_expr(extra, None);
                }
                Ty::Unit
            }
            "matches" => {
                let parsed = super::super::parser::parse_matches_macro_args(
                    &file,
                    args,
                    self.limits(),
                    self.bag_mut(),
                );
                if let Some((scrut, pat, guard)) = parsed {
                    let st = self.check_expr(&scrut, None);
                    self.check_pattern_with_scrut_mode(&pat, &st);
                    if let Some(g) = guard {
                        let gt = self.check_expr(&g, None);
                        self.unify_or_report(&Ty::Bool, &gt, &g.span);
                    }
                }
                Ty::Bool
            }
            "unreachable" | "todo" => {
                let parsed = super::super::parser::parse_macro_arg_exprs(
                    &file,
                    args,
                    self.limits(),
                    self.bag_mut(),
                );
                for a in &parsed {
                    self.check_expr(a, None);
                }
                self.diverges = true;
                Ty::Never
            }
            "dbg" => {
                let parsed = super::super::parser::parse_macro_arg_exprs(
                    &file,
                    args,
                    self.limits(),
                    self.bag_mut(),
                );
                parsed
                    .first()
                    .map(|a| self.check_expr(a, None))
                    .unwrap_or(Ty::Unit)
            }
            "concat" | "stringify" | "env" | "option_env" | "include_str" | "include_bytes"
            | "line" | "column" | "file" | "cfg" | "write" | "writeln" => {
                self.error(unsupported_diag(
                    &expr.span,
                    name,
                    "this built-in macro is outside the supported deterministic macro subset",
                ));
                Ty::Error
            }
            _ => {
                self.error(err_span(
                    "E-RUST-MACRO-EXPAND",
                    "preprocess",
                    format!("cannot find macro `{name}!` in this scope"),
                    &expr.span,
                    "define the macro with `macro_rules!` or use a supported built-in macro",
                ));
                Ty::Error
            }
        }
    }

    /// Validates `{}` / `{:?}` argument count and Display/Debug trait requirements.
    fn check_format_args(&mut self, fmt_expr: &Expr, args: &[Expr], _span: &SourceSpan) {
        let ExprKind::Lit(LitExpr::Str(fmt)) = &fmt_expr.kind else {
            return;
        };
        let arg_tys: Vec<Ty> = args
            .iter()
            .map(|a| self.expr_ty(&a.span).unwrap_or(Ty::Infer))
            .collect();
        let mut needed = 0usize;
        let mut debug_flags: Vec<bool> = Vec::new();
        let bytes = fmt.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'{' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    i += 2;
                    continue;
                }
                let mut j = i + 1;
                let mut is_debug = false;
                while j < bytes.len() && bytes[j] != b'}' {
                    if bytes[j] == b':' && j + 1 < bytes.len() && bytes[j + 1] == b'?' {
                        is_debug = true;
                    }
                    j += 1;
                }
                needed += 1;
                debug_flags.push(is_debug);
                i = j + 1;
            } else if bytes[i] == b'}' && i + 1 < bytes.len() && bytes[i + 1] == b'}' {
                i += 2;
            } else {
                i += 1;
            }
        }
        for (idx, is_debug) in debug_flags.iter().enumerate() {
            if let Some(ty) = arg_tys.get(idx) {
                let trait_name = if *is_debug { "Debug" } else { "Display" };
                let base = peel_refs_ty(ty);
                if !self.prog.implements_trait_name(&base, trait_name)
                    && !matches!(base, Ty::Infer | Ty::Error | Ty::IntVar)
                {
                    self.error(err_span(
                        "E-RUST-TRAIT-BOUND",
                        "type_check",
                        format!(
                            "`{}` doesn't implement `{trait_name}`",
                            base.display_in(self.prog)
                        ),
                        &args[idx].span,
                        format!(
                            "implement or derive `{trait_name}` for `{}`",
                            base.display_in(self.prog)
                        ),
                    ));
                }
            }
        }
        if needed != args.len() {
            self.error(err_span(
                "E-RUST-TYPE",
                "type_check",
                format!(
                    "format string references {} argument(s) but {} were supplied",
                    needed,
                    args.len()
                ),
                &fmt_expr.span,
                "match the number of `{}` placeholders and arguments",
            ));
        }
    }
}
