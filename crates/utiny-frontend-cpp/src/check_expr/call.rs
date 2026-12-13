use super::*;

// ============================================================================
// Calls, overload resolution, member access, indexing, casts
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn call(&mut self, callee: &Expr, args: &[Expr], span: &Span) -> CheckedExpr {
        // std::make_unique<T>(args) / std::make_shared<T>(args) via qualified-id
        if let ExprKind::Ident(qn) = &callee.kind {
            if let Some(last) = qn.segments.last() {
                let is_make = last.name == "make_unique" || last.name == "make_shared";
                let is_std =
                    qn.segments.len() >= 2 && qn.segments[qn.segments.len() - 2].name == "std";
                if is_make && is_std && !last.template_args.is_empty() {
                    let elem = match &last.template_args[0] {
                        TemplateArg::Type(te) => self.s.resolve_type(te),
                        TemplateArg::Expr(_) => CppType::Error,
                    };
                    let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
                    return self.make_smart_ptr(&last.name.clone(), elem, checked, span);
                }
                // Explicit template args on a plain call: `branch_eval<4>(args)`
                if !last.template_args.is_empty() {
                    let name = qn
                        .segments
                        .iter()
                        .map(|s| s.name.clone())
                        .collect::<Vec<_>>()
                        .join("::");
                    if let Some(defs) = self.s.func_templates.get(&name).cloned() {
                        let explicit: Vec<TemplateArgVal> = last
                            .template_args
                            .iter()
                            .map(|a| match a {
                                TemplateArg::Type(te) => {
                                    TemplateArgVal::Type(self.s.resolve_type(te))
                                }
                                TemplateArg::Expr(e) => self
                                    .s
                                    .eval_const_expr(e)
                                    .and_then(|c| c.as_i64())
                                    .map(TemplateArgVal::Int)
                                    .unwrap_or(TemplateArgVal::Int(0)),
                            })
                            .collect();
                        let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
                        return self
                            .instantiate_func_template(&name, &defs, checked, span, &explicit);
                    }
                }
            }
        }
        // Unqualified member function call inside a member function: `tag()`
        // means `this->tag()`. Only when no local/free function claims the name.
        if let ExprKind::Ident(qn) = &callee.kind {
            if !qn.global && qn.segments.len() == 1 && qn.segments[0].template_args.is_empty() {
                let name = &qn.segments[0].name;
                let is_value_or_free = self.lookup(name).is_some()
                    || self.s.free_funcs.contains_key(name.as_str())
                    || self.s.func_templates.contains_key(name.as_str());
                if !is_value_or_free {
                    if let Some(cc) = self.this_class.clone() {
                        if !self.s.find_methods_in_class(&cc, name).is_empty() {
                            let this_e = CheckedExpr {
                                kind: CheckedExprKind::This,
                                ty: CppType::Pointer {
                                    pointee: Box::new(CppType::Class(cc)),
                                    is_const: self.this_const,
                                },
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                            let checked: Vec<CheckedExpr> =
                                args.iter().map(|x| self.expr(x)).collect();
                            return self.member_on(this_e, name, Some(checked), span);
                        }
                    }
                }
            }
        }
        // std::make_unique<T>(args) / std::make_shared<T>(args) — template on callee name
        if let ExprKind::Member {
            base,
            name,
            template_args,
            ..
        } = &callee.kind
        {
            let is_std = matches!(&base.kind, ExprKind::Ident(qn) if qn.last_name() == "std");
            if is_std
                && (name == "make_unique" || name == "make_shared")
                && !template_args.is_empty()
            {
                let elem = match &template_args[0] {
                    TemplateArg::Type(te) => self.s.resolve_type(te),
                    TemplateArg::Expr(_) => CppType::Error,
                };
                let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
                return self.make_smart_ptr(name, elem, checked, span);
            }
            // Method call: base.name(args)
            return self.method_call(base, name, template_args, args, span);
        }
        // C++ [expr.cast] functional cast `T(args)` for type-alias names:
        // the parser cannot distinguish typedef/using names from value
        // names, so `uint32_t(x)` reaches here as a call to an identifier
        // that resolves to no value. When the name IS a known alias and
        // no value shadows it, rewrite to direct-initialization of a
        // prvalue of the aliased type ([dcl.init]).
        if let ExprKind::Ident(qn) = &callee.kind {
            let name = qn.last_name().to_owned();
            if self.lookup(&name).is_none() && self.s.type_aliases.contains_key(&name) {
                let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
                if checked.len() == 1 {
                    let target = self.s.type_aliases[&name].clone();
                    let mut arg = checked.into_iter().next().expect("single arg");
                    arg = self.convert(arg, &target, span);
                    arg.cat = ValueCat::PRValue;
                    return arg;
                }
                self.err(
                    "E-CPP-BIND",
                    span,
                    format!("functional cast to '{name}' expects exactly one argument"),
                    "scalar functional casts take a single initializer value",
                );
                return self.error_expr(span);
            }
        }
        let ce = self.expr(callee);
        let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
        match &ce.kind {
            CheckedExprKind::FuncRef(name) => {
                // std:: free functions
                if let Some(f) = self.call_std(name, checked.clone(), span) {
                    return f;
                }
                self.call_named(name, checked, span)
            }
            _ => {
                // Lambda / function pointer call
                let ce_ty = ce.ty.clone();
                match &ce_ty {
                    CppType::Closure { id, params, ret } => {
                        // Generic lambda: monomorphize with the concrete argument
                        // types and call the fresh instantiation instead.
                        let gid = match &ce.kind {
                            CheckedExprKind::MakeLambda { lambda_id, .. } => Some(*lambda_id),
                            CheckedExprKind::Var(n) => self.generic_lambda_vars.get(n).copied(),
                            _ => None,
                        };
                        if let Some(gid) = gid {
                            if self.s.generic_lambdas.contains_key(&gid) {
                                let arg_tys: Vec<CppType> =
                                    checked.iter().map(|a| a.ty.clone()).collect();
                                let new_id = self.instantiate_generic_lambda(gid, &arg_tys, span);
                                let inst = self
                                    .lambdas
                                    .iter()
                                    .find(|l| l.id == new_id)
                                    .cloned()
                                    .expect("instantiated lambda");
                                let caps = inst.captures.clone();
                                let ptys: Vec<CppType> =
                                    inst.params.iter().map(|p| p.ty.clone()).collect();
                                let rt = inst.ret_type.clone();
                                let conv: Vec<CheckedExpr> = checked
                                    .into_iter()
                                    .zip(ptys.iter())
                                    .map(|(a, p)| self.convert(a, p, span))
                                    .collect();
                                let callee = CheckedExpr {
                                    kind: CheckedExprKind::MakeLambda {
                                        lambda_id: new_id,
                                        captures: caps,
                                    },
                                    ty: CppType::Closure {
                                        id: new_id,
                                        params: ptys,
                                        ret: Box::new(rt.clone()),
                                    },
                                    cat: ValueCat::PRValue,
                                    span: span.clone(),
                                };
                                return CheckedExpr {
                                    kind: CheckedExprKind::CallIndirect {
                                        callee: Box::new(callee),
                                        args: conv,
                                    },
                                    ty: rt,
                                    cat: ValueCat::PRValue,
                                    span: span.clone(),
                                };
                            }
                        }
                        let _ = id;
                        let conv: Vec<CheckedExpr> = checked
                            .into_iter()
                            .zip(params.iter())
                            .map(|(a, p)| self.convert(a, p, span))
                            .collect();
                        CheckedExpr {
                            kind: CheckedExprKind::CallIndirect {
                                callee: Box::new(ce),
                                args: conv,
                            },
                            ty: (**ret).clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        }
                    }
                    CppType::FuncPtr { params, ret } => {
                        let conv: Vec<CheckedExpr> = checked
                            .into_iter()
                            .zip(params.iter())
                            .map(|(a, p)| self.convert(a, p, span))
                            .collect();
                        CheckedExpr {
                            kind: CheckedExprKind::CallIndirect {
                                callee: Box::new(ce),
                                args: conv,
                            },
                            ty: (**ret).clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        }
                    }
                    CppType::Class(_) => {
                        // operator()
                        let disp = ce.ty.display();
                        match self.try_operator_call(ce, checked, span) {
                            Some(c) => c,
                            None => {
                                self.err(
                                    "E-CPP-BIND",
                                    span,
                                    format!("type '{}' is not callable", disp),
                                    "only functions, lambdas, and classes with operator() can be called",
                                );
                                self.error_expr(span)
                            }
                        }
                    }
                    _ => {
                        self.err(
                            "E-CPP-BIND",
                            span,
                            format!("type '{}' is not callable", ce.ty.display()),
                            "only functions, lambdas, and classes with operator() can be called",
                        );
                        self.error_expr(span)
                    }
                }
            }
        }
    }

    pub(crate) fn call_named(
        &mut self,
        name: &str,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> CheckedExpr {
        // 1. Exact free function overloads
        let overloads = self.s.free_funcs.get(name).cloned().unwrap_or_default();
        if !overloads.is_empty() {
            // With a same-name function template the first resolve is
            // speculative ([temp.deduct]): suppress NoMatch, deduce a fresh
            // instance, re-emit only if the fallback also fails.
            let has_template = self.s.func_templates.contains_key(name);
            if has_template {
                // [over.match.best]: a function-template specialization that
                // is an exact match beats a non-template overload that only
                // converts. Without this ordering the speculative resolve
                // silently picks the converted non-template candidate (probe
                // ov3: f(1) must resolve to template<T> f(T), not f(long)).
                let nt_rank = self.best_overload_rank(&overloads, &args);
                if nt_rank.is_some_and(|rank| rank > 0) {
                    if let Some(defs) = self.s.func_templates.get(name).cloned() {
                        let t =
                            self.instantiate_func_template(name, &defs, args.clone(), span, &[]);
                        if !matches!(t.ty, CppType::Error) {
                            return t;
                        }
                    }
                }
            }
            let r = self.resolve_overload(name, &overloads, args.clone(), span, !has_template);
            if has_template && matches!(r.ty, CppType::Error) {
                return self.deduce_fresh_instance(name, args, span);
            }
            return r;
        }
        // 2. Function templates
        if let Some(defs) = self.s.func_templates.get(name).cloned() {
            return self.instantiate_func_template(name, &defs, args, span, &[]);
        }
        // 3. Constructor call via FuncRef? (Class name used as function)
        if self.s.classes.contains_key(name) {
            return self.construct_value(&CppType::Class(name.to_owned()), args, span);
        }
        self.err(
            "E-CPP-BIND",
            span,
            format!("no function named '{name}' is declared"),
            "declare the function or include its header",
        );
        self.error_expr(span)
    }
}
