use super::*;

// ============================================================================
// Variable initializers
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn var_init_from_expr(
        &mut self,
        _ty: &CppType,
        e: CheckedExpr,
        _span: &Span,
    ) -> CheckedVarInit {
        match &e.kind {
            CheckedExprKind::Construct {
                class_name,
                ctor_mangled,
                args,
                is_aggregate: _,
            } => CheckedVarInit::CtorCall {
                class_name: class_name.clone(),
                ctor_mangled: ctor_mangled.clone(),
                args: args.clone(),
            },
            CheckedExprKind::InitList(elems) => CheckedVarInit::Aggregate(elems.clone()),
            _ => CheckedVarInit::Expr(e),
        }
    }

    pub(crate) fn brace_init(
        &mut self,
        ty: &CppType,
        elems: Vec<CheckedExpr>,
        span: &Span,
    ) -> CheckedVarInit {
        // std::vector / initializer-list style
        if let CppType::Class(cn) = ty {
            let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
            if let Some(StlKind::Vector(elem)) = stl {
                let converted: Vec<CheckedExpr> = elems
                    .into_iter()
                    .map(|e| self.convert(e, &elem, span))
                    .collect();
                return CheckedVarInit::Expr(CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::VecNew(elem.clone()),
                        args: converted,
                    },
                    ty: ty.clone(),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                });
            }
        }
        if let CppType::Array { elem, .. } = ty {
            let converted: Vec<CheckedExpr> = elems
                .into_iter()
                .map(|e| self.convert(e, elem, span))
                .collect();
            return CheckedVarInit::Aggregate(converted);
        }
        if let CppType::Class(cn) = ty {
            // Aggregate or std::array
            let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
            if let Some(StlKind::Array(elem, _)) = stl {
                let converted: Vec<CheckedExpr> = elems
                    .into_iter()
                    .map(|e| self.convert(e, &elem, span))
                    .collect();
                return CheckedVarInit::Aggregate(converted);
            }
            // Aggregate struct: match fields in order
            if let Some(ci) = self.s.classes.get(cn).cloned() {
                if !ci.fields.is_empty() && elems.len() == 1 {
                    // `fs{{1,2,3}}` single brace for array field
                    if matches!(ci.fields[0].ty, CppType::Array { .. }) {
                        if let CheckedExprKind::InitList(inner) = &elems[0].kind.clone() {
                            let conv: Vec<CheckedExpr> = inner
                                .iter()
                                .map(|e| {
                                    self.convert(e.clone(), &array_elem(&ci.fields[0].ty), span)
                                })
                                .collect();
                            return CheckedVarInit::Aggregate(vec![CheckedExpr {
                                kind: CheckedExprKind::InitList(conv),
                                ty: ci.fields[0].ty.clone(),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            }]);
                        }
                    }
                }
            }
            // C++ [dcl.init.aggr]: a class with no user-provided constructor
            // and no STL kind is an aggregate — brace elements initialize
            // members in declaration order. Route to the aggregate path
            // instead of resolve_ctor: the synthesized default ctor never
            // matches a non-empty brace list, which used to strand the
            // object cell (orphan stack operand -> E-IR-SHAPE).
            if let Some(ci) = self.s.classes.get(cn).cloned() {
                let has_user_ctor = ci.methods.iter().any(|m| m.is_ctor && !m.is_defaulted);
                if !has_user_ctor
                    && ci.stl_kind.is_none()
                    && !ci.fields.is_empty()
                    && elems.len() == ci.fields.len()
                {
                    let converted = elems
                        .into_iter()
                        .zip(ci.fields.iter())
                        .map(|(e, f)| self.convert(e, &f.ty, span))
                        .collect();
                    return CheckedVarInit::Aggregate(converted);
                }
            }
            let ce = self.construct_value(ty, elems, span);
            return self.var_init_from_expr(ty, ce, span);
        }
        // Scalar brace init
        let e = elems
            .into_iter()
            .next()
            .unwrap_or_else(|| self.zero_value(ty, span));
        CheckedVarInit::Expr(self.convert(e, ty, span))
    }
}
