use super::*;

// ============================================================================
// Conversions & construction
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn construct_value(
        &mut self,
        ty: &CppType,
        mut args: Vec<CheckedExpr>,
        span: &Span,
    ) -> CheckedExpr {
        match ty {
            CppType::Class(cn) => {
                // Abstract check
                if let Some(ci) = self.s.classes.get(cn) {
                    if ci.is_abstract() && ci.stl_kind.is_none() {
                        let related: Vec<utiny_core::diagnostic::RelatedSpan> = ci
                            .abstract_methods
                            .iter()
                            .map(|(m, sp)| {
                                utiny_core::diagnostic::RelatedSpan::new(
                                    self.s.file.to_owned(),
                                    sp.start,
                                    sp.end,
                                    format!("pure virtual function '{m}' declared here"),
                                )
                            })
                            .collect();
                        self.err_rel(
                            "E-CPP-ABSTRACT-INST",
                            span,
                            format!("cannot instantiate abstract class '{cn}'"),
                            "override all pure virtual functions or use a derived class",
                            related,
                        );
                        return self.error_expr(span);
                    }
                }
                // std::string from const char* or empty
                if cn == "std::string" {
                    if args.is_empty() {
                        return CheckedExpr {
                            kind: CheckedExprKind::StrLit(Vec::new()),
                            ty: ty.clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        };
                    }
                    if args.len() == 1 {
                        return self.to_string_type(args.remove(0), span);
                    }
                }
                // STL class special constructions
                let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
                match stl {
                    Some(StlKind::Vector(elem)) => {
                        if args.is_empty() {
                            return CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::VecNew(elem),
                                    args: vec![],
                                },
                                ty: ty.clone(),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                        }
                        if args.len() == 1 {
                            if let CheckedExprKind::InitList(elems) = &args[0].kind.clone() {
                                let conv: Vec<CheckedExpr> = elems
                                    .iter()
                                    .map(|e| self.convert(e.clone(), &elem, span))
                                    .collect();
                                return CheckedExpr {
                                    kind: CheckedExprKind::StlOp {
                                        op: StlCallOp::VecNew(elem),
                                        args: conv,
                                    },
                                    ty: ty.clone(),
                                    cat: ValueCat::PRValue,
                                    span: span.clone(),
                                };
                            }
                        }
                    }
                    Some(StlKind::Array(elem, _)) => {
                        if args.len() == 1 {
                            if let CheckedExprKind::InitList(elems) = &args[0].kind.clone() {
                                let conv: Vec<CheckedExpr> = elems
                                    .iter()
                                    .map(|e| self.convert(e.clone(), &elem, span))
                                    .collect();
                                return CheckedExpr {
                                    kind: CheckedExprKind::InitList(conv),
                                    ty: ty.clone(),
                                    cat: ValueCat::PRValue,
                                    span: span.clone(),
                                };
                            }
                        }
                    }
                    Some(StlKind::Map(k, v)) | Some(StlKind::UnorderedMap(k, v)) => {
                        if args.is_empty() {
                            return CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::MapNew(k, v),
                                    args: vec![],
                                },
                                ty: ty.clone(),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                        }
                    }
                    Some(StlKind::Optional(inner)) => {
                        if args.is_empty() {
                            return CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::OptNone(inner),
                                    args: vec![],
                                },
                                ty: ty.clone(),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                        }
                        if args.len() == 1 {
                            let a = self.convert(args.remove(0), &inner, span);
                            return CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::OptSome(inner),
                                    args: vec![a],
                                },
                                ty: ty.clone(),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                        }
                    }
                    Some(StlKind::UniquePtr(inner)) => {
                        if args.is_empty() {
                            return CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::UniqueNull(inner),
                                    args: vec![],
                                },
                                ty: ty.clone(),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                        }
                    }
                    Some(StlKind::SharedPtr(inner)) => {
                        if args.is_empty() {
                            return CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::SharedNull(inner),
                                    args: vec![],
                                },
                                ty: ty.clone(),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                        }
                    }
                    Some(StlKind::Pair(a, b)) if args.len() == 2 => {
                        let ca = self.convert(args.remove(0), &a, span);
                        let cb = self.convert(args.remove(0), &b, span);
                        return CheckedExpr {
                            kind: CheckedExprKind::StlOp {
                                op: StlCallOp::PairMake(a, b),
                                args: vec![ca, cb],
                            },
                            ty: ty.clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        };
                    }
                    _ => {}
                }
                // Aggregate initialization `FixedSum<int,3>{{1,2,3}}`
                if args.len() == 1 {
                    if let CheckedExprKind::InitList(elems) = &args[0].kind.clone() {
                        let ci = self.s.classes.get(cn).cloned();
                        if let Some(ci) = ci {
                            if ci.fields.len() == 1 && ci.methods.iter().all(|m| !m.is_ctor) {
                                let fty = ci.fields[0].ty.clone();
                                let conv: Vec<CheckedExpr> = elems
                                    .iter()
                                    .map(|e| self.convert(e.clone(), &fty_elem(&fty), span))
                                    .collect();
                                return CheckedExpr {
                                    kind: CheckedExprKind::Construct {
                                        class_name: cn.clone(),
                                        ctor_mangled: None,
                                        args: vec![CheckedExpr {
                                            kind: CheckedExprKind::InitList(conv),
                                            ty: fty,
                                            cat: ValueCat::PRValue,
                                            span: span.clone(),
                                        }],
                                        is_aggregate: true,
                                    },
                                    ty: ty.clone(),
                                    cat: ValueCat::PRValue,
                                    span: span.clone(),
                                };
                            }
                        }
                    }
                }
                let ctor = self.resolve_ctor(cn, &mut args, span);
                CheckedExpr {
                    kind: CheckedExprKind::Construct {
                        class_name: cn.clone(),
                        ctor_mangled: ctor,
                        args,
                        is_aggregate: false,
                    },
                    ty: ty.clone(),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                }
            }
            CppType::Array { .. } => {
                if args.len() == 1 {
                    if let CheckedExprKind::InitList(_) = &args[0].kind {
                        return args.remove(0);
                    }
                }
                CheckedExpr {
                    kind: CheckedExprKind::InitList(args),
                    ty: ty.clone(),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                }
            }
            _ => {
                // Scalar functional cast: int(x), double(x)
                if args.len() == 1 {
                    let a = args.remove(0);
                    return self.convert(a, ty, span);
                }
                self.zero_value(ty, span)
            }
        }
    }
}
