use super::*;

/// Public const-eval for lowering (array repeat counts).
pub fn const_eval_int_prog_pub(prog: &CheckedCrate, expr: &Expr, module: &ModPath) -> Option<i128> {
    const_eval_int_prog(prog, expr, module)
}

pub(super) fn const_eval_int_prog(
    prog: &CheckedCrate,
    expr: &Expr,
    module: &ModPath,
) -> Option<i128> {
    match &expr.kind {
        ExprKind::Lit(LitExpr::Int { value, .. }) => Some(*value),
        ExprKind::Lit(LitExpr::Char(c)) => Some(i128::from(*c as u32)),
        ExprKind::Lit(LitExpr::Byte(b)) => Some(i128::from(*b)),
        ExprKind::Path { segments } if segments.len() == 1 => {
            let name = &segments[0].name;
            let mut cur = module.clone();
            loop {
                if let Some(scope) = prog.modules.get(&cur) {
                    if let Some(&cid) = scope.consts.get(name) {
                        let cd = &prog.consts[cid];
                        return cd.int_val.or_else(|| {
                            cd.expr
                                .as_ref()
                                .and_then(|e| const_eval_int_prog(prog, e, module))
                        });
                    }
                }
                if cur.len() <= 1 {
                    break;
                }
                cur.pop();
            }
            None
        }
        _ => None,
    }
}

/// Is the pattern refutable for the given scrutinee type (conservative)?
pub(super) fn pattern_is_refutable_shape(
    prog: &CheckedCrate,
    pat: &Pattern,
    scrut_ty: &Ty,
) -> bool {
    match &pat.kind {
        PatternKind::Path(segs) => {
            let last = segs.last().map(String::as_str).unwrap_or("");
            matches!(last, "Some" | "None" | "Ok" | "Err")
                || matches!(scrut_ty, Ty::Enum { id, .. } if prog.enums[*id].variants.iter().any(|v| v.name == last))
        }
        PatternKind::TupleStruct { .. }
        | PatternKind::Struct { .. }
        | PatternKind::Lit(_)
        | PatternKind::Range { .. } => true,
        PatternKind::Or(alts) => alts
            .iter()
            .any(|a| pattern_is_refutable_shape(prog, a, scrut_ty)),
        PatternKind::Ref { inner, .. } => pattern_is_refutable_shape(prog, inner, scrut_ty),
        _ => false,
    }
}

/// Checks whether trait `tid` (or one of its supertraits) is `trait_name`, or whether
/// the built-in marker relationship holds (`Ord: Eq + PartialOrd`, `Eq: PartialEq`).
pub(super) fn trait_is_super_of(prog: &CheckedCrate, tid: TraitId, trait_name: &str) -> bool {
    let tdef = &prog.traits[tid];
    if tdef.name == trait_name {
        return true;
    }
    for (sid, _) in &tdef.supertraits {
        if trait_is_super_of(prog, *sid, trait_name) {
            return true;
        }
    }
    matches!(
        (tdef.name.as_str(), trait_name),
        ("Ord", "Eq") | ("Ord", "PartialOrd") | ("Ord", "PartialEq") | ("Eq", "PartialEq")
    )
}

/// Implicit coercion rules (deref coercion + dyn unsizing).
pub fn can_coerce(prog: &CheckedCrate, found: &Ty, expected: &Ty) -> bool {
    let f = found.strip_lifetimes();
    let e = expected.strip_lifetimes();
    match (&f, &e) {
        // &String -> &str, &mut String -> &str
        (Ty::Ref { inner, .. }, Ty::Ref { inner: e2, .. })
            if matches!(inner.as_ref(), Ty::String) && matches!(e2.as_ref(), Ty::Str) =>
        {
            true
        }
        // &Vec<T> / &mut Vec<T> -> &[T] / &mut [T]
        (
            Ty::Ref {
                mutable: m1, inner, ..
            },
            Ty::Ref {
                mutable: m2,
                inner: e2,
                ..
            },
        ) if matches!(inner.as_ref(), Ty::Vec(_)) && matches!(e2.as_ref(), Ty::Slice(_)) => {
            let (Ty::Vec(v), Ty::Slice(s)) = (inner.as_ref(), e2.as_ref()) else {
                return false;
            };
            v.strip_lifetimes() == s.strip_lifetimes() && (!*m2 || *m1)
        }
        // &&T -> &T / &Box<T> -> &T / &Rc<T> -> &T
        (Ty::Ref { inner, .. }, Ty::Ref { inner: e2, .. })
            if matches!(inner.as_ref(), Ty::Ref { .. } | Ty::Box(_) | Ty::Rc(_)) =>
        {
            let peeled = peel_one_ref(inner);
            peeled.strip_lifetimes() == e2.strip_lifetimes()
        }
        // &[T; N] -> &[T]
        (Ty::Ref { inner, .. }, Ty::Ref { inner: e2, .. })
            if matches!(inner.as_ref(), Ty::Array { .. })
                && matches!(e2.as_ref(), Ty::Slice(_)) =>
        {
            let (Ty::Array { elem, .. }, Ty::Slice(s)) = (inner.as_ref(), e2.as_ref()) else {
                return false;
            };
            elem.strip_lifetimes() == s.strip_lifetimes()
        }
        // dyn unsizing: &T / Box<T> -> &dyn Trait / Box<dyn Trait>
        (Ty::Ref { inner, .. }, Ty::Ref { inner: e2, .. })
            if matches!(e2.as_ref(), Ty::DynTrait { .. }) =>
        {
            let Ty::Ref { inner: ei, .. } = &e else {
                return false;
            };
            let Ty::DynTrait { trait_id, .. } = ei.as_ref() else {
                return false;
            };
            prog.implements_trait_id(inner, *trait_id)
        }
        (Ty::Box(inner), Ty::Box(e2)) if matches!(e2.as_ref(), Ty::DynTrait { .. }) => {
            let Ty::DynTrait { trait_id, .. } = e2.as_ref() else {
                return false;
            };
            prog.implements_trait_id(inner, *trait_id)
        }
        _ => false,
    }
}

