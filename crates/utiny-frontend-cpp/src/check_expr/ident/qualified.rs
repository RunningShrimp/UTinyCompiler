use super::*;

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn ident_qualified(&mut self, qn: &QualifiedName, span: &Span) -> CheckedExpr {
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
        // Static class constants e.g. std::string::npos. The parent may be
        // a type alias (`using T1 = std::integral_constant<bool, true>`), so
        // resolve it to the underlying class name first ([basic.lookup.qual]).
        let mut const_parent = parent.clone();
        if !self
            .s
            .static_class_consts
            .contains_key(&(const_parent.clone(), last.clone()))
        {
            if let Some(CppType::Class(cls)) = self.s.type_aliases.get(&const_parent) {
                const_parent = cls.clone();
            }
        }
        if let Some(v) = self
            .s
            .static_class_consts
            .get(&(const_parent.clone(), last.clone()))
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
