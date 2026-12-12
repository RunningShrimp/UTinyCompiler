use super::*;

impl<'a> Sema<'a> {
    pub fn emit_error_with_related(
        &mut self,
        code: &str,
        span: Span,
        msg: impl Into<String>,
        help: impl Into<String>,
        mut related: Vec<RelatedSpan>,
    ) {
        let msg_s = msg.into();
        let help_s = help.into();
        // After a depth blowout, suppress the cascade of wrapper diagnostics
        // produced while the instantiation stack unwinds (they drown out the
        // E-CPP-TEMPLATE-DEPTH root cause and can overflow diagnostic limits).
        if self.template_depth_hit && !self.inst_stack.is_empty() && code != "E-CPP-TEMPLATE-DEPTH"
        {
            return;
        }
        if !self.inst_stack.is_empty()
            && code != "E-CPP-TEMPLATE-DEPTH"
            && code != "E-CPP-TEMPLATE-INST"
        {
            for frame in self.inst_stack.iter().rev() {
                related.push(RelatedSpan::new(
                    self.file.to_owned(),
                    frame.call_span.start,
                    frame.call_span.end,
                    format!("in instantiation of '{}'", frame.label),
                ));
            }
            let mut d = Diagnostic::user_source_with_span(
                "E-CPP-TEMPLATE-INST",
                "type_check",
                format!("template instantiation failed: {msg_s}"),
                self.span_of(&span),
                help_s,
            );
            *d.related = related;
            self.bag.push_boxed(d);
            return;
        }
        let mut d = Diagnostic::user_source_with_span(
            code,
            "type_check",
            msg_s,
            self.span_of(&span),
            help_s,
        );
        *d.related = related;
        self.bag.push_boxed(d);
    }

    pub fn emit_warning_with_related(
        &mut self,
        code: &str,
        span: Span,
        msg: impl Into<String>,
        help: impl Into<String>,
        related: Vec<RelatedSpan>,
    ) {
        let mut d =
            Diagnostic::warning_with_span(code, "type_check", msg, self.span_of(&span), help);
        *d.related = related;
        self.bag.push_boxed(d);
    }

    pub fn emit_unsupported(&mut self, span: Span, feature: &str, msg: impl Into<String>) {
        let mut d = Diagnostic::user_source_with_span(
            "E-CPP-UNSUPPORTED",
            "type_check",
            msg,
            self.span_of(&span),
            "use deterministic ISO C++20 core features and virtual STL headers",
        );
        d.category = "unsupported_feature".to_owned();
        d.constraint_id = Some("recognized_unsupported".to_owned());
        d.note.push(format!("recognized_unsupported: {feature}"));
        self.bag.push_boxed(d);
    }

    pub fn qualify(&self, name: &str) -> String {
        if self.current_ns.is_empty() {
            name.to_owned()
        } else {
            let ns = self.current_ns.join("::");
            // Idempotent qualification: a name that already carries the
            // enclosing namespace prefix (e.g. via a friend or using chain)
            // must not be doubled ([basic.namespace.scope] registration
            // keys are compared verbatim).
            if name == ns || name.starts_with(&format!("{ns}::")) {
                name.to_owned()
            } else {
                format!("{ns}::{name}")
            }
        }
    }

