use super::*;

impl<'a> BorrowCk<'a> {
    pub(super) fn scopes_snapshot(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for s in self.scopes.iter_scopes_rev().rev() {
            out.extend(s.keys().cloned());
        }
        out
    }

    pub(super) fn check_loop(&mut self, body: &Block, cond: Option<&Expr>) {
        let entry = self.state.clone();
        if let Some(c) = cond {
            self.check_expr(c, Usage::Value);
        }
        self.check_block(body);
        let after_first = std::mem::take(&mut self.state);
        // Second iteration to catch cross-iteration moves/borrows.
        self.state = FlowState::merge_branches(&entry, &after_first);
        self.loop_reenter = true;
        if let Some(c) = cond {
            self.check_expr(c, Usage::Value);
        }
        self.check_block(body);
        self.loop_reenter = false;
        let after_second = std::mem::take(&mut self.state);
        self.state = FlowState::merge_branches(&after_first, &after_second);
    }

    pub(super) fn use_local(&mut self, id: usize, expr: &Expr, usage: Usage) {
        // Update loan last-use positions.
        self.touch_loans(id, &expr.span);
        let ty = self.locals[id].ty.clone();
        match usage {
            Usage::Value => {
                if self.prog.is_copy(&ty.resolve_defaults().strip_lifetimes()) {
                    self.check_not_moved(&Place::root_only(id), &expr.span);
                } else {
                    self.perform_move(&Place::root_only(id), &ty, &expr.span);
                }
            }
            Usage::Ref => {
                self.check_not_moved(&Place::root_only(id), &expr.span);
            }
            Usage::AssignWrite => {
                // Re-initialization after a move is legal; mutability is checked elsewhere.
            }
        }
    }

    pub(super) fn touch_loans(&mut self, id: usize, span: &SourceSpan) {
        if let Some(loans) = self.state.loans.get_mut(&id) {
            for l in loans.iter_mut() {
                if span.end >= l.last_use {
                    l.last_use = span.end;
                    l.last_use_span = span.clone();
                }
            }
        }
    }

    pub(super) fn check_not_moved_partial(&mut self, place: &Place, span: &SourceSpan) {
        // Assignment to a partially moved non-Copy place is allowed (re-init of that path is
        // handled by `moved.remove` for whole places); only flag reads, handled elsewhere.
        let _ = (place, span);
    }

    /// Determines by-value parameter positions for a call.
    pub(super) fn call_by_value_args(
        &self,
        callee: &Expr,
        call_span: &SourceSpan,
        argc: usize,
    ) -> Vec<bool> {
        // Sema records callees under the CALL span; older paths used the callee span.
        let key = span_key_pub(call_span);
        let alt_key = span_key_pub(&callee.span);
        let record = self
            .prog
            .calls
            .get(&key)
            .or_else(|| self.prog.calls.get(&alt_key));
        if let Some(Callee::Fn { id, .. }) = record {
            let fdef = &self.prog.fns[*id];
            let offset = usize::from(fdef.has_self);
            return (0..argc)
                .map(|i| {
                    fdef.param_tys
                        .get(i + offset)
                        .map(|t| !matches!(t, Ty::Ref { .. }))
                        .unwrap_or(true)
                })
                .collect();
        }
        if let Some(Callee::Builtin(b)) = record {
            use super::super::types::BuiltinMethod as B;
            let by_ref: bool = matches!(b, B::MapGet | B::MapContainsKey | B::MapRemove);
            return (0..argc).map(|i| !(by_ref && i == 0)).collect();
        }
        vec![true; argc]
    }

    pub(super) fn method_self_kind(&self, span: &SourceSpan) -> (bool, bool) {
        let key = span_key_pub(span);
        if let Some(Callee::Fn { id, .. }) = self.prog.calls.get(&key) {
            let fdef = &self.prog.fns[*id];
            (fdef.self_mut, fdef.self_by_value)
        } else if let Some(Callee::Builtin(b)) = self.prog.calls.get(&key) {
            use super::super::types::BuiltinMethod as B;
            let mutable = matches!(
                b,
                B::VecPush
                    | B::VecPop
                    | B::MapInsert
                    | B::MapRemove
                    | B::EntryOrInsert
                    | B::StrPush
                    | B::StrPushStr
                    | B::SliceSwap
                    | B::VecExtend
            );
            (mutable, false)
        } else {
            (false, false)
        }
    }

    // ------------------------------------------------------------------
    // Return-reference lifetime checks
    // ------------------------------------------------------------------

