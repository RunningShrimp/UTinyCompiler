use super::*;

impl<'a> Sema<'a> {
    pub(super) fn match_type_pattern(
        &mut self,
        param_names: &BTreeSet<&str>,
        pat: &TypeExpr,
        conc: &CppType,
        bindings: &mut BTreeMap<String, TemplateArgVal>,
    ) -> Option<usize> {
        match &pat.kind {
            TypeExprKind::Named(qn)
                if !qn.global
                    && qn.segments.len() == 1
                    && qn.segments[0].template_args.is_empty() =>
            {
                let nm = &qn.segments[0].name;
                if param_names.contains(nm.as_str()) {
                    if let Some(prev) = bindings.get(nm) {
                        return match prev {
                            TemplateArgVal::Type(pt) if pt == conc => Some(2),
                            _ => None,
                        };
                    }
                    bindings.insert(nm.clone(), TemplateArgVal::Type(conc.clone()));
                    return Some(0);
                }
                let resolved = self.resolve_type(pat);
                if &resolved == conc { Some(4) } else { None }
            }
            TypeExprKind::Pointer { pointee } => {
                let CppType::Pointer {
                    pointee: cpointee,
                    is_const,
                } = conc
                else {
                    return None;
                };
                if pointee.is_const && !*is_const {
                    return None;
                }
                let sub = self.match_type_pattern(param_names, pointee, cpointee, bindings)?;
                Some(sub + 3 + usize::from(pointee.is_const))
            }
            TypeExprKind::LValueRef(inner) => {
                let CppType::LValueRef {
                    inner: cinner,
                    is_const,
                } = conc
                else {
                    return None;
                };
                if inner.is_const && !*is_const {
                    return None;
                }
                let sub = self.match_type_pattern(param_names, inner, cinner, bindings)?;
                Some(sub + 3)
            }
            TypeExprKind::RValueRef(inner) => {
                let CppType::RValueRef { inner: cinner, .. } = conc else {
                    return None;
                };
                let sub = self.match_type_pattern(param_names, inner, cinner, bindings)?;
                Some(sub + 3)
            }
            _ => {
                let resolved = self.resolve_type(pat);
                if &resolved == conc { Some(4) } else { None }
            }
        }
    }

    pub(super) fn try_instantiate_stl_template(
        &mut self,
        base_name: &str,
        args: &[TemplateArgVal],
        _call_span: &Span,
    ) -> Option<CppType> {
        match base_name {
            "std::vector" => {
                let elem = match args.first() {
                    Some(TemplateArgVal::Type(t)) => t.clone(),
                    _ => return None,
                };
                let cname = format!("std::vector<{}>", elem.display());
                self.ensure_stl_class(&cname, StlKind::Vector(elem.clone()));
                let iname = format!("{cname}::iterator");
                self.ensure_stl_class(&iname, StlKind::VectorIter(elem));
                Some(CppType::Class(cname))
            }
            "std::array" => {
                let elem = match args.first() {
                    Some(TemplateArgVal::Type(t)) => t.clone(),
                    _ => return None,
                };
                let len = match args.get(1) {
                    Some(TemplateArgVal::Int(n)) => (*n).max(0) as u64,
                    _ => 0,
                };
                let cname = format!("std::array<{}, {len}>", elem.display());
                self.ensure_stl_class(&cname, StlKind::Array(elem.clone(), len));
                let iname = format!("{cname}::iterator");
                self.ensure_stl_class(&iname, StlKind::ArrayIter(elem, len));
                Some(CppType::Class(cname))
            }
            "std::map" | "std::unordered_map" => {
                let k = match args.first() {
                    Some(TemplateArgVal::Type(t)) => t.clone(),
                    _ => return None,
                };
                let v = match args.get(1) {
                    Some(TemplateArgVal::Type(t)) => t.clone(),
                    _ => return None,
                };
                let cname = format!("{base_name}<{}, {}>", k.display(), v.display());
                let kind = if base_name == "std::map" {
                    StlKind::Map(k.clone(), v.clone())
                } else {
                    StlKind::UnorderedMap(k.clone(), v.clone())
                };
                self.ensure_stl_class(&cname, kind);
                // Ensure pair<K, V> and iterator exist!
                let pname = format!("std::pair<{}, {}>", k.display(), v.display());
                self.ensure_stl_class(&pname, StlKind::Pair(k.clone(), v.clone()));
                let iname = format!("{cname}::iterator");
                self.ensure_stl_class(&iname, StlKind::MapIter(k, v));
                Some(CppType::Class(cname))
            }
            "std::pair" => {
                let a = match args.first() {
                    Some(TemplateArgVal::Type(t)) => t.clone(),
                    _ => return None,
                };
                let b = match args.get(1) {
                    Some(TemplateArgVal::Type(t)) => t.clone(),
                    _ => return None,
                };
                let cname = format!("std::pair<{}, {}>", a.display(), b.display());
                self.ensure_stl_class(&cname, StlKind::Pair(a, b));
                Some(CppType::Class(cname))
            }
            "std::optional" => {
                let inner = match args.first() {
                    Some(TemplateArgVal::Type(t)) => t.clone(),
                    _ => return None,
                };
                let cname = format!("std::optional<{}>", inner.display());
                self.ensure_stl_class(&cname, StlKind::Optional(inner));
                Some(CppType::Class(cname))
            }
            "std::unique_ptr" => {
                let inner = match args.first() {
                    Some(TemplateArgVal::Type(t)) => t.clone(),
                    _ => return None,
                };
                let cname = format!("std::unique_ptr<{}>", inner.display());
                self.ensure_stl_class(&cname, StlKind::UniquePtr(inner));
                Some(CppType::Class(cname))
            }
            "std::shared_ptr" => {
                let inner = match args.first() {
                    Some(TemplateArgVal::Type(t)) => t.clone(),
                    _ => return None,
                };
                let cname = format!("std::shared_ptr<{}>", inner.display());
                self.ensure_stl_class(&cname, StlKind::SharedPtr(inner));
                Some(CppType::Class(cname))
            }
            "std::initializer_list" => {
                let inner = match args.first() {
                    Some(TemplateArgVal::Type(t)) => t.clone(),
                    _ => return None,
                };
                Some(CppType::InitList(Box::new(inner)))
            }
            _ => None,
        }
    }

    // =========================================================================
    // Compile-Time Constexpr Evaluator (with constexpr function support)
    // =========================================================================

    pub fn eval_const_expr(&mut self, expr: &Expr) -> Option<ConstVal> {
        let env = BTreeMap::new();
        let mut steps = MAX_CONSTEXPR_STEPS;
        self.eval_const_inner(expr, &env, &mut steps, &mut env.clone())
    }

    pub fn eval_const_expr_with_env(
        &mut self,
        expr: &Expr,
        locals: &BTreeMap<String, ConstVal>,
    ) -> Option<ConstVal> {
        let mut steps = MAX_CONSTEXPR_STEPS;
        let mut scratch = locals.clone();
        self.eval_const_inner(expr, locals, &mut steps, &mut scratch)
    }
}
