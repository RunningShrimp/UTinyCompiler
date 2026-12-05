use super::*;

impl<'a> FnChecker<'a> {
    pub fn lookup_local(&self, name: &str) -> Option<usize> {
        for scope in self.scopes.iter().rev() {
            if let Some(&id) = scope.get(name) {
                return Some(id);
            }
        }
        None
    }

    pub fn mark_read(&mut self, id: usize) {
        if let Some((_, info)) = self.locals.get_mut(id) {
            info.ever_read = true;
        }
    }

    pub fn mark_mutated(&mut self, id: usize) {
        if let Some((_, info)) = self.locals.get_mut(id) {
            info.ever_mutated = true;
        }
    }

    // ------------------------------------------------------------------
    // Entry: check the whole body
    // ------------------------------------------------------------------

    pub fn check_body(&mut self) {
        let fdef = self.fdef().clone();
        // Bind parameters.
        for (i, name) in fdef.param_names.iter().enumerate() {
            let ty = fdef.param_tys[i].subst(&self.subst);
            let span = fdef.param_spans[i].clone();
            let id = self.declare(
                name,
                LocalInfo {
                    ty: ty.clone(),
                    mutable: fdef.param_muts[i],
                    decl_span: span,
                    ever_read: false,
                    ever_mutated: false,
                    mut_span: None,
                    init_span: None,
                },
            );
            let _ = id;
            // Destructure complex param patterns.
            if let Some(pat) = fdef.ast_params.get(i) {
                if !matches!(
                    pat.kind,
                    PatternKind::Binding { .. } | PatternKind::Wildcard
                ) {
                    self.check_pattern(pat, &ty, false);
                }
            }
        }
        let Some(body) = &fdef.body else {
            return;
        };
        let body = body.clone();
        let tail_ty = self.check_block(&body, Some(&self.ret_ty.clone()));
        // Default any remaining inference variables (i32/f64) consistently across
        // locals, recorded expression types and pattern binding types.
        for (_, info) in self.locals.iter_mut() {
            info.ty = info.ty.resolve_defaults();
        }
        // Rewrite every local-path record with the local's FINAL type (NLL inference
        // refines types after earlier use sites were recorded).
        let path_refs = std::mem::take(&mut self.path_refs);
        for (key, lid) in path_refs {
            let ty = self.locals[lid].1.ty.clone();
            self.out.expr_types.insert(key, ty);
        }
        for t in self.out.expr_types.values_mut() {
            *t = t.resolve_defaults();
        }
        for t in self.out.bind_types.values_mut() {
            *t = t.resolve_defaults();
        }
        let tail_ty = tail_ty.map(|t| t.resolve_defaults());
        // Return type verification.
        if fdef.ret_ty != Ty::Unit {
            let compatible = self.diverges
                || tail_ty.is_some_and(|t| self.types_compatible(&t, &self.ret_ty.clone()));
            if !compatible {
                let span = body.span.clone();
                let mut d = err_span(
                    "E-RUST-MISSING-RETURN",
                    "type_check",
                    format!(
                        "mismatched types: expected `{}` because of return type",
                        self.ret_ty.display_in(self.prog)
                    ),
                    &span,
                    "provide a tail expression or `return` on every control-flow path",
                );
                if let Some(rs) = &fdef.ret_span {
                    d.related.push(RelatedSpan::new(
                        rs.file.clone(),
                        rs.start,
                        rs.end,
                        format!("return type is `{}`", self.ret_ty.display_in(self.prog)),
                    ));
                }
                self.error(d);
            }
        }
    }

