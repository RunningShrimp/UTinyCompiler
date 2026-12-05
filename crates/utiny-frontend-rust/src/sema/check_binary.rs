use super::*;

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Operators, fields, indexing, try, match, closures
    // ------------------------------------------------------------------

    pub(super) fn check_binary(
        &mut self,
        op: super::super::ast::BinOp,
        lhs: &Expr,
        rhs: &Expr,
        expr: &Expr,
    ) -> Ty {
        use super::super::ast::BinOp::*;
        match op {
            And | Or => {
                let lt = self.check_expr(lhs, None);
                self.unify_or_report(&Ty::Bool, &lt, &lhs.span);
                let rt = self.check_expr(rhs, None);
                self.unify_or_report(&Ty::Bool, &rt, &rhs.span);
                Ty::Bool
            }
            Eq | Ne | Lt | Le | Gt | Ge => {
                let lt = self.check_expr(lhs, None);
                let rt = self.check_expr(rhs, Some(&lt));
                let unified = self.unify(&lt, &rt).unwrap_or_else(|| lt.clone());
                self.refine_expr(lhs, &unified);
                self.refine_expr(rhs, &unified);
                self.unify_or_report_origin(&lt, &rt, &rhs.span, &rhs.origin);
                // Ordering requires PartialOrd.
                if matches!(op, Lt | Le | Gt | Ge) && !self.ty_has_trait(&lt, "PartialOrd") {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "cannot compare `{}` with ordering operators",
                            lt.display_in(self.prog)
                        ),
                        &expr.span,
                        "ordering comparisons require `PartialOrd`",
                    ));
                }
                if matches!(op, Eq | Ne) && !self.ty_has_trait(&lt, "PartialEq") {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("cannot compare `{}` for equality", lt.display_in(self.prog)),
                        &expr.span,
                        "equality comparisons require `PartialEq`",
                    ));
                }
                Ty::Bool
            }
            Add | Sub | Mul | Div | Rem | BitAnd | BitOr | BitXor | Shl | Shr => {
                let lt = self.check_expr(lhs, None);
                let rt = self.check_expr(rhs, Some(&lt));
                let operand = self.unify(&lt, &rt).unwrap_or_else(|| lt.clone());
                self.refine_expr(lhs, &operand);
                self.refine_expr(rhs, &operand);
                let unified = self.unify_or_report_origin(&lt, &rt, &rhs.span, &expr.origin);
                // Const div/rem by zero.
                if matches!(op, Div | Rem) {
                    if let Some(0) = const_eval_int_prog(self.prog, rhs, &self.module) {
                        let mut d = err_span(
                            "E-RUST-CONST-DIV-ZERO",
                            "type_check",
                            "this operation will panic at runtime: attempt to divide by zero",
                            &rhs.span,
                            "ensure the divisor is non-zero",
                        );
                        d.category = "user_source".to_owned();
                        self.error(d);
                    }
                }
                if !unified.is_numeric() && !matches!(unified, Ty::Error | Ty::Infer) {
                    // String + &str concatenation.
                    if matches!(op, Add) && unified == Ty::String && rt.is_str_ref() {
                        return Ty::String;
                    }
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "cannot apply arithmetic operator to `{}`",
                            unified.display_in(self.prog)
                        ),
                        &expr.span,
                        "arithmetic requires numeric operands",
                    ));
                }
                unified.resolve_defaults()
            }
        }
    }

    pub(super) fn check_unary(
        &mut self,
        op: super::super::ast::UnaryOp,
        inner: &Expr,
        expr: &Expr,
    ) -> Ty {
        use super::super::ast::UnaryOp::*;
        match op {
            Neg => {
                let t = self.check_expr(inner, None);
                if !t.is_numeric() && !matches!(t, Ty::Error | Ty::Infer) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("cannot negate `{}`", t.display_in(self.prog)),
                        &expr.span,
                        "negation requires a numeric type",
                    ));
                }
                t
            }
            Not => {
                let t = self.check_expr(inner, None);
                if t != Ty::Bool && !t.is_int() && !matches!(t, Ty::Error | Ty::Infer) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("cannot apply `!` to `{}`", t.display_in(self.prog)),
                        &expr.span,
                        "`!` requires `bool` or an integer type",
                    ));
                }
                t
            }
            Deref => {
                let t = self.check_expr(inner, None);
                match &t {
                    Ty::Ref { inner, .. } => (**inner).clone(),
                    Ty::Box(inner) | Ty::Rc(inner) => (**inner).clone(),
                    Ty::RefGuard { elem, .. } => (**elem).clone(),
                    Ty::String => Ty::Str,
                    Ty::Vec(e) => Ty::Slice(e.clone()),
                    _ => {
                        if !matches!(t, Ty::Error | Ty::Infer) {
                            self.error(err_span(
                                "E-RUST-TYPE",
                                "type_check",
                                format!("cannot dereference `{}`", t.display_in(self.prog)),
                                &expr.span,
                                "dereference requires a reference or smart pointer",
                            ));
                        }
                        Ty::Error
                    }
                }
            }
        }
    }

    pub(super) fn check_assign(
        &mut self,
        op: Option<super::super::ast::BinOp>,
        lhs: &Expr,
        rhs: &Expr,
    ) {
        self.mark_place_mutated(lhs);
        let lt = self.check_expr(lhs, None);
        let rt = self.check_expr(rhs, Some(&lt));
        if let Some(o) = op {
            // Compound assignment requires numeric ops on matching types.
            self.unify_or_report(&lt, &rt, &rhs.span);
            use super::super::ast::BinOp::*;
            if matches!(o, Div | Rem) {
                if let Some(0) = const_eval_int_prog(self.prog, rhs, &self.module) {
                    self.error(err_span(
                        "E-RUST-CONST-DIV-ZERO",
                        "type_check",
                        "this operation will panic at runtime: attempt to divide by zero",
                        &rhs.span,
                        "ensure the divisor is non-zero",
                    ));
                }
            }
        } else {
            self.unify_or_report(&lt, &rt, &rhs.span);
        }
        // Back-propagate concrete types into the assigned local (NLL-style inference).
        if let Some(u) = self.unify(&lt, &rt) {
            self.refine_expr(lhs, &u);
        }
    }

    /// Field access with autoderef; returns (field_ty, field_is_place).
    pub(super) fn check_field_access(
        &mut self,
        receiver: &Expr,
        field: &str,
        span: &SourceSpan,
    ) -> (Ty, bool) {
        let rt = self.check_expr(receiver, None);
        self.field_ty_of(&rt, receiver, field, span)
    }

    fn field_ty_of(
        &mut self,
        rt: &Ty,
        receiver: &Expr,
        field: &str,
        span: &SourceSpan,
    ) -> (Ty, bool) {
        let mut cur = rt.clone();
        let mut deref_steps = 0usize;
        loop {
            match &cur {
                Ty::Ref { inner, .. } | Ty::Box(inner) | Ty::Rc(inner) => {
                    cur = (**inner).clone();
                    deref_steps += 1;
                }
                Ty::RefGuard { elem, .. } => {
                    cur = (**elem).clone();
                    deref_steps += 1;
                }
                Ty::Struct { id, args } => {
                    let sdef = &self.prog.structs[*id];
                    if let Some(fi) = sdef.fields.iter().find(|f| f.name == field).cloned() {
                        self.check_field_vis(&fi, &sdef.module, span);
                        let subst = make_subst(&sdef.type_params, args);
                        return (fi.ty.subst(&subst), true);
                    }
                    // Tuple index on tuple struct.
                    if sdef.is_tuple {
                        if let Ok(idx) = field.parse::<usize>() {
                            if let Some(fi) = sdef.fields.get(idx).cloned() {
                                self.check_field_vis(&fi, &sdef.module, span);
                                let subst = make_subst(&sdef.type_params, args);
                                return (fi.ty.subst(&subst), true);
                            }
                        }
                    }
                    self.error(bind_err_prog(span, field, self.prog));
                    return (Ty::Error, false);
                }
                Ty::Tuple(ts) => {
                    if let Ok(idx) = field.parse::<usize>() {
                        if let Some(t) = ts.get(idx) {
                            return (t.clone(), true);
                        }
                    }
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("no field `{field}` on type `{}`", rt.display_in(self.prog)),
                        span,
                        "access existing fields only",
                    ));
                    return (Ty::Error, false);
                }
                Ty::Error | Ty::Infer => return (Ty::Error, false),
                _ => {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("no field `{field}` on type `{}`", rt.display_in(self.prog)),
                        span,
                        "field access requires a struct value",
                    ));
                    return (Ty::Error, false);
                }
            }
            let _ = deref_steps;
            let _ = receiver;
        }
    }
}
