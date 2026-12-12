use super::*;

// ============================================================================
// Conversions & construction
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    /// Monomorphize a generic lambda for concrete argument types (memoized).
    pub(crate) fn instantiate_generic_lambda(
        &mut self,
        gid: usize,
        arg_tys: &[CppType],
        span: &Span,
    ) -> usize {
        let key = format!(
            "{}:{}",
            gid,
            arg_tys
                .iter()
                .map(|t| t.display())
                .collect::<Vec<_>>()
                .join(",")
        );
        if let Some(id) = self.s.generic_lambda_inst.get(&key) {
            return *id;
        }
        let def = self
            .s
            .generic_lambdas
            .get(&gid)
            .cloned()
            .expect("generic lambda def");
        let new_id = self.s.next_lambda_id;
        self.s.next_lambda_id += 1;
        let mangled = format!("__cpp_lambda_{new_id}");
        self.push_scope();
        for (n, t, _br) in &def.captures {
            self.declare(
                n,
                super::super::check::VInfo {
                    ty: t.clone(),
                    is_const: false,
                    span: def.span.clone(),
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
        for (i, p) in def.params.iter().enumerate() {
            let ty = if matches!(p.ty.kind, super::super::ast::TypeExprKind::Auto) {
                arg_tys.get(i).cloned().unwrap_or(CppType::Error)
            } else {
                self.s.resolve_type(&p.ty)
            };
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
        let saved_ret = std::mem::replace(
            &mut self.ret_ty,
            def.ret_type
                .as_ref()
                .map(|t| self.s.resolve_type(t))
                .unwrap_or(CppType::Error),
        );
        let saved_term = self.terminated;
        self.terminated = false;
        let mut body_stmts = Vec::new();
        for s in &def.body {
            body_stmts.push(self.stmt(s));
        }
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
            id: new_id,
            mangled,
            captures: def.captures.clone(),
            params: cparams,
            ret_type: rt,
            body: body_stmts,
            span: def.span.clone(),
        };
        self.lambdas.push(lam);
        self.s.generic_lambda_inst.insert(key, new_id);
        let _ = span;
        new_id
    }
}

pub(super) fn fty_elem(ty: &CppType) -> CppType {
    match ty {
        CppType::Array { elem, .. } => (**elem).clone(),
        other => other.clone(),
    }
}

// ============================================================================
// operator() and operator[] resolution
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn try_operator_call(
        &mut self,
        recv: CheckedExpr,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let CppType::Class(cname) = recv.ty.strip_ref().clone() else {
            return None;
        };
        let (mut found, pending_raw): (Vec<MethodInfo>, Vec<Vec<Option<crate::ast::Expr>>>) = {
            let ci = self.s.classes.get(&cname)?;
            let filtered: Vec<(usize, MethodInfo)> = ci
                .methods
                .iter()
                .enumerate()
                .filter(|(_, m)| m.op_kind == Some(super::super::ast::OpKind::Call))
                .map(|(i, m)| (i, m.clone()))
                .collect();
            // N-33 [dcl.fct.default]: clones snapshot the class table where
            // default_args are still empty until the body check runs; carry
            // the raw defaults so the overload step can check them now.
            let raws: Vec<Vec<Option<crate::ast::Expr>>> = filtered
                .iter()
                .map(|(i, m)| {
                    if !m.default_args.is_empty() {
                        return Vec::new();
                    }
                    self.s
                        .pending_method_bodies
                        .iter()
                        .find(|pm| pm.class_name == cname && pm.method_idx == *i)
                        .map(|pm| pm.decl.params.iter().map(|p| p.default.clone()).collect())
                        .unwrap_or_default()
                })
                .collect();
            (filtered.into_iter().map(|(_, m)| m).collect(), raws)
        };
        if found.is_empty() {
            return None;
        }
        for (m, raw) in found.iter_mut().zip(pending_raw) {
            if raw.is_empty() {
                continue;
            }
            let defs: Vec<Option<CheckedExpr>> = raw
                .iter()
                .map(|d| d.as_ref().map(|e| self.expr(e)))
                .collect();
            m.default_args = defs;
        }
        Some(self.resolve_method_overload(recv, &cname, "operator()", found, args, span))
    }

    pub(crate) fn try_operator_subscript(
        &mut self,
        recv: CheckedExpr,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let CppType::Class(cname) = recv.ty.strip_ref().clone() else {
            return None;
        };
        // [class.member.lookup]: inherited operator[] participates.
        let found: Vec<MethodInfo> = self
            .s
            .find_methods_by_op_kind(&cname, super::super::ast::OpKind::Subscript);
        if found.is_empty() {
            return None;
        }
        Some(self.resolve_method_overload(recv, &cname, "operator[]", found, args, span))
    }
}

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn make_smart_ptr(
        &mut self,
        name: &str,
        elem: CppType,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> CheckedExpr {
        let elem_cls = match &elem {
            CppType::Class(cn) => Some(cn.clone()),
            _ => None,
        };
        let dtor = elem_cls.and_then(|cn| self.s.dtor_for_type(&CppType::Class(cn)));
        let (op, ret_ty) = if name == "make_unique" {
            (
                StlCallOp::UniqueMake(elem.clone(), dtor),
                CppType::Class(format!("std::unique_ptr<{}>", elem.display())),
            )
        } else {
            (
                StlCallOp::SharedMake(elem.clone(), dtor),
                CppType::Class(format!("std::shared_ptr<{}>", elem.display())),
            )
        };
        if let CppType::Class(cn) = &ret_ty {
            let kind = if name == "make_unique" {
                StlKind::UniquePtr(elem.clone())
            } else {
                StlKind::SharedPtr(elem.clone())
            };
            self.s.ensure_stl_class(cn, kind);
        }
        CheckedExpr {
            kind: CheckedExprKind::StlOp { op, args },
            ty: ret_ty,
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }
}

impl<'s, 'a> Ck<'s, 'a> {
    /// Category-aware overload ranking (ISO [over.ics.rank]):
    /// rvalue refs win for rvalues, lvalue refs win for lvalues.
    pub(crate) fn conv_rank_cat(
        &mut self,
        from: &CppType,
        to: &CppType,
        cat: ValueCat,
    ) -> Option<u8> {
        let is_rref = matches!(to, CppType::RValueRef { .. });
        let is_lref = matches!(to, CppType::LValueRef { .. });
        match cat {
            ValueCat::LValue => {
                if is_rref {
                    return None;
                }
            }
            ValueCat::XValue | ValueCat::PRValue => {
                let from_b = from.strip_ref();
                let to_b = to.strip_ref();
                if from_b == to_b {
                    // Exact-class binding: prefer move for rvalues.
                    if is_rref {
                        return Some(0);
                    }
                    if is_lref {
                        return Some(1);
                    }
                }
            }
        }
        // Derived class -> base class (pointer or reference)
        let from_b = from.strip_ref();
        let to_b = to.strip_ref();
        if let (CppType::Class(fc), CppType::Class(tc)) = (from_b, to_b) {
            if fc != tc && self.s.is_derived_from(fc, tc) {
                return Some(2);
            }
        }
        conversion_rank_raw(from, to)
    }
}
