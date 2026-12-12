use super::*;

impl<'a> Sema<'a> {
    /// Resolve one explicit template argument. A bare identifier here may
    /// name a value parameter of the enclosing template ([temp.arg.nontype]):
    /// prefer an active substitution over type lookup so that `enable_if<B, T>`
    /// inside an alias target receives the substituted value argument.
    pub(crate) fn resolve_template_arg(&mut self, t: &TypeExpr) -> TemplateArgVal {
        if let TypeExprKind::Named(qn) = &t.kind {
            if qn.segments.len() == 1 && qn.segments[0].template_args.is_empty() {
                match self.current_tsubst.get(&qn.segments[0].name) {
                    Some(TemplateArgVal::Type(tv)) => {
                        return TemplateArgVal::Type(tv.clone());
                    }
                    Some(TemplateArgVal::Int(v)) => {
                        return TemplateArgVal::Int(*v);
                    }
                    _ => {}
                }
            }
        }
        TemplateArgVal::Type(self.resolve_type(t))
    }

    pub fn resolve_named_type(&mut self, qn: &QualifiedName) -> CppType {
        // 1. Check current template parameter substitution
        if !qn.global && qn.segments.len() == 1 && qn.segments[0].template_args.is_empty() {
            let name = &qn.segments[0].name;
            if let Some(TemplateArgVal::Type(t)) = self.current_tsubst.get(name) {
                return t.clone();
            }
        }

        // 2. Check template instantiation on last segment (e.g., `std::vector<int>`, `Box<int*>`)
        let last = qn.segments.last().expect("non-empty qualified name");
        if !last.template_args.is_empty() {
            let mut resolved_args = Vec::with_capacity(last.template_args.len());
            for a in &last.template_args {
                match a {
                    TemplateArg::Type(t) => resolved_args.push(self.resolve_template_arg(t)),
                    TemplateArg::Expr(e) => {
                        if let Some(v) = self.eval_const_expr(e).and_then(|c| c.as_i64()) {
                            resolved_args.push(TemplateArgVal::Int(v));
                        } else {
                            // Approximation (N-44 precedent): checker/assertion
                            // NTTP slots tolerate a folded-to-0 value; the
                            // enclosing pipeline short-circuits on false.
                            resolved_args.push(TemplateArgVal::Int(0));
                        }
                    }
                }
            }
            let base_path = self.resolve_template_base_name(qn);
            return self.instantiate_class_or_alias_template(&base_path, &resolved_args, &qn.span);
        }

        // 2b. Qualified template-instance member access: `std::conditional<B,T,F>::type`
        // (C++ [temp.names]/[class.mem]). Instantiate the template part first —
        // that registers the instance's member aliases — then project the
        // trailing member name.
        if qn.segments.len() >= 2 {
            let second_last = &qn.segments[qn.segments.len() - 2];
            if !second_last.template_args.is_empty() {
                let member = qn.segments.last().expect("non-empty").name.clone();
                let mut tpl_qn = qn.clone();
                tpl_qn.segments.pop();
                let mut resolved_args = Vec::with_capacity(second_last.template_args.len());
                for a in &second_last.template_args {
                    match a {
                        TemplateArg::Type(t) => resolved_args.push(self.resolve_template_arg(t)),
                        TemplateArg::Expr(e) => {
                            if let Some(v) = self.eval_const_expr(e).and_then(|c| c.as_i64()) {
                                resolved_args.push(TemplateArgVal::Int(v));
                            } else {
                                resolved_args.push(TemplateArgVal::Int(0));
                            }
                        }
                    }
                }
                let base_path = self.resolve_template_base_name(&tpl_qn);
                let inst =
                    self.instantiate_class_or_alias_template(&base_path, &resolved_args, &qn.span);
                if let CppType::Class(inst_name) = &inst {
                    if let Some(t) = self
                        .class_member_aliases
                        .get(&format!("{inst_name}::{member}"))
                        .cloned()
                    {
                        return t;
                    }
                }
            }
        }

        // 3. Look up concrete type name across enclosing class, namespaces, using-directives, global
        let candidates = self.candidate_qualified_names(qn);
        for cand in &candidates {
            if let Some(alias) = self.type_aliases.get(cand) {
                return alias.clone();
            }
            if self.classes.contains_key(cand) {
                return CppType::Class(cand.clone());
            }
            if self.enums.contains_key(cand) {
                return CppType::Enum(cand.clone());
            }
        }

        // Builtin STL shorthands if `using namespace std;` or explicit `std::`
        let joined = qn
            .segments
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join("::");
        if joined == "std::string" || (joined == "string" && self.is_std_visible()) {
            return CppType::Class("std::string".to_owned());
        }
        if joined == "std::string_view" || (joined == "string_view" && self.is_std_visible()) {
            return CppType::Class("std::string_view".to_owned());
        }
        if joined == "std::ostringstream" || (joined == "ostringstream" && self.is_std_visible()) {
            return CppType::Class("std::ostringstream".to_owned());
        }

        // C++ [namespace.qual]/[class.name]: member type aliases registered at class
        // registration (e.g. `using char_type = char;` inside Ctx) resolve here after
        // dependent-name substitution rebuilt the qualified spelling.
        if let Some(cls) = self.current_class.clone() {
            if let Some(t) = self
                .class_member_aliases
                .get(&format!("{cls}::{joined}"))
                .cloned()
            {
                return t;
            }
        }
        if joined.contains("::") {
            if let Some(t) = self.class_member_aliases.get(&joined).cloned() {
                return t;
            }
            // Dependent spelling: substitute the leading segment under the active
            // template substitution (`typename C::char_type` with C->Ctx).
            let first = joined.split("::").next().unwrap_or_default();
            if let Some(TemplateArgVal::Type(CppType::Class(sub_name))) =
                self.current_tsubst.get(first)
            {
                let rebuilt = format!("{sub_name}::{}", &joined[first.len() + 2..]);
                if let Some(t) = self.class_member_aliases.get(&rebuilt).cloned() {
                    return t;
                }
            }
        }

        // C++ [temp.local]: injected-class-name — a bare `S` inside the body of
        // `S<T>` itself names the current specialization (`buffer& buf` params,
        // self-referencing typedefs in the fixture headers).
        if !qn.global && qn.segments.len() == 1 {
            let bare = qn.segments[0].name.as_str();
            if let Some(cc) = self.current_class.clone() {
                let base = cc.split('<').next().unwrap_or(&cc);
                let base = base.rsplit("::").next().unwrap_or(base);
                if base == bare {
                    if self.icn_memo.insert((bare.to_owned(), cc.clone())) {
                        return CppType::Class(cc);
                    }
                    return CppType::Error;
                }
            }
        }

        self.emit_error(
            "E-CPP-BIND",
            qn.span.clone(),
            format!("undeclared type name '{joined}'"),
            "check spelling, namespace qualification, or required #include headers",
        );
        CppType::Error
    }

