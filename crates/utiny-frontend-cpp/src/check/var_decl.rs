use super::*;

// ============================================================================
// Statements
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn var_decl(
        &mut self,
        vd: &super::super::ast::VarDecl,
        _span: &Span,
    ) -> CheckedStmt {
        let mut ty = self.s.resolve_type(&vd.ty);
        ty = substitute_tparam(&ty, &self.tsubst);
        let is_auto = matches!(vd.ty.kind, super::super::ast::TypeExprKind::Auto);
        let is_const = vd.ty.is_const || vd.is_constexpr;
        // Review r2 stopgap R2-02 (decision 27): function-local `static`
        // storage duration is not modeled, so a mutable static local
        // silently resets on every call. Reject it; `static const` locals
        // keep their correct constant value. This gate covers both callers
        // of var_decl: plain local statements (Stmt::VarDecl) and the
        // trailing variables of function-local class declarations
        // (Stmt::LocalItem).
        if vd.is_static && !is_const {
            self.s
                .bag
                .push_boxed(utiny_frontend_spi::unsupported_feature(
                    self.s.file,
                    vd.span.clone(),
                    "mutable.static.local",
                    &format!(
                        "static local '{}' is mutable; only static const locals are supported",
                        vd.name
                    ),
                    "add `const` or use an automatic (non-static) variable instead",
                ));
        }

        // Evaluate initializer first for auto deduction.
        let mut init: Option<CheckedVarInit> = None;
        let mut deduced = ty.clone();
        match &vd.init {
            Some(super::super::ast::VarInit::Assign(e)) => {
                if let ExprKind::InitList(elems) = &e.kind {
                    // `= {a, b, c}` brace init
                    let checked: Vec<CheckedExpr> = elems.iter().map(|x| self.expr(x)).collect();
                    let target = if is_auto {
                        deduce_init_list(&checked)
                    } else {
                        deduced.clone()
                    };
                    deduced = target.clone();
                    init = Some(self.brace_init(&target, checked, &e.span));
                } else {
                    let ce = self.expr(e);
                    if is_auto {
                        deduced = deduce_auto(&ce.ty);
                    }
                    let cv = self.convert(ce, &deduced, &e.span);
                    init = Some(self.var_init_from_expr(&deduced, cv, &e.span));
                }
            }
            Some(super::super::ast::VarInit::Direct(args)) => {
                let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
                if is_auto {
                    deduced =
                        deduce_auto(checked.first().map(|c| &c.ty).unwrap_or(&CppType::Error));
                }
                let ce = self.construct_value(&deduced, checked, &vd.span);
                init = Some(self.var_init_from_expr(&deduced, ce, &vd.span));
            }
            Some(super::super::ast::VarInit::Brace(args)) => {
                let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
                if is_auto {
                    deduced =
                        deduce_auto(checked.first().map(|c| &c.ty).unwrap_or(&CppType::Error));
                }
                init = Some(self.brace_init(&deduced, checked, &vd.span));
            }
            None => {}
        }
        if is_auto && matches!(deduced, CppType::Error) {
            self.err(
                "E-CPP-BIND",
                &vd.name_span,
                format!("cannot deduce type for 'auto {}'", vd.name),
                "provide an initializer from which the type can be deduced",
            );
        }
        // constexpr check
        if vd.is_constexpr {
            let ok = match &vd.init {
                Some(super::super::ast::VarInit::Assign(e)) => self.s.eval_const_expr(e).is_some(),
                Some(super::super::ast::VarInit::Direct(args))
                | Some(super::super::ast::VarInit::Brace(args)) => {
                    args.len() == 1 && self.s.eval_const_expr(&args[0]).is_some()
                }
                None => false,
            };
            if !ok {
                self.err(
                    "E-CPP-CONSTEXPR",
                    &vd.name_span,
                    format!(
                        "constexpr variable '{}' is not initialized by a constant expression",
                        vd.name
                    ),
                    "initialize with a compile-time constant expression",
                );
            }
        }
        // Abstract class instantiation check.
        if let CppType::Class(cn) = &deduced {
            if let Some(ci) = self.s.classes.get(cn) {
                if ci.is_abstract() && ci.stl_kind.is_none() {
                    let abstract_methods: Vec<(String, Span)> = ci.abstract_methods.clone();
                    let related: Vec<RelatedSpan> = abstract_methods
                        .iter()
                        .map(|(m, sp)| {
                            RelatedSpan::new(
                                self.s.file.to_owned(),
                                sp.start,
                                sp.end,
                                format!("pure virtual function '{m}' declared here"),
                            )
                        })
                        .collect();
                    self.err_rel(
                        "E-CPP-ABSTRACT-INST",
                        &vd.name_span,
                        format!("cannot instantiate abstract class '{cn}'"),
                        "override all pure virtual functions or hold a pointer/reference",
                        related,
                    );
                }
            }
        }
        let has_dtor = self.s.dtor_for_type(&deduced).is_some()
            || matches!(&deduced, CppType::Class(cn) if self.s.classes.get(cn).is_some_and(|c| c.needs_dtor));
        let dtor_mangled = self.s.dtor_for_type(&deduced);
        let known_null = match &vd.init {
            Some(super::super::ast::VarInit::Assign(e)) => matches!(e.kind, ExprKind::Nullptr),
            Some(super::super::ast::VarInit::Direct(args))
            | Some(super::super::ast::VarInit::Brace(args)) => {
                args.len() == 1 && matches!(args[0].kind, ExprKind::Nullptr)
            }
            None => false,
        };
        // Class-type variables are default-initialized by their constructor
        // (real or synthesized), so they never count as uninitialized.
        let default_initialized = matches!(&deduced, CppType::Class(_));
        let inserted = self.declare(
            &vd.name,
            VInfo {
                ty: deduced.clone(),
                is_const,
                span: vd.name_span.clone(),
                ever_read: false,
                init: init.is_some() || default_initialized,
                moved: false,
                maybe_unused: vd.is_maybe_unused,
                has_dtor,
                known_null,
                is_param: false,
            },
        );
        if !inserted {
            let first_span = self
                .lookup(&vd.name)
                .map(|v| v.span.clone())
                .unwrap_or(0..0);
            self.err_rel(
                "E-CPP-REDEF",
                &vd.name_span,
                format!("redefinition of local variable '{}'", vd.name),
                "rename the second variable or assign to the existing one",
                vec![RelatedSpan::new(
                    self.s.file.to_owned(),
                    first_span.start,
                    first_span.end,
                    "first defined here".to_owned(),
                )],
            );
        }
        // Track variables initialized from a generic lambda so call sites can
        // monomorphize the right lambda body.
        if let Some(CheckedVarInit::Expr(ie)) = &init {
            if let CheckedExprKind::MakeLambda { lambda_id, .. } = &ie.kind {
                if self.s.generic_lambdas.contains_key(lambda_id) {
                    self.generic_lambda_vars.insert(vd.name.clone(), *lambda_id);
                }
            }
        }
        CheckedStmt::VarDecl(CheckedVarDecl {
            name: vd.name.clone(),
            ty: deduced,
            is_const,
            init,
            dtor_mangled,
            span: vd.name_span.clone(),
        })
    }
}
