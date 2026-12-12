use super::*;

// ============================================================================
// Calls, overload resolution, member access, indexing, casts
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn instantiate_func_template(
        &mut self,
        name: &str,
        defs: &[super::super::sema::FuncTemplateDef],
        args: Vec<CheckedExpr>,
        span: &Span,
        explicit_args: &[TemplateArgVal],
    ) -> CheckedExpr {
        // Deduce template arguments from call arguments
        for def in defs {
            let decl = &def.decl;
            let tparams = &decl.template_params;
            let mut subst: BTreeMap<String, TemplateArgVal> = BTreeMap::new();
            // A trailing parameter whose type is a bare template type
            // parameter is the function parameter pack ([dcl.fct]); it
            // absorbs any number of extra arguments.
            let pack_like = decl
                .params
                .last()
                .map(|p| match &p.ty.kind {
                    // `Ts&&...` parses as RValueRef(Named(Ts)); unwrap one
                    // reference layer before the bare-parameter test.
                    crate::ast::TypeExprKind::RValueRef(inner)
                    | crate::ast::TypeExprKind::LValueRef(inner) => match &inner.kind {
                        crate::ast::TypeExprKind::Named(qn)
                            if qn.segments.len() == 1
                                && qn.segments[0].template_args.is_empty() =>
                        {
                            tparams.iter().any(|t| {
                                matches!(
                                    t,
                                    crate::ast::TemplateParam::Type { name, .. }
                                        if *name == qn.segments[0].name
                                )
                            })
                        }
                        _ => false,
                    },
                    _ => false,
                })
                .unwrap_or(false);
            let min_args = decl.params.iter().filter(|p| p.default.is_none()).count();
            let mut ok = args.len() >= min_args && (args.len() <= decl.params.len() || pack_like);
            if !ok {
                continue;
            }
            for (i, p) in decl.params.iter().enumerate() {
                let Some(a) = args.get(i) else { break };
                collect_deduction(&p.ty, &a.ty, &mut subst);
            }
            // Fill template params: explicit args first, then defaults.
            for (pi, tp) in tparams.iter().enumerate() {
                let pname = match tp {
                    super::super::ast::TemplateParam::Type { name, .. }
                    | super::super::ast::TemplateParam::NonType { name, .. } => name,
                };
                if subst.contains_key(pname) {
                    continue;
                }
                if let Some(v) = explicit_args.get(pi) {
                    subst.insert(pname.clone(), v.clone());
                    continue;
                }
                match tp {
                    super::super::ast::TemplateParam::Type {
                        default: Some(d), ..
                    } => {
                        let t = self.s.resolve_type(d);
                        subst.insert(pname.clone(), TemplateArgVal::Type(t));
                    }
                    super::super::ast::TemplateParam::NonType {
                        default: Some(d), ..
                    } => {
                        if let Some(v) = self.s.eval_const_expr(d).and_then(|c| c.as_i64()) {
                            subst.insert(pname.clone(), TemplateArgVal::Int(v));
                        } else {
                            ok = false;
                        }
                    }
                    _ => {
                        ok = false;
                    }
                }
            }
            if !ok {
                continue;
            }
            // Canonical instantiated key
            let key_args: Vec<String> = tparams
                .iter()
                .map(|tp| {
                    let pname = match tp {
                        super::super::ast::TemplateParam::Type { name, .. }
                        | super::super::ast::TemplateParam::NonType { name, .. } => name,
                    };
                    subst
                        .get(pname)
                        .map(|v| v.display())
                        .unwrap_or_else(|| "?".to_owned())
                })
                .collect();
            let key = format!("{name}<{}>", key_args.join(", "));
            let existing = self.s.instantiated_fn_templates.get(&key).cloned();
            if let Some(mangled) = existing {
                // Cache hit: signature types still carry template-param names (e.g. a
                // trailing `-> T`), so resolve them under this instantiation's subst
                // before the final substitute_tparam pass (double substitution no-ops).
                let prev_cache = std::mem::replace(&mut self.s.current_tsubst, subst.clone());
                let params: Vec<CppType> = decl
                    .params
                    .iter()
                    .map(|p| substitute_tparam(&self.s.resolve_type(&p.ty), &subst))
                    .collect();
                let conv: Vec<CheckedExpr> = args
                    .into_iter()
                    .enumerate()
                    .map(|(i, a)| self.convert(a, &params[i], span))
                    .collect();
                let ret = decl
                    .return_type
                    .as_ref()
                    .map(|t| substitute_tparam(&self.s.resolve_type(t), &subst))
                    .unwrap_or(CppType::Void);
                self.s.current_tsubst = prev_cache;
                return CheckedExpr {
                    kind: CheckedExprKind::CallDirect {
                        mangled: mangled.clone(),
                        args: conv,
                    },
                    ty: ret,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            // Register a new instantiation
            let prev = std::mem::replace(&mut self.s.current_tsubst, subst.clone());
            let mut params: Vec<CppType> = decl
                .params
                .iter()
                .map(|p| self.s.resolve_type(&p.ty))
                .collect();
            // Pad the trailing pack to the argument count; each absorbed
            // argument uses its own type (independent-type approximation of
            // the pack expansion).
            if pack_like {
                for a in args.iter().skip(params.len()) {
                    params.push(a.ty.strip_ref().clone());
                }
            }
            let ret = decl
                .return_type
                .as_ref()
                .map(|t| self.s.resolve_type(t))
                .unwrap_or(CppType::Void);
            // Idempotent qualification ([basic.namespace.scope]): a name that
            // already carries the declaring namespace prefix must not double.
            let qname = if def.namespace.is_empty() {
                name.to_owned()
            } else {
                let ns = def.namespace.join("::");
                if name == ns || name.starts_with(&format!("{ns}::")) {
                    name.to_owned()
                } else {
                    format!("{ns}::{name}")
                }
            };
            let mangled = super::super::types::mangle_function(
                &format!("{qname}<{}>", key_args.join(", ")),
                &params,
                false,
                false,
                false,
                self.s.file,
            );
            self.s
                .instantiated_fn_templates
                .insert(key.clone(), mangled.clone());
            self.s.free_funcs.entry(qname.clone()).or_default().push(
                super::super::sema::FreeFuncInfo {
                    qualified_name: qname.clone(),
                    simple_name: name.to_owned(),
                    namespace: def.namespace.clone(),
                    op_kind: None,
                    params: params.clone(),
                    param_names: decl.params.iter().map(|p| p.name.clone()).collect(),
                    param_maybe_unused: decl.params.iter().map(|p| p.is_maybe_unused).collect(),
                    param_spans: decl.params.iter().map(|p| p.span.clone()).collect(),
                    min_args: decl.params.iter().filter(|p| p.default.is_none()).count(),
                    default_args: decl.params.iter().map(|p| p.default.clone()).collect(),
                    ret_type: ret.clone(),
                    mangled: mangled.clone(),
                    display_sig: format!(
                        "{key}({})",
                        params
                            .iter()
                            .map(CppType::display)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    is_defined: true,
                    is_inline: true,
                    is_static: false,
                    is_constexpr: decl.is_constexpr,
                    is_deleted: false,
                    is_extern_c: false,
                    is_public: false,
                    body_ast: Some(decl.clone()),
                    span: decl.span.clone(),
                },
            );
            let idx = self.s.free_funcs[&qname].len() - 1;
            self.s
                .pending_free_bodies
                .push((qname, idx, def.namespace.clone(), subst.clone()));
            self.s.current_tsubst = prev;
            let conv: Vec<CheckedExpr> = args
                .into_iter()
                .enumerate()
                .map(|(i, a)| self.convert(a, &params[i], span))
                .collect();
            return CheckedExpr {
                kind: CheckedExprKind::CallDirect {
                    mangled,
                    args: conv,
                },
                ty: ret,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        let args_disp = args
            .iter()
            .map(|a| a.ty.display())
            .collect::<Vec<_>>()
            .join(", ");
        self.err(
            "E-CPP-TEMPLATE-INST",
            span,
            format!("no matching function template '{name}' for arguments ({args_disp})"),
            "check the template parameter constraints and argument types",
        );
        self.error_expr(span)
    }

    pub(crate) fn method_call(
        &mut self,
        base: &Expr,
        name: &str,
        template_args: &[TemplateArg],
        args: &[Expr],
        span: &Span,
    ) -> CheckedExpr {
        // Determine base expression; member() handles both . and ->
        let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
        self.member_full(base, name, template_args, Some(checked), span)
    }

    pub(crate) fn member(
        &mut self,
        base: &Expr,
        is_arrow: bool,
        name: &str,
        member_span: &Span,
        span: &Span,
        _unused: bool,
    ) -> CheckedExpr {
        let _ = is_arrow;
        let _ = member_span;
        self.member_full(base, name, &[], None, span)
    }

    pub(crate) fn member_full(
        &mut self,
        base: &Expr,
        name: &str,
        _template_args: &[TemplateArg],
        args: Option<Vec<CheckedExpr>>,
        span: &Span,
    ) -> CheckedExpr {
        let b = self.expr(base);
        self.member_on(b, name, args, span)
    }
}
