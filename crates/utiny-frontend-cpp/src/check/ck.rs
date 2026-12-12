use super::*;

impl<'s, 'a> Ck<'s, 'a> {
    /// Processes constructor member-initializer lists and default field inits.
    pub(crate) fn ctor_inits(
        &mut self,
        cname: &str,
        decl: &FuncDecl,
    ) -> (BaseInitPlan, FieldInitPlan) {
        let mut base_inits = Vec::new();
        let mut field_inits = Vec::new();
        let Some(ci) = self.s.classes.get(cname).cloned() else {
            return (base_inits, field_inits);
        };
        let mut mentioned: BTreeSet<String> = BTreeSet::new();
        for mi in &decl.ctor_inits {
            mentioned.insert(mi.name.clone());
            // Base class initializer? Compare by simple name (ignoring
            // namespace qualification and template arguments).
            fn simple(n: &str) -> &str {
                // Strip template arguments first (they may contain `::`,
                // e.g. `ValueBase<2, std::string>`), then namespaces.
                let no_tmpl = n.split('<').next().unwrap_or(n);
                no_tmpl.rsplit("::").next().unwrap_or(no_tmpl)
            }
            if let Some(base) = ci
                .bases
                .iter()
                .find(|b| b.base_class == mi.name || simple(&b.base_class) == simple(&mi.name))
            {
                let mut args = Vec::new();
                for a in &mi.args {
                    args.push(self.expr(a));
                }
                let bname = base.base_class.clone();
                let ctor = self.resolve_ctor(&bname, &mut args, &mi.span);
                base_inits.push((bname, ctor, args));
                continue;
            }
            // Field initializer.
            let Some((owner, fi, path)) = self.s.find_field_in_class(cname, &mi.name) else {
                self.err(
                    "E-CPP-BIND",
                    &mi.span,
                    format!("'{}' is not a member of '{cname}'", mi.name),
                    "member initializer must name a direct field or base class",
                );
                continue;
            };
            let _ = owner;
            let field_ty = fi.ty.clone();
            let fidx = fi.field_idx;
            let _ = path;
            let mut args = Vec::new();
            for a in &mi.args {
                args.push(self.expr(a));
            }
            let init_expr = if args.len() == 1 {
                self.convert(args.remove(0), &field_ty, &mi.span)
            } else {
                self.construct_value(&field_ty, args, &mi.span)
            };
            field_inits.push((fidx, field_ty, init_expr));
        }
        // Default initializers for unmentioned fields with source defaults.
        for f in &ci.fields {
            if mentioned.contains(&f.name) || f.is_static {
                continue;
            }
            if let Some(dflt) = &f.default_init {
                field_inits.push((f.field_idx, f.ty.clone(), dflt.clone()));
            } else if f.has_default_init {
                field_inits.push((f.field_idx, f.ty.clone(), self.zero_value(&f.ty, &f.span)));
            }
        }
        (base_inits, field_inits)
    }

    pub(crate) fn dtor_chains(&mut self, cname: &str) -> (DtorFieldPlan, DtorBasePlan) {
        let mut fields = Vec::new();
        let mut bases = Vec::new();
        if let Some(ci) = self.s.classes.get(cname).cloned() {
            for f in ci.fields.iter().rev() {
                if let Some(dm) = self.s.dtor_for_type(&f.ty) {
                    fields.push((f.field_idx, f.ty.clone(), dm));
                }
            }
            for b in ci.bases.iter().rev() {
                if let Some(dm) = self
                    .s
                    .classes
                    .get(&b.base_class)
                    .and_then(|bc| bc.dtor_mangled.clone())
                {
                    bases.push((b.field_idx, b.base_class.clone(), dm));
                }
            }
        }
        (fields, bases)
    }

    pub(crate) fn zero_value(&self, ty: &CppType, span: &Span) -> CheckedExpr {
        let kind = match ty {
            CppType::Bool => CheckedExprKind::BoolLit(false),
            CppType::Float | CppType::Double => CheckedExprKind::FloatLit(0.0),
            CppType::NullptrT => CheckedExprKind::Nullptr,
            CppType::Pointer { .. } => CheckedExprKind::Nullptr,
            _ if ty.is_int() || matches!(ty, CppType::Enum(_)) => CheckedExprKind::IntLit(0),
            _ => CheckedExprKind::IntLit(0),
        };
        CheckedExpr {
            kind,
            ty: ty.clone(),
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }
}

// ============================================================================
// Template parameter substitution
// ============================================================================

pub(crate) fn substitute_tparam(
    ty: &CppType,
    tsubst: &BTreeMap<String, TemplateArgVal>,
) -> CppType {
    match ty {
        CppType::Class(n) | CppType::Enum(n) => {
            if let Some(TemplateArgVal::Type(t)) = tsubst.get(n) {
                return t.clone();
            }
            // Dependent member spelling like "C::char_type": substitute the leading
            // segment so `typename C::char_type` under C->Ctx becomes Ctx::char_type.
            let first = n.split("::").next().unwrap_or_default();
            if !first.is_empty() && n.len() > first.len() {
                if let Some(TemplateArgVal::Type(CppType::Class(sub_name))) = tsubst.get(first) {
                    let rebuilt = format!("{sub_name}{}", &n[first.len()..]);
                    return CppType::Class(rebuilt);
                }
            }
            ty.clone()
        }
        CppType::Pointer { pointee, is_const } => CppType::Pointer {
            pointee: Box::new(substitute_tparam(pointee, tsubst)),
            is_const: *is_const,
        },
        CppType::LValueRef { inner, is_const } => CppType::LValueRef {
            inner: Box::new(substitute_tparam(inner, tsubst)),
            is_const: *is_const,
        },
        CppType::RValueRef { inner, is_const } => CppType::RValueRef {
            inner: Box::new(substitute_tparam(inner, tsubst)),
            is_const: *is_const,
        },
        CppType::Array { elem, len } => CppType::Array {
            elem: Box::new(substitute_tparam(elem, tsubst)),
            len: *len,
        },
        CppType::FuncPtr { params, ret } => CppType::FuncPtr {
            params: params
                .iter()
                .map(|t| substitute_tparam(t, tsubst))
                .collect(),
            ret: Box::new(substitute_tparam(ret, tsubst)),
        },
        _ => ty.clone(),
    }
}

// ============================================================================
// Statements
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn stmts_scoped(&mut self, stmts: &[Stmt], span: &Span) -> CheckedStmt {
        self.push_scope();
        let mut out = Vec::new();
        for s in stmts {
            let st = self.stmt(s);
            // Structured bindings declare names in the ENCLOSING scope (C++ [dcl.struct.bind]):
            // flatten the wrapper block so the bindings persist past it.
            if matches!(s, Stmt::StructuredBinding { .. }) {
                if let CheckedStmt::Block(inner, _) = st {
                    out.extend(inner);
                    continue;
                }
            }
            // Multi-declarator declarations (`int a = 1, b = 2;`) declare ALL variables
            // in the CURRENT scope — they must NOT be wrapped in a scope-creating block.
            // Flatten the declaration-group block so every declarator registers in scope.
            if matches!(s, Stmt::VarDecl(..)) {
                if let CheckedStmt::Block(inner, _) = st {
                    out.extend(inner);
                    continue;
                }
            }
            out.push(st);
        }
        self.pop_scope();
        CheckedStmt::Block(out, span.clone())
    }
}
