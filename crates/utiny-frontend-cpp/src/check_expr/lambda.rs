use super::*;

// ============================================================================
// Conversions & construction
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn lambda(
        &mut self,
        capture_default: &CaptureDefault,
        captures: &[super::super::ast::LambdaCapture],
        params: &[super::super::ast::ParamDecl],
        ret_type: Option<&super::super::ast::TypeExpr>,
        body: &[Stmt],
        span: &Span,
    ) -> CheckedExpr {
        let id = self.s.next_lambda_id;
        self.s.next_lambda_id += 1;
        let mangled = format!("__cpp_lambda_{id}");
        // Captures
        let mut cap_infos: Vec<(String, CppType, bool)> = Vec::new();
        for c in captures {
            let by_ref = c.by_ref;
            if let Some(init) = &c.init {
                let ce = self.expr(init);
                cap_infos.push((c.name.clone(), ce.ty.clone(), by_ref));
            } else if let Some(v) = self.lookup(&c.name) {
                cap_infos.push((c.name.clone(), v.ty.clone(), by_ref));
                if let Some(v) = self.lookup_mut(&c.name) {
                    v.ever_read = true;
                }
            } else {
                self.err(
                    "E-CPP-BIND",
                    &c.span,
                    format!("cannot capture undeclared variable '{}'", c.name),
                    "capture only variables visible in the enclosing scope",
                );
            }
        }
        // Default captures: scan body for used enclosing variables (approximate: capture all locals by default)
        if *capture_default != CaptureDefault::None {
            let by_ref = *capture_default == CaptureDefault::ByRef;
            let outer: Vec<(String, CppType)> = self
                .scopes
                .iter()
                .flat_map(|s| s.iter().map(|(n, v)| (n.clone(), v.ty.clone())))
                .collect();
            for (n, t) in outer {
                if !cap_infos.iter().any(|(cn, _, _)| *cn == n) && n != "this" {
                    cap_infos.push((n, t, by_ref));
                }
            }
        }
        // Push a capture scope and check the body
        self.push_scope();
        for (n, t, _br) in &cap_infos {
            let ty = t.clone();
            self.declare(
                n,
                super::super::check::VInfo {
                    ty,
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
        }
        let mut cparams: Vec<CheckedParam> = Vec::new();
        let mut is_generic = false;
        for p in params {
            let mut ty = self.s.resolve_type(&p.ty);
            if matches!(p.ty.kind, super::super::ast::TypeExprKind::Auto) {
                is_generic = true;
                ty = CppType::Class(format!(
                    "__auto_{id}_{}",
                    p.name.clone().unwrap_or_default()
                ));
            }
            let name = p.name.clone().unwrap_or_default();
            self.declare(
                &name,
                super::super::check::VInfo {
                    ty: ty.clone(),
                    is_const: false,
                    span: p.span.clone(),
                    ever_read: false,
                    init: true,
                    moved: false,
                    maybe_unused: p.is_maybe_unused,
                    has_dtor: false,
                    known_null: false,
                    is_param: true,
                },
            );
            cparams.push(CheckedParam {
                name,
                ty,
                is_const: p.ty.is_const,
                is_this: false,
                span: p.span.clone(),
            });
        }
        // Generic lambda (has `auto` params): defer body checking to call sites,
        // where it is monomorphized with concrete argument types. Emit a stub
        // function so the stored closure value remains valid if never called.
        if is_generic {
            self.pop_scope();
            let stub_rt = ret_type
                .map(|t| self.s.resolve_type(t))
                .unwrap_or(CppType::LongLong);
            let stub_ret = CheckedExpr {
                kind: CheckedExprKind::IntLit(0),
                ty: stub_rt.clone(),
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
            let lam = CheckedLambda {
                id,
                mangled: mangled.clone(),
                captures: cap_infos.clone(),
                params: cparams.clone(),
                ret_type: stub_rt.clone(),
                body: vec![CheckedStmt::Return(Some(stub_ret), span.clone())],
                span: span.clone(),
            };
            self.lambdas.push(lam);
            self.s.generic_lambdas.insert(
                id,
                super::super::sema::GenericLambdaDef {
                    captures: cap_infos.clone(),
                    params: params.to_vec(),
                    ret_type: ret_type.cloned(),
                    body: body.to_vec(),
                    span: span.clone(),
                },
            );
            let ptys: Vec<CppType> = cparams.iter().map(|p| p.ty.clone()).collect();
            return CheckedExpr {
                kind: CheckedExprKind::MakeLambda {
                    lambda_id: id,
                    captures: cap_infos,
                },
                ty: CppType::Closure {
                    id,
                    params: ptys,
                    ret: Box::new(stub_rt),
                },
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        let saved_ret = std::mem::replace(
            &mut self.ret_ty,
            ret_type
                .map(|t| self.s.resolve_type(t))
                .unwrap_or(CppType::Error),
        );
        let saved_term = self.terminated;
        self.terminated = false;
        let mut body_stmts = Vec::new();
        for s in body {
            body_stmts.push(self.stmt(s));
        }
        // Deduce return type if auto
        let mut rt = self.ret_ty.clone();
        if matches!(rt, CppType::Error) {
            rt = body_stmts
                .iter()
                .find_map(|s| {
                    if let CheckedStmt::Return(Some(e), _) = s {
                        Some(e.ty.clone())
                    } else {
                        None
                    }
                })
                .unwrap_or(CppType::Void);
        }
        self.terminated = saved_term;
        self.ret_ty = saved_ret;
        self.pop_scope();
        let lam = CheckedLambda {
            id,
            mangled: mangled.clone(),
            captures: cap_infos.clone(),
            params: cparams.clone(),
            ret_type: rt.clone(),
            body: body_stmts,
            span: span.clone(),
        };
        self.lambdas.push(lam);
        let ptys: Vec<CppType> = cparams.iter().map(|p| p.ty.clone()).collect();
        CheckedExpr {
            kind: CheckedExprKind::MakeLambda {
                lambda_id: id,
                captures: cap_infos,
            },
            ty: CppType::Closure {
                id,
                params: ptys,
                ret: Box::new(rt),
            },
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }
}