    pub(super) fn check_returned_ref(&mut self, expr: &Expr, span: &SourceSpan) {
        let ret = &self.ret_ty;
        let Ty::Ref {
            lifetime: ret_lt, ..
        } = ret
        else {
            return;
        };
        let Some(origin) = self.ref_origin_of(expr) else {
            return;
        };
        match origin {
            RefOrigin::Local(id) => {
                let local = &self.locals[id];
                let mut d = err_span(
                    "E-RUST-DANGLING-BORROW",
                    "borrow_check",
                    format!("cannot return reference to local variable `{}`", local.name),
                    span,
                    "return an owned value, or borrow from a caller-provided reference",
                );
                d.related.push(RelatedSpan::new(
                    local.decl_span.file.clone(),
                    local.decl_span.start,
                    local.decl_span.end,
                    format!("local variable `{}` declared here", local.name),
                ));
                self.emit(d);
            }
            RefOrigin::Param(idx) => {
                let param_ty = &self.fdef.param_tys[idx];
                let param_lt = match param_ty {
                    Ty::Ref { lifetime, .. } => lifetime.clone(),
                    _ => None,
                };
                match (ret_lt, &param_lt) {
                    (Some(r), Some(p)) => {
                        if *r != *p {
                            // Check outlives bounds `'p: 'r` declared on generics.
                            if !self
                                .fdef
                                .lifetime_params
                                .iter()
                                .any(|(n, bounds, _)| n == p && bounds.iter().any(|b| b == r))
                            {
                                let mut d = err_span(
                                    "E-RUST-LIFETIME",
                                    "borrow_check",
                                    format!(
                                        "lifetime mismatch: expected reference valid for `'{r}`, found reference with lifetime `'{p}`"
                                    ),
                                    span,
                                    format!(
                                        "the returned reference must be valid for `'{r}`; consider unifying the lifetimes or adding `'{p}: '{r}`"
                                    ),
                                );
                                for (n, _, lspan) in &self.fdef.lifetime_params {
                                    d.related.push(RelatedSpan::new(
                                        lspan.file.clone(),
                                        lspan.start,
                                        lspan.end,
                                        format!("lifetime parameter `'{n}` declared here"),
                                    ));
                                }
                                self.emit(d);
                            }
                        }
                    }
                    (None, _) | (_, None) => {
                        // Elision: single reference parameter is the only allowed source.
                        let ref_params: Vec<usize> = self
                            .fdef
                            .param_tys
                            .iter()
                            .enumerate()
                            .filter(|(_, t)| matches!(t, Ty::Ref { .. }))
                            .map(|(i, _)| i)
                            .collect();
                        let elision_ok = ref_params.len() == 1 && ref_params[0] == idx;
                        if !elision_ok && !self.fdef.has_self {
                            let mut d = err_span(
                                "E-RUST-LIFETIME",
                                "borrow_check",
                                "cannot infer an appropriate lifetime for the returned reference",
                                span,
                                "add explicit lifetime parameters to disambiguate the output lifetime",
                            );
                            if let Some(rs) = &self.fdef.ret_span {
                                d.related.push(RelatedSpan::new(
                                    rs.file.clone(),
                                    rs.start,
                                    rs.end,
                                    "return type lifetime declared here".to_owned(),
                                ));
                            }
                            self.emit(d);
                        }
                    }
                }
            }
            RefOrigin::Static | RefOrigin::Unknown => {}
        }
    }

    /// Computes the reference origin of an expression returning a reference.
    fn ref_origin_of(&self, expr: &Expr) -> Option<RefOrigin> {
        match &expr.kind {
            ExprKind::Ref { expr: inner, .. } => {
                let place = self.place_of(inner)?;
                Some(self.origin_of_place(&place))
            }
            ExprKind::Path { segments } if segments.len() == 1 => {
                let id = self.lookup(&segments[0].name)?;
                self.state
                    .origins
                    .get(&id)
                    .cloned()
                    .or(if id < self.fdef.param_tys.len() {
                        Some(RefOrigin::Param(id))
                    } else {
                        None
                    })
            }
            ExprKind::Lit(_) => Some(RefOrigin::Static),
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr,
            } => self.ref_origin_of(expr),
            ExprKind::Index { receiver, .. } | ExprKind::Field { receiver, .. } => {
                self.ref_origin_of(receiver)
            }
            ExprKind::Block { block, .. } => {
                block.tail.as_ref().and_then(|t| self.ref_origin_of(t))
            }
            ExprKind::If {
                then_block,
                else_branch,
                ..
            } => {
                if let Some(t) = &then_block.tail {
                    if let Some(o) = self.ref_origin_of(t) {
                        return Some(o);
                    }
                }
                else_branch.as_ref().and_then(|e| self.ref_origin_of(e))
            }
            _ => Some(RefOrigin::Unknown),
        }
    }
}

/// Usage mode for expression walks (by-value read vs. place reference).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Usage {
    Value,
    Ref,
    AssignWrite,
}
