use super::*;

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn ident_unqualified(
        &mut self,
        name: &str,
        qn: &QualifiedName,
        span: &Span,
    ) -> CheckedExpr {
        // Well-known std stream objects
        match name {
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
                kind: CheckedExprKind::Var(name.to_owned()),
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
                    // Reference members read transparently: the *value* of
                    // `r` is the value of its bound object (C++ [expr.ref]),
                    // same as explicit `obj.r` in field_of.rs. Lowering
                    // materializes the deref (lower_field_access ref tails).
                    ty: fty.strip_ref().clone(),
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
                kind: CheckedExprKind::FuncRef(name.to_owned()),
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
        // Class name in construct/call position
        if self.s.classes.contains_key(name) {
            return CheckedExpr {
                kind: CheckedExprKind::FuncRef(name.to_owned()),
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
        self.error_expr(span)
    }
}
