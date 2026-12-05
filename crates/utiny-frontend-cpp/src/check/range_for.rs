use super::*;

// ============================================================================
// Statements
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn range_for(
        &mut self,
        decl: &RangeForDecl,
        range: &Expr,
        body: &Stmt,
        span: &Span,
    ) -> CheckedStmt {
        let range_e = self.expr(range);
        let range_ty = range_e.ty.clone();
        let base = range_ty.strip_ref().clone();
        let tag = span.start;
        let range_name = format!("__rf_range_{tag}");
        let begin_name = format!("__rf_begin_{tag}");
        let end_name = format!("__rf_end_{tag}");

        // Determine container kind + element type + iterator ops
        let (elem_ty, begin_op): (CppType, StlCallOp) = match &base {
            CppType::Class(cn) => {
                let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
                match stl {
                    Some(StlKind::Vector(e)) => (e.clone(), StlCallOp::VecBegin(e.clone())),
                    Some(StlKind::Array(e, n)) => (e.clone(), StlCallOp::ArrBegin(e.clone(), n)),
                    Some(StlKind::Map(k, v)) | Some(StlKind::UnorderedMap(k, v)) => (
                        CppType::Class(format!("std::pair<{}, {}>", k.display(), v.display())),
                        StlCallOp::MapBegin(k.clone(), v.clone()),
                    ),
                    Some(StlKind::String) | Some(StlKind::StringView) => {
                        (CppType::Char, StlCallOp::StrBegin)
                    }
                    _ => {
                        self.err(
                            "E-CPP-BIND",
                            &range.span,
                            format!(
                                "type '{}' is not iterable in a range-for loop",
                                base.display()
                            ),
                            "range-for requires an array, std::vector, std::map, or std::string",
                        );
                        return CheckedStmt::Empty;
                    }
                }
            }
            CppType::Array { elem, .. } => ((*elem.clone()), StlCallOp::ArrBegin(*elem.clone(), 0)),
            _ => {
                self.err(
                    "E-CPP-BIND",
                    &range.span,
                    format!(
                        "type '{}' is not iterable in a range-for loop",
                        base.display()
                    ),
                    "range-for requires an array, std::vector, std::map, or std::string",
                );
                return CheckedStmt::Empty;
            }
        };
        let end_op = match &begin_op {
            StlCallOp::VecBegin(e) => StlCallOp::VecEnd(e.clone()),
            StlCallOp::ArrBegin(e, n) => StlCallOp::ArrEnd(e.clone(), *n),
            StlCallOp::MapBegin(k, v) => StlCallOp::MapEnd(k.clone(), v.clone()),
            StlCallOp::StrBegin => StlCallOp::StrEnd,
            _ => unreachable!(),
        };
        // Ensure the iterator classes are registered so the lowerer has a layout.
        match &begin_op {
            StlCallOp::VecBegin(e) => {
                let n = format!("std::vector<{}>::iterator", e.display());
                self.s.ensure_stl_class(&n, StlKind::VectorIter(e.clone()));
            }
            StlCallOp::ArrBegin(e, n) => {
                let nm = format!("std::array<{}, {}>::iterator", e.display(), n);
                self.s
                    .ensure_stl_class(&nm, StlKind::ArrayIter(e.clone(), *n));
            }
            StlCallOp::MapBegin(k, v) => {
                let n = format!("std::map<{}, {}>::iterator", k.display(), v.display());
                self.s
                    .ensure_stl_class(&n, StlKind::MapIter(k.clone(), v.clone()));
            }
            StlCallOp::StrBegin => {
                self.s
                    .ensure_stl_class("std::string::iterator", StlKind::StringIter);
            }
            _ => {}
        };
        let iter_ty = match &begin_op {
            StlCallOp::VecBegin(e) => {
                CppType::Class(format!("std::vector<{}>::iterator", e.display()))
            }
            StlCallOp::ArrBegin(e, n) => {
                CppType::Class(format!("std::array<{}, {}>::iterator", e.display(), n))
            }
            StlCallOp::MapBegin(k, v) => CppType::Class(format!(
                "std::map<{}, {}>::iterator",
                k.display(),
                v.display()
            )),
            StlCallOp::StrBegin => CppType::Class("std::string::iterator".to_owned()),
            _ => CppType::Class("std::string::iterator".to_owned()),
        };

        let mut out = Vec::new();
        self.push_scope();
        // __range = range
        self.declare(
            &range_name,
            VInfo {
                ty: base.clone(),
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
        out.push(CheckedStmt::VarDecl(CheckedVarDecl {
            name: range_name.clone(),
            ty: base.clone(),
            is_const: false,
            init: Some(CheckedVarInit::Expr(range_e)),
            dtor_mangled: None,
            span: span.clone(),
        }));
        let mk_iter = |op: StlCallOp, name: &str| {
            CheckedStmt::VarDecl(CheckedVarDecl {
                name: name.to_owned(),
                ty: iter_ty.clone(),
                is_const: false,
                init: Some(CheckedVarInit::Expr(CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op,
                        args: vec![CheckedExpr {
                            kind: CheckedExprKind::Var(range_name.clone()),
                            ty: base.clone(),
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        }],
                    },
                    ty: iter_ty.clone(),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })),
                dtor_mangled: None,
                span: span.clone(),
            })
        };
        self.declare(
            &begin_name,
            VInfo {
                ty: iter_ty.clone(),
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
        self.declare(
            &end_name,
            VInfo {
                ty: iter_ty.clone(),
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
        out.push(mk_iter(begin_op.clone(), &begin_name));
        out.push(mk_iter(end_op, &end_name));

        // Loop variable
        let var_name = decl
            .names
            .first()
            .map(|(n, _)| n.clone())
            .unwrap_or_else(|| "__x".to_owned());
        let is_ref = matches!(
            decl.ty.kind,
            super::super::ast::TypeExprKind::LValueRef(_)
                | super::super::ast::TypeExprKind::RValueRef(_)
        );
        let loop_body: CheckedStmt = {
            self.push_scope();
            if is_ref {
                self.aliases.last_mut().expect("alias scope").insert(
                    var_name.clone(),
                    AliasInfo {
                        container: begin_name.clone(),
                        elem_ty: elem_ty.clone(),
                        iter_ty: iter_ty.clone(),
                    },
                );
            } else {
                let deref = CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::IterDeref(elem_ty.clone()),
                        args: vec![CheckedExpr {
                            kind: CheckedExprKind::Var(begin_name.clone()),
                            ty: iter_ty.clone(),
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        }],
                    },
                    ty: elem_ty.clone(),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
                self.declare(
                    &var_name,
                    VInfo {
                        ty: elem_ty.clone(),
                        is_const: decl.ty.is_const,
                        span: span.clone(),
                        ever_read: false,
                        init: true,
                        moved: false,
                        maybe_unused: false,
                        has_dtor: false,
                        known_null: false,
                        is_param: false,
                    },
                );
                // Materialize `x = *begin` at loop-body start
                let decl_stmt = CheckedStmt::VarDecl(CheckedVarDecl {
                    name: var_name.clone(),
                    ty: elem_ty.clone(),
                    is_const: decl.ty.is_const,
                    init: Some(CheckedVarInit::Expr(deref)),
                    dtor_mangled: None,
                    span: span.clone(),
                });
                let saved = self.terminated;
                self.terminated = false;
                self.loop_depth += 1;
                let b = self.stmt(body);
                self.loop_depth -= 1;
                self.terminated = saved;
                self.pop_scope();
                let cond = CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::IterNe(elem_ty.clone()),
                        args: vec![
                            CheckedExpr {
                                kind: CheckedExprKind::Var(begin_name.clone()),
                                ty: iter_ty.clone(),
                                cat: ValueCat::LValue,
                                span: span.clone(),
                            },
                            CheckedExpr {
                                kind: CheckedExprKind::Var(end_name.clone()),
                                ty: iter_ty.clone(),
                                cat: ValueCat::LValue,
                                span: span.clone(),
                            },
                        ],
                    },
                    ty: CppType::Bool,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
                let step = CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::IterInc(elem_ty.clone()),
                        args: vec![CheckedExpr {
                            kind: CheckedExprKind::Var(begin_name.clone()),
                            ty: iter_ty.clone(),
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        }],
                    },
                    ty: iter_ty.clone(),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
                out.push(CheckedStmt::For {
                    init: None,
                    cond: Some(cond),
                    step: Some(step),
                    body: Box::new(CheckedStmt::Block(vec![decl_stmt, b], span.clone())),
                    span: span.clone(),
                });
                self.pop_scope();
                return CheckedStmt::Block(out, span.clone());
            }
            let saved = self.terminated;
            self.terminated = false;
            self.loop_depth += 1;
            let b = self.stmt(body);
            self.loop_depth -= 1;
            self.terminated = saved;
            self.pop_scope();
            b
        };
        let cond = CheckedExpr {
            kind: CheckedExprKind::StlOp {
                op: StlCallOp::IterNe(elem_ty.clone()),
                args: vec![
                    CheckedExpr {
                        kind: CheckedExprKind::Var(begin_name.clone()),
                        ty: iter_ty.clone(),
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    },
                    CheckedExpr {
                        kind: CheckedExprKind::Var(end_name.clone()),
                        ty: iter_ty.clone(),
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    },
                ],
            },
            ty: CppType::Bool,
            cat: ValueCat::PRValue,
            span: span.clone(),
        };
        let step = CheckedExpr {
            kind: CheckedExprKind::StlOp {
                op: StlCallOp::IterInc(elem_ty.clone()),
                args: vec![CheckedExpr {
                    kind: CheckedExprKind::Var(begin_name.clone()),
                    ty: iter_ty.clone(),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                }],
            },
            ty: iter_ty.clone(),
            cat: ValueCat::PRValue,
            span: span.clone(),
        };
        out.push(CheckedStmt::For {
            init: None,
            cond: Some(cond),
            step: Some(step),
            body: Box::new(loop_body),
            span: span.clone(),
        });
        self.pop_scope();
        CheckedStmt::Block(out, span.clone())
    }
}