    pub(super) fn register_builtin_stl(&mut self) {
        // Core non-template STL classes
        self.ensure_stl_class("std::string", StlKind::String);
        self.ensure_stl_class("std::string_view", StlKind::StringView);
        self.ensure_stl_class("std::ostream", StlKind::OStream { is_err: false });
        self.ensure_stl_class("std::ostringstream", StlKind::OStringStream);
        self.ensure_stl_class("std::nullopt_t", StlKind::NulloptT);
        self.ensure_stl_class("std::string::iterator", StlKind::StringIter);

        // Builtin type aliases
        self.type_aliases
            .insert("size_t".to_owned(), CppType::ULong);
        self.type_aliases
            .insert("std::size_t".to_owned(), CppType::ULong);
        self.type_aliases
            .insert("ptrdiff_t".to_owned(), CppType::Long);
        self.type_aliases
            .insert("std::ptrdiff_t".to_owned(), CppType::Long);
        self.type_aliases
            .insert("std::nullptr_t".to_owned(), CppType::NullptrT);
        self.type_aliases
            .insert("std::string::size_type".to_owned(), CppType::ULong);
        self.type_aliases
            .insert("int8_t".to_owned(), CppType::SChar);
        self.type_aliases
            .insert("uint8_t".to_owned(), CppType::UChar);
        self.type_aliases
            .insert("int16_t".to_owned(), CppType::Short);
        self.type_aliases
            .insert("uint16_t".to_owned(), CppType::UShort);
        self.type_aliases.insert("int32_t".to_owned(), CppType::Int);
        self.type_aliases
            .insert("uint32_t".to_owned(), CppType::UInt);
        self.type_aliases
            .insert("int64_t".to_owned(), CppType::Long);
        self.type_aliases
            .insert("uint64_t".to_owned(), CppType::ULong);
        for (short, ty) in [
            ("int8_t", CppType::SChar),
            ("uint8_t", CppType::UChar),
            ("int16_t", CppType::Short),
            ("uint16_t", CppType::UShort),
            ("int32_t", CppType::Int),
            ("uint32_t", CppType::UInt),
            ("int64_t", CppType::Long),
            ("uint64_t", CppType::ULong),
        ] {
            self.type_aliases.insert(format!("std::{short}"), ty);
        }

        // std::string::npos
        self.static_class_consts.insert(
            ("std::string".to_owned(), "npos".to_owned()),
            ConstVal::UInt(u64::MAX),
        );
        self.static_class_consts.insert(
            ("std::string_view".to_owned(), "npos".to_owned()),
            ConstVal::UInt(u64::MAX),
        );
    }

    pub fn ensure_stl_class(&mut self, name: &str, kind: StlKind) -> String {
        if self.classes.contains_key(name) {
            return name.to_owned();
        }
        let needs_dtor = matches!(
            kind,
            StlKind::UniquePtr(_) | StlKind::SharedPtr(_) | StlKind::Vector(_)
        );
        let dtor_mangled = if needs_dtor {
            Some(format!("__utiny_stl_dtor_{}", mangle_qualified_ident(name)))
        } else {
            None
        };
        let mut fields = Vec::new();
        if let StlKind::Pair(ref a, ref b) = kind {
            fields.push(FieldInfo {
                name: "first".to_owned(),
                ty: a.clone(),
                is_const: false,
                is_static: false,
                is_mutable: false,
                access: Access::Public,
                has_default_init: false,
                default_init: None,
                field_idx: 0,
                span: 0..0,
            });
            fields.push(FieldInfo {
                name: "second".to_owned(),
                ty: b.clone(),
                is_const: false,
                is_static: false,
                is_mutable: false,
                access: Access::Public,
                has_default_init: false,
                default_init: None,
                field_idx: 1,
                span: 0..0,
            });
        }
        let mut ancestors = BTreeSet::new();
        ancestors.insert(name.to_owned());
        self.classes.insert(
            name.to_owned(),
            ClassInfo {
                qualified_name: name.to_owned(),
                is_final: false,
                is_complete: true,
                stl_kind: Some(kind),
                bases: Vec::new(),
                all_ancestors: ancestors,
                fields,
                methods: Vec::new(),
                friends: BTreeSet::new(),
                is_polymorphic: false,
                has_own_vptr: false,
                vtable: Vec::new(),
                needs_dtor,
                dtor_mangled,
                abstract_methods: Vec::new(),
                span: 0..0,
            },
        );
        name.to_owned()
    }

    pub fn collect_items(&mut self, items: &[Item]) {
        for item in items {
            self.collect_item(item);
        }
    }
}
