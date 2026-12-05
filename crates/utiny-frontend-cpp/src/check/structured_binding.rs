use super::*;

// ============================================================================
// Statements
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn structured_binding(
        &mut self,
        names: &[(String, Span)],
        init: &Expr,
        span: &Span,
    ) -> CheckedStmt {
        let ce = self.expr(init);
        let base_ty = ce.ty.clone();
        let mut out = Vec::new();
        // Hidden temp holding the value
        let tmp = format!("__sb_{}", names.first().map(|n| n.1.start).unwrap_or(0));
        let tmp_inserted = self.declare(
            &tmp,
            VInfo {
                ty: base_ty.clone(),
                is_const: false,
                span: span.clone(),
                ever_read: true,
                init: true,
                moved: false,
                maybe_unused: true,
                has_dtor: false,
                known_null: false,
                is_param: false,
            },
        );
        let _ = tmp_inserted;
        out.push(CheckedStmt::VarDecl(CheckedVarDecl {
            name: tmp.clone(),
            ty: base_ty.clone(),
            is_const: false,
            init: Some(CheckedVarInit::Expr(ce)),
            dtor_mangled: None,
            span: span.clone(),
        }));
        // Resolve each name to a field/index
        let fields: Vec<(String, CppType, usize)> = match &base_ty {
            CppType::Class(cn) => {
                let ci = self.s.classes.get(cn).cloned();
                match ci {
                    Some(ci) if ci.stl_kind.is_some() || !ci.fields.is_empty() => ci
                        .fields
                        .iter()
                        .map(|f| (f.name.clone(), f.ty.clone(), f.field_idx))
                        .collect(),
                    _ => Vec::new(),
                }
            }
            CppType::Array { elem, .. } => (0..names.len())
                .map(|i| (format!("{i}"), (*elem.clone()), i))
                .collect(),
            _ => Vec::new(),
        };
        for (i, (name, nspan)) in names.iter().enumerate() {
            let Some((_, fty, fidx)) = fields.get(i) else {
                self.err(
                    "E-CPP-BIND",
                    nspan,
                    format!("cannot bind '{name}' in structured binding"),
                    "structured binding arity must match the destructured type",
                );
                continue;
            };
            let access = CheckedExpr {
                kind: match &base_ty {
                    CppType::Class(cn) => CheckedExprKind::FieldAccess {
                        base: Box::new(CheckedExpr {
                            kind: CheckedExprKind::Var(tmp.clone()),
                            ty: base_ty.clone(),
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        }),
                        is_arrow: false,
                        owner_class: cn.clone(),
                        field_idx: *fidx,
                        base_path: Vec::new(),
                    },
                    _ => CheckedExprKind::ArrayIndex {
                        base: Box::new(CheckedExpr {
                            kind: CheckedExprKind::Var(tmp.clone()),
                            ty: base_ty.clone(),
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        }),
                        index: Box::new(self.int_expr(i as i64, nspan)),
                    },
                },
                ty: fty.clone(),
                cat: ValueCat::LValue,
                span: nspan.clone(),
            };
            self.declare(
                name,
                VInfo {
                    ty: fty.clone(),
                    is_const: false,
                    span: nspan.clone(),
                    ever_read: false,
                    init: true,
                    moved: false,
                    maybe_unused: false,
                    has_dtor: false,
                    known_null: false,
                    is_param: false,
                },
            );
            out.push(CheckedStmt::VarDecl(CheckedVarDecl {
                name: name.clone(),
                ty: fty.clone(),
                is_const: false,
                init: Some(CheckedVarInit::Expr(access)),
                dtor_mangled: None,
                span: nspan.clone(),
            }));
        }
        CheckedStmt::Block(out, span.clone())
    }

    pub(crate) fn return_stmt(&mut self, e: Option<&Expr>, span: &Span) -> CheckedStmt {
        match e {
            None => {
                if self.ret_ty != CppType::Void {
                    let is_main = self.fn_label == "main" || self.fn_label == "int main()";
                    if !is_main {
                        self.err(
                            "E-CPP-MISSING-RETURN",
                            span,
                            format!("non-void function '{}' must return a value", self.fn_label),
                            "return a value of the declared return type",
                        );
                    }
                }
                self.terminated = true;
                CheckedStmt::Return(None, span.clone())
            }
            Some(re) => {
                let ce = self.expr(re);
                // Escaping reference check: returning a local by reference/pointer.
                if (self.ret_ty.is_ref() || matches!(self.ret_ty, CppType::Pointer { .. }))
                    && !matches!(self.ret_ty, CppType::Pointer { is_const: true, .. })
                {
                    if let CheckedExprKind::Var(name) = &ce.kind {
                        let is_local = self
                            .lookup(name)
                            .is_some_and(|v| !v.is_param && !matches!(v.ty, CppType::Class(_)));
                        let vspan = self.lookup(name).map(|v| v.span.clone());
                        if is_local && self.lookup(name).is_some() {
                            // Allow returning locals only if ret type is not ref/pointer
                            if self.ret_ty.is_ref() {
                                self.err_rel(
                                    "E-CPP-ESCAPING-REF",
                                    span,
                                    format!("returning reference to local variable '{name}'"),
                                    "return by value or allocate the object on the heap",
                                    vec![RelatedSpan::new(
                                        self.s.file.to_owned(),
                                        vspan.clone().unwrap_or(0..0).start,
                                        vspan.unwrap_or(0..0).end,
                                        "local declared here".to_owned(),
                                    )],
                                );
                            }
                        }
                    }
                }
                if self.ret_ty.is_ref() {
                    if let CheckedExprKind::Var(name) = &ce.kind {
                        let local = self.lookup(name).is_some_and(|v| !v.is_param);
                        if local {
                            let vspan = self.lookup(name).map(|v| v.span.clone()).unwrap_or(0..0);
                            self.err_rel(
                                "E-CPP-ESCAPING-REF",
                                span,
                                format!("returning reference to local variable '{name}'"),
                                "return by value or extend the variable's lifetime",
                                vec![RelatedSpan::new(
                                    self.s.file.to_owned(),
                                    vspan.start,
                                    vspan.end,
                                    "local declared here".to_owned(),
                                )],
                            );
                        }
                    }
                }
                let conv = if self.ret_ty == CppType::Void {
                    ce
                } else {
                    self.convert(ce, &self.ret_ty.clone(), span)
                };
                self.terminated = true;
                CheckedStmt::Return(Some(conv), span.clone())
            }
        }
    }

    pub(crate) fn if_stmt(
        &mut self,
        is_constexpr: bool,
        init: Option<&Stmt>,
        cond: &Expr,
        then_branch: &Stmt,
        else_branch: Option<&Stmt>,
        span: &Span,
    ) -> CheckedStmt {
        if is_constexpr {
            let v = self.s.eval_const_expr(cond);
            return match v.map(|c| c.as_bool()) {
                Some(true) => self.stmt(then_branch),
                Some(false) => else_branch
                    .map(|e| self.stmt(e))
                    .unwrap_or(CheckedStmt::Empty),
                None => {
                    self.err(
                        "E-CPP-CONSTEXPR",
                        &cond.span,
                        "`if constexpr` condition is not a constant expression",
                        "use a compile-time evaluable condition",
                    );
                    CheckedStmt::Empty
                }
            };
        }
        self.push_scope();
        let init_stmt = init.map(|s| self.stmt(s));
        let c = self.expr(cond);
        let c = self.to_bool(c, &cond.span);
        let saved = self.terminated;
        self.terminated = false;
        let t = self.stmt(then_branch);
        let t_term = self.terminated;
        self.terminated = false;
        let e = else_branch.map(|x| self.stmt(x));
        let e_term = self.terminated;
        self.terminated = saved || (t_term && e.is_some() && e_term);
        self.pop_scope();
        let then_b = match init_stmt {
            Some(i) => Box::new(CheckedStmt::Block(vec![i, t], span.clone())),
            None => Box::new(t),
        };
        CheckedStmt::If {
            cond: c,
            then_branch: then_b,
            else_branch: e.map(Box::new),
            span: span.clone(),
        }
    }

    pub(crate) fn for_stmt(
        &mut self,
        init: Option<&Stmt>,
        cond: Option<&Expr>,
        step: Option<&Expr>,
        body: &Stmt,
        span: &Span,
    ) -> CheckedStmt {
        self.push_scope();
        let init_b = init.map(|s| Box::new(self.stmt(s)));
        let cond_c = cond.map(|c| {
            let ce = self.expr(c);
            self.to_bool(ce, &c.span)
        });
        let step_c = step.map(|s| self.expr(s));
        let saved = self.terminated;
        self.terminated = false;
        self.loop_depth += 1;
        let body_b = self.stmt(body);
        self.loop_depth -= 1;
        self.terminated = saved;
        self.pop_scope();
        CheckedStmt::For {
            init: init_b,
            cond: cond_c,
            step: step_c,
            body: Box::new(body_b),
            span: span.clone(),
        }
    }
}