pub(super) fn peel_one_ref(ty: &Ty) -> Ty {
    match ty {
        Ty::Ref { inner, .. } | Ty::Box(inner) | Ty::Rc(inner) => (**inner).clone(),
        other => other.clone(),
    }
}

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    pub fn expr_ty(&self, span: &SourceSpan) -> Option<Ty> {
        self.out.expr_types.get(&span_key(span)).cloned()
    }

    pub fn check_expr(&mut self, expr: &Expr, expected: Option<&Ty>) -> Ty {
        let ty = self.check_expr_inner(expr, expected);
        let unified = match expected {
            Some(e) => self.unify_or_report_origin(e, &ty, &expr.span, &expr.origin),
            None => ty.clone(),
        };
        if unified != ty && !matches!(unified, Ty::Error) {
            self.refine_expr(expr, &unified);
            self.refine_chain(expr, &unified);
        }
        self.record_ty(&expr.span, &unified);
        unified
    }

    /// Emits a diagnostic, attaching macro-expansion provenance when present.
    pub fn error_at(
        &mut self,
        mut d: Box<Diagnostic>,
        origin: &Option<std::sync::Arc<super::super::lexer::MacroOrigin>>,
    ) {
        attach_macro_origin(&mut d, origin);
        self.error(d);
    }

    /// Refines an expression's recorded type after unification (integer/float inference),
    /// updating locals and their initializer records so lowering sees concrete types.
    pub(super) fn refine_expr(&mut self, expr: &Expr, refined: &Ty) {
        let cur = self.expr_ty(&expr.span).unwrap_or(Ty::Infer);
        if cur == *refined {
            return;
        }
        // Only refine along compatible inference structure.
        if !refinement_compatible(&cur, refined) {
            return;
        }
        self.out
            .expr_types
            .insert(span_key(&expr.span), refined.clone());
        match &expr.kind {
            ExprKind::Path { segments } if segments.len() == 1 => {
                if let Some(lid) = self.lookup_local(&segments[0].name) {
                    let lty = self.locals[lid].1.ty.clone();
                    if refinement_compatible(&lty, refined) {
                        self.locals[lid].1.ty = refined.clone();
                        if let Some(init_key) = self.locals[lid].1.init_span.clone() {
                            self.out.expr_types.insert(init_key, refined.clone());
                        }
                    }
                }
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.refine_expr(lhs, refined);
                self.refine_expr(rhs, refined);
            }
            ExprKind::Unary { expr: inner, .. } => {
                self.refine_expr(inner, refined);
            }
            _ => {}
        }
    }

    /// Back-propagates refined types through parse/unwrap/map_err chains so recorded
    /// expression types become concrete for lowering.
    fn refine_chain(&mut self, expr: &Expr, refined: &Ty) {
        self.out
            .expr_types
            .insert(span_key(&expr.span), refined.clone());
        match &expr.kind {
            ExprKind::MethodCall {
                receiver, method, ..
            } => {
                let cur = self.expr_ty(&receiver.span);
                let Some(cur) = cur else { return };
                let recv_refined: Option<Ty> = match (method.as_str(), &cur) {
                    ("unwrap" | "expect" | "unwrap_or" | "unwrap_or_else", Ty::Option(_)) => {
                        Some(Ty::Option(Box::new(refined.clone())))
                    }
                    ("unwrap" | "expect" | "unwrap_or" | "unwrap_or_else", Ty::Result(_, e)) => {
                        Some(Ty::Result(Box::new(refined.clone()), e.clone()))
                    }
                    ("map_err", Ty::Result(_, e)) => match refined {
                        Ty::Result(t, _) => Some(Ty::Result(t.clone(), e.clone())),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(r) = recv_refined {
                    if r != cur {
                        self.refine_chain(receiver, &r);
                    }
                }
            }
            ExprKind::Try(inner) => {
                if let Some(cur) = self.expr_ty(&inner.span) {
                    let inner_refined = match &cur {
                        Ty::Result(_, e) => Ty::Result(Box::new(refined.clone()), e.clone()),
                        Ty::Option(_) => Ty::Option(Box::new(refined.clone())),
                        _ => cur.clone(),
                    };
                    if inner_refined != cur {
                        self.refine_chain(inner, &inner_refined);
                    }
                }
            }
            // Literal-carrying expressions: propagate the refined numeric type inward
            // so lowering sees concrete types (e.g. `-1` unified with `i64`).
            ExprKind::Unary { expr: inner, .. } => {
                if refinement_compatible(&self.expr_ty(&inner.span).unwrap_or(Ty::Infer), refined) {
                    self.refine_chain(inner, refined);
                }
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                if refinement_compatible(&self.expr_ty(&lhs.span).unwrap_or(Ty::Infer), refined) {
                    self.refine_chain(lhs, refined);
                }
                if refinement_compatible(&self.expr_ty(&rhs.span).unwrap_or(Ty::Infer), refined) {
                    self.refine_chain(rhs, refined);
                }
            }
            ExprKind::Cast { expr: inner, .. } => {
                let _ = inner;
            }
            _ => {}
        }
    }
}
