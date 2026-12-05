use super::*;

// ============================================================================
// Statements
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn switch_stmt(
        &mut self,
        cond: &Expr,
        cases: &[super::super::ast::SwitchCase],
        span: &Span,
    ) -> CheckedStmt {
        let cond_e = self.expr(cond);
        let cond_ty = cond_e.ty.clone();
        let (is_enum, enum_variants) = match &cond_ty {
            CppType::Enum(n) => {
                let vars = self
                    .s
                    .enums
                    .get(n)
                    .map(|e| e.variants.values().copied().collect())
                    .unwrap_or_default();
                (true, vars)
            }
            _ => (false, BTreeSet::new()),
        };
        self.switch_stack.push(SwitchCtx {
            has_default: false,
            is_enum,
            enum_variants,
            seen: BTreeSet::new(),
        });
        let mut checked_cases = Vec::new();
        for case in cases {
            let label = case.label.as_ref().map(|e| {
                let v = self.s.eval_const_expr(e);
                match v.and_then(|c| c.as_i64()) {
                    Some(v) => v,
                    None => {
                        self.err(
                            "E-CPP-CONSTEXPR",
                            &e.span,
                            "case label is not a constant expression",
                            "case labels must be compile-time constants",
                        );
                        0
                    }
                }
            });
            if let Some(l) = label {
                let ctx = self.switch_stack.last_mut().expect("switch ctx");
                ctx.seen.insert(l);
            }
            if label.is_none() {
                self.switch_stack
                    .last_mut()
                    .expect("switch ctx")
                    .has_default = true;
            }
            // Fallthrough warning for previous non-empty case
            let mut stmts = Vec::new();
            let saved = self.terminated;
            self.terminated = false;
            for s in &case.stmts {
                stmts.push(self.stmt(s));
            }
            let case_terminated = self.terminated;
            self.terminated = saved;
            if !case.stmts.is_empty() && !case_terminated && !case.has_fallthrough {
                // Only warn if a following case exists
                let idx = checked_cases.len();
                let _ = idx;
                let next_span = case.span.clone();
                self.warn(
                    "W-CPP-SWITCH-FALLTHROUGH",
                    &next_span,
                    "non-empty `case` falls through to the next case without `break`",
                    "add `break;` or mark intentional fallthrough with `[[fallthrough]];`",
                );
            }
            checked_cases.push(CheckedSwitchCase { label, stmts });
        }
        // Remove fallthrough warning for the last case (it doesn't fall through anywhere)
        let ctx = self.switch_stack.pop().expect("switch ctx");
        let covered = ctx.is_enum && ctx.seen == ctx.enum_variants && !ctx.enum_variants.is_empty();
        if !ctx.has_default && !covered {
            self.warn(
                "W-CPP-SWITCH-DEFAULT",
                span,
                "`switch` statement has no `default:` branch",
                "add a `default:` branch or cover all enumerators",
            );
        }
        CheckedStmt::Switch {
            cond: cond_e,
            cases: checked_cases,
            span: span.clone(),
        }
    }

    pub(crate) fn try_stmt(
        &mut self,
        try_body: &[Stmt],
        catches: &[super::super::ast::CatchClause],
        span: &Span,
    ) -> CheckedStmt {
        self.push_scope();
        let mut tb = Vec::new();
        for s in try_body {
            tb.push(self.stmt(s));
        }
        self.pop_scope();
        let saved = self.terminated;
        self.terminated = false;
        let mut cc = Vec::new();
        for c in catches {
            self.push_scope();
            let (catch_ty, match_class, var_name, by_ref) = match &c.param {
                None => (None, None, None, false),
                Some((te, name)) => {
                    let mut t = self.s.resolve_type(te);
                    t = substitute_tparam(&t, &self.tsubst);
                    let by_ref = t.is_ref();
                    let base = t.strip_ref().clone();
                    let mc = match &base {
                        CppType::Class(cn) => Some(cn.clone()),
                        _ => None,
                    };
                    if let Some(n) = name {
                        self.declare(
                            n,
                            VInfo {
                                ty: base.clone(),
                                is_const: te.is_const,
                                span: c.span.clone(),
                                ever_read: false,
                                init: true,
                                moved: false,
                                maybe_unused: false,
                                has_dtor: false,
                                known_null: false,
                                is_param: false,
                            },
                        );
                    }
                    (Some(base), mc, name.clone(), by_ref)
                }
            };
            let mut body = Vec::new();
            for s in &c.body {
                body.push(self.stmt(s));
            }
            self.pop_scope();
            cc.push(CheckedCatch {
                catch_ty,
                match_class,
                match_kind: None,
                var_name,
                by_ref,
                body,
                span: c.span.clone(),
            });
        }
        self.terminated = saved;
        CheckedStmt::Try {
            try_body: tb,
            catches: cc,
            span: span.clone(),
        }
    }
}

pub(crate) fn array_elem(ty: &CppType) -> CppType {
    match ty {
        CppType::Array { elem, .. } => (**elem).clone(),
        _ => ty.clone(),
    }
}

pub(crate) fn deduce_auto(ty: &CppType) -> CppType {
    match ty {
        CppType::LValueRef { inner, .. } | CppType::RValueRef { inner, .. } => (**inner).clone(),
        other => other.clone(),
    }
}

pub(crate) fn deduce_init_list(elems: &[CheckedExpr]) -> CppType {
    elems
        .first()
        .map(|e| e.ty.clone())
        .unwrap_or(CppType::Error)
}
