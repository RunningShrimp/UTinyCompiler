use super::*;

// ============================================================================
// Identifier resolution
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn ident(&mut self, qn: &QualifiedName, span: &Span) -> CheckedExpr {
        // Single unqualified name: locals, params, captures
        if !qn.global && qn.segments.len() == 1 && qn.segments[0].template_args.is_empty() {
            let name = &qn.segments[0].name;
            // Well-known std stream objects
            match name.as_str() {
                "cout" | "std::cout" => {
                    return CheckedExpr {
                        kind: CheckedExprKind::OStreamRef { is_err: false },
                        ty: CppType::Class("std::ostream".to_owned()),
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    };
                }
                "cerr" | "std::cerr" => {
                    return CheckedExpr {
                        kind: CheckedExprKind::OStreamRef { is_err: true },
                        ty: CppType::Class("std::ostream".to_owned()),
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    };
                }
                "endl" => {
                    return CheckedExpr {
                        kind: CheckedExprKind::Endl,
                        ty: CppType::Class("std::ostream".to_owned()),
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
                _ => {}
            }
            if let Some(a) = self.lookup_alias(name).cloned() {
                let it = CheckedExpr {
                    kind: CheckedExprKind::Var(a.container.clone()),
                    ty: a.iter_ty.clone(),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
                return CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::IterDeref(a.elem_ty.clone()),
                        args: vec![it],
                    },
                    ty: a.elem_ty.clone(),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
            if let Some(v) = self.lookup(name) {
                let ty = v.ty.clone();
                let init = v.init;
                let moved = v.moved;
                let known_null = v.known_null;
                let is_param = v.is_param;
                let vspan = v.span.clone();
                if !init {
                    self.err_rel(
                        "E-CPP-UNINIT-MEMBER",
                        span,
                        format!("local variable '{name}' is used before it is initialized"),
                        "initialize the variable at declaration",
                        vec![utiny_core::diagnostic::RelatedSpan::new(
                            self.s.file.to_owned(),
                            vspan.start,
                            vspan.end,
                            "declared here without initializer".to_owned(),
                        )],
                    );
                }
                if moved {
                    let _ = is_param;
                    self.warn(
                        "W-CPP-USE-AFTER-MOVE",
                        span,
                        format!("local variable '{name}' is used after being moved from"),
                        "reassign the variable before reading it again",
                    );
                }
                let _ = known_null;
                if let Some(v) = self.lookup_mut(name) {
                    v.ever_read = true;
                }
                return CheckedExpr {
                    kind: CheckedExprKind::Var(name.clone()),
                    ty,
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
            // `this` member implicit access
            if let Some(cc) = &self.this_class.clone() {
                if let Some((owner, fi, path)) = self.s.find_field_in_class(cc, name) {
                    let fty = fi.ty.clone();
                    let fidx = fi.field_idx;
                    let faccess = fi.access;
                    let fspan = fi.span;
                    let owner_c = owner.clone();
                    self.s
                        .check_member_access(&owner, faccess, name, span.clone(), fspan);
                    let base_path: Vec<usize> = path.clone();
                    return CheckedExpr {
                        kind: CheckedExprKind::FieldAccess {
                            base: Box::new(CheckedExpr {
                                kind: CheckedExprKind::This,
                                ty: CppType::Class(cc.clone()),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            }),
                            is_arrow: true,
                            owner_class: owner_c,
                            field_idx: fidx,
                            base_path,
                        },
                        ty: fty,
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    };
                }
            }
            // Non-type template parameters (e.g., `size_t N` in a template body)
            if let Some(TemplateArgVal::Int(v)) = self.tsubst.get(name) {
                let vv = *v;
                let ty = self
                    .tsubst_types
                    .get(name)
                    .cloned()
                    .unwrap_or(CppType::LongLong);
                return CheckedExpr {
                    kind: CheckedExprKind::StaticConst(vv),
                    ty,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            // Global variables
            if let Some(gv) = self.s.global_vars.get(name).cloned() {
                return CheckedExpr {
                    kind: CheckedExprKind::Var(gv.qualified_name.clone()),
                    ty: gv.ty.clone(),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
            // Enum constants (unscoped or scoped via Class::)
            if let Some((en, val)) = self.s.enum_consts.get(name).cloned() {
                return CheckedExpr {
                    kind: CheckedExprKind::StaticConst(val),
                    ty: CppType::Enum(en),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            // Static class constants
            let sc = self
                .s
                .static_class_consts
                .iter()
                .find(|((_, m), _)| m == name)
                .map(|((c, _), v)| (c.clone(), v.clone()));
            if let Some((_c, v)) = sc {
                let ival = v.as_i64().unwrap_or(0);
                return CheckedExpr {
                    kind: CheckedExprKind::StaticConst(ival),
                    ty: CppType::Int,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            // Function name as value (for direct call handling in `call`)
            if self.s.free_funcs.contains_key(name)
                || self.s.func_templates.contains_key(name)
                || self
                    .s
                    .using_decls
                    .get(name)
                    .is_some_and(|q| self.s.free_funcs.contains_key(q.as_str()))
            {
                return CheckedExpr {
                    kind: CheckedExprKind::FuncRef(name.clone()),
                    ty: CppType::Error,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            // Qualified std:: names without std:: prefix under `using namespace std`
            for cand in self.s.candidate_qualified_names(qn) {
                if let Some(f) = self.std_free_function(&cand, span) {
                    return f;
                }
                if self.s.free_funcs.contains_key(cand.as_str()) {
                    return CheckedExpr {
                        kind: CheckedExprKind::FuncRef(cand),
                        ty: CppType::Error,
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
            }
            // Class name in construct/call position
            if self.s.classes.contains_key(name.as_str()) {
                return CheckedExpr {
                    kind: CheckedExprKind::FuncRef(name.clone()),
                    ty: CppType::Error,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            for cand in self.s.candidate_qualified_names(qn) {
                if self.s.classes.contains_key(cand.as_str()) {
                    return CheckedExpr {
                        kind: CheckedExprKind::FuncRef(cand),
                        ty: CppType::Error,
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
            }
            if let Some(f) = self.std_free_function(name, span) {
                return f;
            }
            // Typo suggestion (Levenshtein <= 2)
            let mut candidates: Vec<String> = Vec::new();
            for scope in &self.scopes {
                candidates.extend(scope.keys().cloned());
            }
            candidates.extend(self.s.free_funcs.keys().cloned());
            candidates.extend(self.s.global_vars.keys().cloned());
            let best = candidates
                .iter()
                .filter(|c| levenshtein(c, name) <= 2 && c.as_str() != name)
                .min_by_key(|c| levenshtein(c, name))
                .cloned();
            let (msg, help) = match best {
                Some(b) => (
                    format!("use of undeclared identifier '{name}'; did you mean '{b}'?"),
                    format!("change '{name}' to '{b}'"),
                ),
                None => (
                    format!("use of undeclared identifier '{name}'"),
                    "declare the identifier before use or check for typos".to_owned(),
                ),
            };
            self.err("E-CPP-BIND", span, msg, help);
            return self.error_expr(span);
        }
        // Qualified name: Namespace::member, Class::static, Enum::variant
        let full = qn
            .segments
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join("::");
        // Template-id qualified name e.g. `Recur<100>::value`: instantiate the
        // owner class template, then resolve the static member.
        if qn.segments.len() >= 2 && qn.segments.iter().any(|s| !s.template_args.is_empty()) {
            let member_name = qn.segments.last().expect("segments").name.clone();
            let owner_qn = QualifiedName {
                global: qn.global,
                segments: qn.segments[..qn.segments.len() - 1].to_vec(),
                span: qn.span.clone(),
            };
            let owner_ty = self.s.resolve_named_type(&owner_qn);
            if let CppType::Class(cname) = owner_ty {
                if let Some(cv) = self
                    .s
                    .static_class_consts
                    .get(&(cname.clone(), member_name.clone()))
                    .cloned()
                {
                    let ival = cv.as_i64().unwrap_or(0);
                    return CheckedExpr {
                        kind: CheckedExprKind::StaticConst(ival),
                        ty: CppType::Int,
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
            }
            self.err(
                "E-CPP-BIND",
                span,
                format!("use of undeclared qualified name '{full}'"),
                "check namespace qualification and template arguments",
            );
            return self.error_expr(span);
        }
        // std::cout etc.
        match full.as_str() {
            "std::cout" => {
                return CheckedExpr {
                    kind: CheckedExprKind::OStreamRef { is_err: false },
                    ty: CppType::Class("std::ostream".to_owned()),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
            "std::cerr" => {
                return CheckedExpr {
                    kind: CheckedExprKind::OStreamRef { is_err: true },
                    ty: CppType::Class("std::ostream".to_owned()),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
            "std::endl" => {
                return CheckedExpr {
                    kind: CheckedExprKind::Endl,
                    ty: CppType::Class("std::ostream".to_owned()),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            "std::nullopt" => {
                return CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::OptNone(CppType::Error),
                        args: vec![],
                    },
                    ty: CppType::Class("std::nullopt_t".to_owned()),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            _ => {}
        }
        // Scoped enum constant  e.g. Color::Blue
        let (parent, last) = full
            .rsplit_once("::")
            .map(|(p, l)| (p.to_owned(), l.to_owned()))
            .unwrap_or((String::new(), full.clone()));
        // Enum lookup, honoring using-namespaces (e.g. `Color::Blue` after `using namespace outer::inner`)
        let parent_qn = QualifiedName {
            global: qn.global,
            segments: qn.segments[..qn.segments.len().saturating_sub(1)].to_vec(),
            span: qn.span.clone(),
        };
        let mut enum_parents = vec![parent.clone()];
        enum_parents.extend(self.s.candidate_qualified_names(&parent_qn));
        for ep in &enum_parents {
            if let Some(ei) = self.s.enums.get(ep).cloned() {
                if let Some(v) = ei.variants.get(&last) {
                    return CheckedExpr {
                        kind: CheckedExprKind::StaticConst(*v),
                        ty: CppType::Enum(ep.clone()),
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
            }
        }
        if let Some((en, val)) = self.s.enum_consts.get(&full).cloned() {
            return CheckedExpr {
                kind: CheckedExprKind::StaticConst(val),
                ty: CppType::Enum(en),
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // Static class constants e.g. std::string::npos
        if let Some(v) = self
            .s
            .static_class_consts
            .get(&(parent.clone(), last.clone()))
            .cloned()
        {
            let ty = if matches!(v, ConstVal::UInt(_)) {
                CppType::ULong
            } else {
                CppType::Int
            };
            let ival = v.as_i64().unwrap_or(0);
            return CheckedExpr {
                kind: CheckedExprKind::StaticConst(ival),
                ty,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // Class name in construct/call position (e.g., std::runtime_error("x"))
        if self.s.classes.contains_key(&full) {
            return CheckedExpr {
                kind: CheckedExprKind::FuncRef(full.clone()),
                ty: CppType::Error,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // std:: free functions (move, make_pair, make_unique, make_shared, sort...)
        if let Some(f) = self.std_free_function(&full, span) {
            return f;
        }
        // Function name (possibly namespace-qualified)
        for cand in self.s.candidate_qualified_names(qn) {
            if self.s.free_funcs.contains_key(cand.as_str())
                || self.s.func_templates.contains_key(cand.as_str())
            {
                return CheckedExpr {
                    kind: CheckedExprKind::FuncRef(cand),
                    ty: CppType::Error,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
        }
        if self.s.free_funcs.contains_key(&full) || self.s.func_templates.contains_key(&full) {
            return CheckedExpr {
                kind: CheckedExprKind::FuncRef(full),
                ty: CppType::Error,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        self.err(
            "E-CPP-BIND",
            span,
            format!("use of undeclared qualified name '{full}'"),
            "check namespace qualification and #include directives",
        );
        self.error_expr(span)
    }
}