    pub fn is_std_visible(&self) -> bool {
        self.current_ns.first().map(String::as_str) == Some("std")
            || self
                .using_namespaces
                .iter()
                .any(|p| p.len() == 1 && p[0] == "std")
    }

    pub fn candidate_qualified_names(&self, qn: &QualifiedName) -> Vec<String> {
        let joined: String = qn
            .segments
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join("::");
        if qn.global {
            return vec![joined];
        }
        let mut out = Vec::new();
        // 1. Inside current class (nested types/enums)
        if let Some(ref cc) = self.current_class {
            out.push(format!("{cc}::{joined}"));
        }
        // 2. Enclosing namespaces innermost -> outermost
        for depth in (0..=self.current_ns.len()).rev() {
            if depth == 0 {
                out.push(joined.clone());
            } else {
                out.push(format!("{}::{joined}", self.current_ns[..depth].join("::")));
            }
        }
        // 3. `using ns::Sym;` declarations
        if qn.segments.len() == 1 {
            if let Some(target) = self.using_decls.get(&joined) {
                out.push(target.clone());
            }
        }
        // 4. `using namespace ...;`
        for uns in &self.using_namespaces {
            if !uns.is_empty() {
                out.push(format!("{}::{joined}", uns.join("::")));
            }
        }
        out
    }

    fn resolve_template_base_name(&self, qn: &QualifiedName) -> String {
        let candidates = self.candidate_qualified_names(qn);
        for cand in &candidates {
            if self.class_templates.contains_key(cand) || self.alias_templates.contains_key(cand) {
                return cand.clone();
            }
        }
        let joined: String = qn
            .segments
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join("::");
        if joined.starts_with("std::") {
            return joined;
        }
        if self.is_std_visible()
            && matches!(
                joined.as_str(),
                "vector"
                    | "array"
                    | "map"
                    | "unordered_map"
                    | "set"
                    | "unordered_set"
                    | "pair"
                    | "optional"
                    | "unique_ptr"
                    | "shared_ptr"
                    | "initializer_list"
                    | "numeric_limits"
            )
        {
            return format!("std::{joined}");
        }
        candidates.into_iter().next().unwrap_or(joined)
    }
}