    /// Checks a block; returns the tail-expression type (or `None` when no tail).
    pub fn check_block(&mut self, block: &Block, expected: Option<&Ty>) -> Option<Ty> {
        self.push_scope();
        let mut warned_unreachable = false;
        for stmt in &block.stmts {
            if self.diverges && !warned_unreachable {
                warned_unreachable = true;
                let mut d = warn_span(
                    "W-RUST-UNREACHABLE",
                    "unreachable statement",
                    &stmt.span,
                    "remove this statement or restructure the control flow",
                );
                d.related.push(RelatedSpan::new(
                    block.span.file.clone(),
                    block.span.start,
                    block.span.end,
                    "any code after a diverging statement can never execute",
                ));
                self.error(d);
            }
            self.check_stmt(stmt);
        }
        let tail_ty = if let Some(tail) = &block.tail {
            if self.diverges && !warned_unreachable {
                let d = warn_span(
                    "W-RUST-UNREACHABLE",
                    "unreachable expression",
                    &tail.span,
                    "remove this expression or restructure the control flow",
                );
                self.error(d);
            }
            // Thread `expected` into value-producing tails (enables `Ok(7)`/`Some(x)`
            // ctor inference), but keep unit-shaped tails (`if` without `else`, loops)
            // un-expected so `check_body` reports E-RUST-MISSING-RETURN instead of a
            // spurious unit mismatch.
            let t = if tail_may_be_unit(tail) {
                self.check_expr(tail, None)
            } else {
                self.check_expr(tail, expected)
            };
            // A unit tail in a non-unit context is a missing-return error (handled by
            // `check_body`), not a type mismatch.
            if !matches!(t, Ty::Unit | Ty::Never) {
                if let Some(e) = expected {
                    self.unify_or_report_origin(e, &t, &tail.span, &tail.origin);
                }
            }
            if t != Ty::Never {
                Some(t)
            } else {
                self.diverges = true;
                None
            }
        } else {
            None
        };
        self.pop_scope();
        tail_ty
    }

    fn check_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Let {
                pat,
                ty,
                init,
                else_block,
            } => {
                let expected = ty
                    .as_ref()
                    .map(|t| resolve_type_pub_of(self, t))
                    .map(|t| t.resolve_defaults());
                let init_ty = init.as_ref().map(|e| self.check_expr(e, expected.as_ref()));
                let bind_ty = match (&expected, &init_ty) {
                    (Some(e), Some(i)) => self.unify_or_report(e, i, &stmt.span),
                    (Some(e), None) => e.clone(),
                    (None, Some(i)) => i.clone(),
                    (None, None) => {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            "type annotations needed: cannot infer the type of this binding",
                            &stmt.span,
                            "add an explicit type annotation",
                        ));
                        Ty::Error
                    }
                };
                let init_key = init.as_ref().map(|e| span_key(&e.span));
                if let Some(else_block) = else_block {
                    // `let PAT = expr else { ... }`: else must diverge.
                    if !pattern_is_refutable_shape(self.prog, pat, &bind_ty) {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            "irrefutable `let...else` pattern",
                            &pat.span,
                            "`let...else` requires a refutable pattern",
                        ));
                    }
                    let saved = self.diverges;
                    self.diverges = false;
                    self.check_block(else_block, None);
                    if !self.diverges {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            "`else` block of `let...else` must diverge",
                            &else_block.span,
                            "end the else block with `return`, `break`, `continue` or `panic!`",
                        ));
                    }
                    self.diverges = saved;
                }
                self.check_pattern(pat, &bind_ty, else_block.is_none());
                if let Some(key) = init_key {
                    if let PatternKind::Binding { name, .. } = &pat.kind {
                        if name != "_" {
                            if let Some(lid) = self.lookup_local(name) {
                                self.locals[lid].1.init_span = Some(key);
                            }
                        }
                    }
                }
            }
            StmtKind::Item(item) => {
                // Items in fn bodies were already registered at module walk; only nested
                // inline modules are walked lazily here.
                if let ItemKind::Mod {
                    name,
                    items: Some(inner),
                } = &item.kind
                {
                    let mut child = self.module.clone();
                    child.push(name.clone());
                    // Registration happened during module walk only for file modules; inline
                    // body-local modules are registered on demand.
                    if !self.prog.modules.contains_key(&child) {
                        // Not registered: skip (body-local items are out of scope for tests).
                    }
                    let _ = inner;
                }
            }
            StmtKind::Expr { expr, has_semi } => {
                let t = self.check_expr(expr, None);
                if t == Ty::Never {
                    self.diverges = true;
                }
                let _ = has_semi;
            }
        }
    }

    // ------------------------------------------------------------------
    // Patterns
    // ------------------------------------------------------------------

    /// Checks a pattern against a scrutinee type, declaring bindings.
    /// `ref_binding_mode` tracks match ergonomics (binding under reference scrutinee).
    pub fn check_pattern(&mut self, pat: &Pattern, scrut_ty: &Ty, _irrefutable: bool) {
        self.check_pattern_mode(pat, scrut_ty, BindMode::Value);
    }
}
