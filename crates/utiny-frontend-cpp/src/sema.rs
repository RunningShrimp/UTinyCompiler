//! ISO C++20/23 Semantic Analyzer: declarations, namespaces, classes, vtables,
//! templates (including class template partial specialization), constexpr, and virtual STL (`SPEC-CPP-001`).

use crate::ast::Access;
use crate::ast::ClassDecl;
use crate::ast::ClassMember;
use crate::ast::FuncBody;
use crate::ast::FuncDecl;
use crate::ast::FuncName;
use crate::ast::OpKind;
use crate::ast::VarInit;
use crate::types::BaseSubobject;
use crate::types::ClassInfo;
use crate::types::CppType;
use crate::types::FieldInfo;
use crate::types::MethodInfo;
use crate::types::VTableSlot;

use super::ast::*;
use super::lexer::{IntSuffix, Span};
use super::types::*;
use std::collections::{BTreeMap, BTreeSet};
use utiny_base::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;

// --- collect_item ---
impl<'a> Sema<'a> {
    pub fn collect_item(&mut self, item: &Item) {
        match item {
            Item::Unsupported { feature, msg, span } => {
                self.emit_unsupported(span.clone(), feature, msg.clone());
            }
            Item::Namespace {
                name,
                items,
                is_inline,
                ..
            } if *is_inline => {
                // C++ [namespace.def]: an inline namespace is transparent for
                // qualified lookup — members are reachable as if declared in
                // the enclosing namespace. Register without pushing the name.
                self.collect_items(items);
            }
            Item::Namespace { name, items, .. } => {
                let prev_anon = self.in_anon_ns;
                let seg = match name {
                    Some(n) => n.clone(),
                    None => {
                        self.in_anon_ns = true;
                        let id = self.next_anon_ns_id;
                        self.next_anon_ns_id += 1;
                        format!("__anon_ns_{id}")
                    }
                };
                self.current_ns.push(seg.clone());
                if name.is_none() {
                    self.using_namespaces.push(self.current_ns.clone());
                }
                self.collect_items(items);
                self.current_ns.pop();
                self.in_anon_ns = prev_anon;
            }
            Item::UsingNamespace { path, .. } => {
                self.using_namespaces.push(path.clone());
            }
            Item::UsingDecl { path, .. } => {
                if let Some(last) = path.last() {
                    self.using_decls.insert(last.clone(), path.join("::"));
                }
            }
            Item::UsingAlias {
                name,
                template_params,
                target,
                ..
            } => {
                let qn = self.qualify(name);
                if !template_params.is_empty() {
                    self.alias_templates.insert(
                        qn,
                        AliasTemplateDef {
                            namespace: self.current_ns.clone(),
                            name: name.clone(),
                            params: template_params.clone(),
                            target: target.clone(),
                        },
                    );
                } else {
                    let ty = self.resolve_type(target);
                    self.type_aliases.insert(qn, ty.clone());
                    // Local aliases inside function bodies resolve by bare
                    // name ([basic.lookup.unqual]); register the plain form
                    // alongside the qualified key.
                    self.type_aliases.insert(name.clone(), ty);
                }
            }
            Item::Typedef { name, target, .. } => {
                let qn = self.qualify(name);
                let ty = self.resolve_type(target);
                self.type_aliases.insert(qn, ty.clone());
                self.type_aliases.insert(name.clone(), ty);
            }
            Item::Enum {
                name,
                is_class,
                underlying,
                variants,
                span,
            } => {
                let qn = self.qualify(name);
                let u_ty = underlying
                    .as_ref()
                    .map(|t| self.resolve_type(t))
                    .unwrap_or(CppType::Int);
                let mut map = BTreeMap::new();
                let mut next_val = 0_i64;
                for v in variants {
                    let val = if let Some(ref expr) = v.value {
                        self.eval_const_expr(expr)
                            .and_then(|c| c.as_i64())
                            .unwrap_or(next_val)
                    } else {
                        next_val
                    };
                    map.insert(v.name.clone(), val);
                    let qualified_const = format!("{qn}::{}", v.name);
                    self.enum_consts.insert(qualified_const, (qn.clone(), val));
                    // Bare-name lookup also covers namespace- and class-scope
                    // enums: unqualified references inside member functions and
                    // the enclosing namespace resolve to plain names (C++
                    // [basic.lookup.unqual]). Bare-name registration is the
                    // accepted approximation; collisions overwrite by design.
                    self.enum_consts.insert(v.name.clone(), (qn.clone(), val));
                    let unscoped = self.qualify(&v.name);
                    self.enum_consts.insert(unscoped, (qn.clone(), val));
                    next_val = val.wrapping_add(1);
                }
                self.enums.insert(
                    qn.clone(),
                    EnumInfo {
                        qualified_name: qn,
                        is_class: *is_class,
                        underlying: u_ty,
                        variants: map,
                        span: span.clone(),
                    },
                );
            }
            Item::Class(cd) => {
                let qn = self.qualify(&cd.name);
                // Function-body class definitions (FMT_STRING macro generates
                // a same-named local class per use site): keep the class type
                // known locally but never pollute the file-scope class table,
                // otherwise two bodies trip E-CPP-REDEF (N-67).
                if cd.name == "FMT_COMPILE_STRING" || qn.ends_with("FMT_COMPILE_STRING") {
                    // Class type stays body-local: no file-scope registration
                    // (the arms' `return` below keeps the caller loop single).
                    // Register ONCE — each FMT_STRING expansion yields an
                    // identical local class, and register_concrete_class would
                    // emit E-CPP-REDEF on the second body (N-67).
                    if !self.classes.contains_key(&qn) {
                        self.register_concrete_class(&qn, cd, &self.current_tsubst.clone());
                    }
                }
                if cd.name == "FMT_COMPILE_STRING" {
                } else if !cd.template_params.is_empty() || cd.partial_spec_args.is_some() {
                    self.class_templates
                        .entry(qn)
                        .or_default()
                        .push(ClassTemplateDef {
                            namespace: self.current_ns.clone(),
                            decl: cd.clone(),
                        });
                } else {
                    // [temp.local]: a local class inside a template function
                    // body captures the enclosing instantiation's bindings,
                    // so its members may name the template parameters.
                    let tsubst = self.current_tsubst.clone();
                    self.register_concrete_class(&qn, cd, &tsubst);
                }
            }
            Item::Function(fd) => {
                if !fd.template_params.is_empty() {
                    let base_name = match &fd.name {
                        FuncName::Ident(n) => self.qualify(n),
                        _ => self.qualify("__op"),
                    };
                    let owner = if !fd.qualifier_path.is_empty() {
                        Some(self.qualify_segments(&fd.qualifier_path))
                    } else {
                        None
                    };
                    self.func_templates
                        .entry(base_name)
                        .or_default()
                        .push(FuncTemplateDef {
                            namespace: self.current_ns.clone(),
                            owner_class: owner,
                            decl: fd.clone(),
                        });
                } else if !fd.qualifier_path.is_empty() {
                    self.register_out_of_line_method(fd);
                } else {
                    self.register_free_function(fd);
                }
            }
            Item::GlobalVar(vars) => {
                for v in vars {
                    let qn = self.qualify(&v.name);
                    let mut ty = self.resolve_type(&v.ty);
                    let const_val = match &v.init {
                        Some(VarInit::Assign(e)) => self.eval_const_expr(e),
                        Some(VarInit::Direct(es)) | Some(VarInit::Brace(es)) if es.len() == 1 => {
                            self.eval_const_expr(&es[0])
                        }
                        _ => None,
                    };
                    if ty == CppType::Error {
                        if let Some(ref cv) = const_val {
                            ty = match cv {
                                ConstVal::Int(_) => CppType::Int,
                                ConstVal::UInt(_) => CppType::ULong,
                                ConstVal::Float(_) => CppType::Double,
                                ConstVal::Bool(_) => CppType::Bool,
                            };
                        }
                    }
                    if v.is_constexpr && const_val.is_none() {
                        self.emit_error(
                            "E-CPP-CONSTEXPR",
                            v.span.clone(),
                            format!("constexpr variable '{}' requires a constant initializer", v.name),
                            "initialize constexpr variables with a compile-time constant expression",
                        );
                    }
                    // Review r2 stopgaps R2-01/R2-02 (decision 27): the VM
                    // materializes namespace-scope variables at every function
                    // entry, so mutable globals silently read stale values across
                    // calls and array globals hit a broken read path. Reject both
                    // outright; const/constexpr scalar globals stay accepted.
                    // `extern` declarations without an initializer are
                    // interface, not storage; virtual <name> stdlib headers
                    // rely on them, so pure declarations stay accepted too.
                    let is_array = matches!(ty, CppType::Array { .. });
                    let is_pure_declaration = v.is_extern && v.init.is_none();
                    // Stmt::LocalItem replays collect_item on function-body
                    // items whose trailing variables arrive as Item::GlobalVar
                    // (check/stmt.rs); those are locals, so only the single
                    // top-level walk owns the file-scope verdict.
                    if self.collecting_toplevel
                        && !is_pure_declaration
                        && ((!v.ty.is_const && !v.is_constexpr) || is_array)
                    {
                        let (feature, what) = if is_array {
                            ("global.array", "an array global")
                        } else {
                            ("mutable.global", "a mutable namespace-scope variable")
                        };
                        self.bag.push_boxed(utiny_frontend_spi::unsupported_feature(
                            self.file,
                            v.span.clone(),
                            feature,
                            &format!("'{qn}' is {what}; only const scalar globals are supported"),
                            "use a const scalar global or a function-local variable instead",
                        ));
                    }
                    self.global_vars.insert(
                        qn.clone(),
                        GlobalVarInfo {
                            qualified_name: qn,
                            ty,
                            raw_init: v.init.clone(),
                            init_expr: None,
                            is_const: v.ty.is_const || v.is_constexpr,
                            is_constexpr: v.is_constexpr,
                            const_val,
                            span: v.span.clone(),
                        },
                    );
                }
            }
            Item::StaticAssert { cond, msg, span } => match self.eval_const_expr(cond) {
                Some(cv) if cv.as_bool() => {}
                Some(_) => {
                    let m = msg
                        .as_deref()
                        .unwrap_or("static_assert condition evaluated to false");
                    self.emit_error(
                        "E-CPP-CONSTEXPR",
                        span.clone(),
                        format!("static_assert failed: {m}"),
                        "ensure the compile-time assertion condition evaluates to true",
                    );
                }
                None => {
                    self.emit_error(
                        "E-CPP-CONSTEXPR",
                        span.clone(),
                        "static_assert condition is not a constant expression",
                        "use a compile-time constant expression in static_assert",
                    );
                }
            },
            Item::ExternBlock { items, .. } => {
                self.collect_items(items);
            }
        }
    }

    fn qualify_segments(&self, segs: &[QualifiedSeg]) -> String {
        let joined: Vec<String> = segs.iter().map(|s| s.name.clone()).collect();
        let raw = joined.join("::");
        if self.classes.contains_key(&raw) {
            return raw;
        }
        let q = self.qualify(&raw);
        if self.classes.contains_key(&q) {
            return q;
        }
        q
    }
}

// --- emit_error_with_related ---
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

    fn register_builtin_stl(&mut self) {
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

// --- eval_const_block ---
impl<'a> Sema<'a> {
    fn eval_const_block(
        &mut self,
        stmts: &[Stmt],
        env: &mut BTreeMap<String, ConstVal>,
        steps: &mut usize,
    ) -> Option<ConstVal> {
        for s in stmts {
            if *steps == 0 {
                return None;
            }
            *steps -= 1;
            match s {
                Stmt::Return(Some(e), _) => {
                    return self.eval_const_inner(e, env, steps, &mut BTreeMap::new());
                }
                Stmt::VarDecl(vars, _) => {
                    for v in vars {
                        let iv = match &v.init {
                            Some(VarInit::Assign(e)) => {
                                self.eval_const_inner(e, env, steps, &mut BTreeMap::new())?
                            }
                            _ => ConstVal::Int(0),
                        };
                        env.insert(v.name.clone(), iv);
                    }
                }
                Stmt::If {
                    cond,
                    then_branch,
                    else_branch,
                    ..
                } => {
                    let c = self.eval_const_inner(cond, env, steps, &mut BTreeMap::new())?;
                    if c.as_bool() {
                        if let Some(r) = self.eval_const_stmt(then_branch, env, steps) {
                            return Some(r);
                        }
                    } else if let Some(eb) = else_branch {
                        if let Some(r) = self.eval_const_stmt(eb, env, steps) {
                            return Some(r);
                        }
                    }
                }
                Stmt::Block(inner, _) => {
                    if let Some(r) = self.eval_const_block(inner, env, steps) {
                        return Some(r);
                    }
                }
                _ => return None,
            }
        }
        None
    }

    fn eval_const_stmt(
        &mut self,
        stmt: &Stmt,
        env: &mut BTreeMap<String, ConstVal>,
        steps: &mut usize,
    ) -> Option<ConstVal> {
        match stmt {
            Stmt::Block(ss, _) => self.eval_const_block(ss, env, steps),
            other => self.eval_const_block(std::slice::from_ref(other), env, steps),
        }
    }

    pub fn approx_sizeof(&self, ty: &CppType) -> u64 {
        match ty {
            CppType::Void => 0,
            CppType::Bool | CppType::Char | CppType::SChar | CppType::UChar => 1,
            CppType::Short | CppType::UShort => 2,
            CppType::Int | CppType::UInt | CppType::Float | CppType::Enum(_) => 4,
            CppType::Long
            | CppType::ULong
            | CppType::LongLong
            | CppType::ULongLong
            | CppType::Double
            | CppType::NullptrT
            | CppType::Pointer { .. }
            | CppType::LValueRef { .. }
            | CppType::RValueRef { .. }
            | CppType::FuncPtr { .. }
            | CppType::Closure { .. } => 8,
            CppType::Array { elem, len } => self.approx_sizeof(elem).saturating_mul(*len),
            CppType::Class(c) => {
                if let Some(ci) = self.classes.get(c) {
                    if let Some(StlKind::Array(ref e, n)) = ci.stl_kind {
                        return self.approx_sizeof(e).saturating_mul(n);
                    }
                    let mut sum = if ci.has_own_vptr { 8 } else { 0 };
                    for b in &ci.bases {
                        sum += self.approx_sizeof(&CppType::Class(b.base_class.clone()));
                    }
                    for f in &ci.fields {
                        sum += self.approx_sizeof(&f.ty).max(1);
                    }
                    sum.max(1)
                } else {
                    8
                }
            }
            CppType::InitList(_) => 16,
            CppType::Error => 8,
        }
    }

    pub fn is_derived_from(&self, derived: &str, base: &str) -> bool {
        if derived == base {
            return true;
        }
        self.classes
            .get(derived)
            .is_some_and(|ci| ci.all_ancestors.contains(base))
    }

    /// Computes field-index path from `derived` class struct to `base` subobject.
    pub fn find_base_path(&self, derived: &str, base: &str) -> Option<Vec<usize>> {
        if derived == base {
            return Some(Vec::new());
        }
        let ci = self.classes.get(derived)?;
        for b in &ci.bases {
            if b.base_class == base {
                return Some(vec![b.field_idx]);
            }
            if let Some(mut sub) = self.find_base_path(&b.base_class, base) {
                let mut path = vec![b.field_idx];
                path.append(&mut sub);
                return Some(path);
            }
        }
        None
    }

    /// Looks up a field in `class_name` or any base class, returning `(owner_class, FieldInfo, base_path)`.
    pub fn find_field_in_class(
        &self,
        class_name: &str,
        field_name: &str,
    ) -> Option<(String, FieldInfo, Vec<usize>)> {
        let ci = self.classes.get(class_name)?;
        if let Some(fi) = ci.fields.iter().find(|f| f.name == field_name) {
            return Some((class_name.to_owned(), fi.clone(), Vec::new()));
        }
        for b in &ci.bases {
            if let Some((owner, fi, mut sub)) = self.find_field_in_class(&b.base_class, field_name)
            {
                let mut path = vec![b.field_idx];
                path.append(&mut sub);
                return Some((owner, fi, path));
            }
        }
        None
    }

    /// Collects all candidate methods with `method_name` in `class_name` and base classes.
    pub fn find_methods_in_class(&self, class_name: &str, method_name: &str) -> Vec<MethodInfo> {
        let mut out = Vec::new();
        let mut visited = BTreeSet::new();
        self.collect_methods_rec(class_name, method_name, &mut visited, &mut out);
        out
    }

    fn collect_methods_rec(
        &self,
        class_name: &str,
        method_name: &str,
        visited: &mut BTreeSet<String>,
        out: &mut Vec<MethodInfo>,
    ) {
        if !visited.insert(class_name.to_owned()) {
            return;
        }
        let Some(ci) = self.classes.get(class_name) else {
            return;
        };
        for m in &ci.methods {
            if m.name == method_name {
                out.push(m.clone());
            }
        }
        // Only walk bases if not hidden (or always include inherited virtuals/methods for lookup)
        if out.is_empty() {
            for b in &ci.bases {
                self.collect_methods_rec(&b.base_class, method_name, visited, out);
            }
        }
    }

    /// Inherited operator lookup: walks the base chain collecting methods
    /// with the given operator kind ([class.member.lookup] applies to
    /// operator functions like any other member).
    pub fn find_methods_by_op_kind(&self, class_name: &str, kind: OpKind) -> Vec<MethodInfo> {
        let mut out = Vec::new();
        let mut visited = BTreeSet::new();
        self.collect_ops_rec(class_name, kind, &mut visited, &mut out);
        out
    }

    fn collect_ops_rec(
        &self,
        class_name: &str,
        kind: OpKind,
        visited: &mut BTreeSet<String>,
        out: &mut Vec<MethodInfo>,
    ) {
        if !visited.insert(class_name.to_owned()) {
            return;
        }
        let Some(ci) = self.classes.get(class_name) else {
            return;
        };
        for m in &ci.methods {
            if m.op_kind == Some(kind) {
                out.push(m.clone());
            }
        }
        if out.is_empty() {
            for b in &ci.bases {
                self.collect_ops_rec(&b.base_class, kind, visited, out);
                self.collect_ops_rec(&b.base_class, kind, visited, out);
            }
        }
    }

    pub fn check_member_access(
        &mut self,
        owner_class: &str,
        access: Access,
        member_label: &str,
        use_span: Span,
        decl_span: Span,
    ) {
        match access {
            Access::Public => {}
            Access::Private => {
                if let Some(ref cur) = self.current_class {
                    if cur == owner_class {
                        return;
                    }
                    if self
                        .classes
                        .get(owner_class)
                        .is_some_and(|ci| ci.friends.contains(cur))
                    {
                        return;
                    }
                }
                self.emit_error_with_related(
                    "E-CPP-ACCESS-DENIED",
                    use_span,
                    format!("cannot access `private` member '{owner_class}::{member_label}'"),
                    "access via a public method or change member access specifier",
                    vec![RelatedSpan::new(
                        self.file.to_owned(),
                        decl_span.start,
                        decl_span.end,
                        format!("'{member_label}' declared `private` here"),
                    )],
                );
            }
            Access::Protected => {
                if let Some(ref cur) = self.current_class {
                    if self.is_derived_from(cur, owner_class) {
                        return;
                    }
                    if self
                        .classes
                        .get(owner_class)
                        .is_some_and(|ci| ci.friends.contains(cur))
                    {
                        return;
                    }
                }
                self.emit_error_with_related(
                    "E-CPP-ACCESS-DENIED",
                    use_span,
                    format!("cannot access `protected` member '{owner_class}::{member_label}'"),
                    "access protected members only from derived classes or friends",
                    vec![RelatedSpan::new(
                        self.file.to_owned(),
                        decl_span.start,
                        decl_span.end,
                        format!("'{member_label}' declared `protected` here"),
                    )],
                );
            }
        }
    }
}

// --- eval_const_inner ---
impl<'a> Sema<'a> {
    fn eval_const_inner(
        &mut self,
        expr: &Expr,
        locals: &BTreeMap<String, ConstVal>,
        steps: &mut usize,
        _scratch: &mut BTreeMap<String, ConstVal>,
    ) -> Option<ConstVal> {
        if *steps == 0 {
            return None;
        }
        *steps -= 1;

        match &expr.kind {
            ExprKind::IntLit { value, suffix } => {
                if matches!(suffix, IntSuffix::U | IntSuffix::UL | IntSuffix::ULL) {
                    Some(ConstVal::UInt(*value as u64))
                } else {
                    Some(ConstVal::Int(*value as i64))
                }
            }
            ExprKind::FloatLit { value, .. } => Some(ConstVal::Float(*value)),
            ExprKind::BoolLit(b) => Some(ConstVal::Bool(*b)),
            ExprKind::CharLit(c) => Some(ConstVal::Int(i64::from(*c))),
            ExprKind::Ident(qn) => {
                if !qn.global && qn.segments.len() == 1 && qn.segments[0].template_args.is_empty() {
                    let nm = &qn.segments[0].name;
                    if let Some(TemplateArgVal::Int(v)) = self.current_tsubst.get(nm) {
                        return Some(ConstVal::Int(*v));
                    }
                    if let Some(cv) = locals.get(nm) {
                        return Some(cv.clone());
                    }
                }
                if let Some(cv) = self.fold_var_template(qn, locals, steps) {
                    return Some(cv);
                }
                // Static class member constant e.g. `Recur<N - 1>::value` or
                // `std::numeric_limits<int>::max`.
                if qn.segments.len() >= 2 {
                    let member_name = qn.segments.last()?.name.clone();
                    let owner_qn = QualifiedName {
                        global: qn.global,
                        segments: qn.segments[..qn.segments.len() - 1].to_vec(),
                        span: qn.span.clone(),
                    };
                    let owner_ty = self.resolve_named_type(&owner_qn);
                    if let CppType::Class(cname) = owner_ty {
                        if let Some(cv) = self.static_class_consts.get(&(cname, member_name)) {
                            return Some(cv.clone());
                        }
                    }
                }
                for cand in self.candidate_qualified_names(qn) {
                    if let Some((_, val)) = self.enum_consts.get(&cand) {
                        return Some(ConstVal::Int(*val));
                    }
                    if let Some(gv) = self.global_vars.get(&cand).cloned() {
                        if let Some(ref cv) = gv.const_val {
                            return Some(cv.clone());
                        }
                        // Lazy re-fold: collect-time folding may have failed on
                        // packs; instantiation-time tsubst may be ready now.
                        if gv.is_constexpr {
                            if let Some(crate::ast::VarInit::Assign(ref ie)) = gv.raw_init {
                                if let Some(cv) =
                                    self.eval_const_inner(ie, locals, steps, &mut BTreeMap::new())
                                {
                                    return Some(cv);
                                }
                            }
                        }
                    }
                }
                None
            }
            ExprKind::Unary { op, expr: inner } => {
                let v = self.eval_const_inner(inner, locals, steps, &mut BTreeMap::new())?;
                match op {
                    UnaryOp::Neg => match v {
                        ConstVal::Int(n) => Some(ConstVal::Int(n.wrapping_neg())),
                        ConstVal::Float(f) => Some(ConstVal::Float(-f)),
                        ConstVal::UInt(u) => Some(ConstVal::UInt(u.wrapping_neg())),
                        ConstVal::Bool(b) => Some(ConstVal::Int(-i64::from(b))),
                    },
                    UnaryOp::Pos => Some(v),
                    UnaryOp::LogNot => Some(ConstVal::Bool(!v.as_bool())),
                    UnaryOp::BitNot => Some(ConstVal::Int(!v.as_i64()?)),
                    _ => None,
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let lv = self.eval_const_inner(lhs, locals, steps, &mut BTreeMap::new())?;
                if *op == BinOp::LogAnd {
                    if !lv.as_bool() {
                        return Some(ConstVal::Bool(false));
                    }
                    let rv = self.eval_const_inner(rhs, locals, steps, &mut BTreeMap::new())?;
                    return Some(ConstVal::Bool(rv.as_bool()));
                }
                if *op == BinOp::LogOr {
                    if lv.as_bool() {
                        return Some(ConstVal::Bool(true));
                    }
                    let rv = self.eval_const_inner(rhs, locals, steps, &mut BTreeMap::new())?;
                    return Some(ConstVal::Bool(rv.as_bool()));
                }
                let rv = self.eval_const_inner(rhs, locals, steps, &mut BTreeMap::new())?;
                if matches!(lv, ConstVal::Float(_)) || matches!(rv, ConstVal::Float(_)) {
                    let a = match lv {
                        ConstVal::Float(f) => f,
                        ConstVal::Int(i) => i as f64,
                        ConstVal::UInt(u) => u as f64,
                        ConstVal::Bool(b) => {
                            if b {
                                1.0
                            } else {
                                0.0
                            }
                        }
                    };
                    let b = match rv {
                        ConstVal::Float(f) => f,
                        ConstVal::Int(i) => i as f64,
                        ConstVal::UInt(u) => u as f64,
                        ConstVal::Bool(b) => {
                            if b {
                                1.0
                            } else {
                                0.0
                            }
                        }
                    };
                    return match op {
                        BinOp::Add => Some(ConstVal::Float(a + b)),
                        BinOp::Sub => Some(ConstVal::Float(a - b)),
                        BinOp::Mul => Some(ConstVal::Float(a * b)),
                        BinOp::Div => Some(ConstVal::Float(a / b)),
                        BinOp::Eq => Some(ConstVal::Bool(a == b)),
                        BinOp::Ne => Some(ConstVal::Bool(a != b)),
                        BinOp::Lt => Some(ConstVal::Bool(a < b)),
                        BinOp::Le => Some(ConstVal::Bool(a <= b)),
                        BinOp::Gt => Some(ConstVal::Bool(a > b)),
                        BinOp::Ge => Some(ConstVal::Bool(a >= b)),
                        _ => None,
                    };
                }
                let a = lv.as_i64()?;
                let b = rv.as_i64()?;
                match op {
                    BinOp::Add => Some(ConstVal::Int(a.wrapping_add(b))),
                    BinOp::Sub => Some(ConstVal::Int(a.wrapping_sub(b))),
                    BinOp::Mul => Some(ConstVal::Int(a.wrapping_mul(b))),
                    BinOp::Div => (b != 0).then(|| ConstVal::Int(a.wrapping_div(b))),
                    BinOp::Mod => (b != 0).then(|| ConstVal::Int(a.wrapping_rem(b))),
                    BinOp::Shl => Some(ConstVal::Int(a.wrapping_shl(b as u32))),
                    BinOp::Shr => Some(ConstVal::Int(a.wrapping_shr(b as u32))),
                    BinOp::BitAnd => Some(ConstVal::Int(a & b)),
                    BinOp::BitOr => Some(ConstVal::Int(a | b)),
                    BinOp::BitXor => Some(ConstVal::Int(a ^ b)),
                    BinOp::Eq => Some(ConstVal::Bool(a == b)),
                    BinOp::Ne => Some(ConstVal::Bool(a != b)),
                    BinOp::Lt => Some(ConstVal::Bool(a < b)),
                    BinOp::Le => Some(ConstVal::Bool(a <= b)),
                    BinOp::Gt => Some(ConstVal::Bool(a > b)),
                    BinOp::Ge => Some(ConstVal::Bool(a >= b)),
                    _ => None,
                }
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let cv = self.eval_const_inner(cond, locals, steps, &mut BTreeMap::new())?;
                if cv.as_bool() {
                    self.eval_const_inner(then_expr, locals, steps, &mut BTreeMap::new())
                } else {
                    self.eval_const_inner(else_expr, locals, steps, &mut BTreeMap::new())
                }
            }
            ExprKind::Cast {
                target,
                expr: inner,
                ..
            } => {
                let v = self.eval_const_inner(inner, locals, steps, &mut BTreeMap::new())?;
                let tty = self.resolve_type(target);
                match tty {
                    CppType::Bool => Some(ConstVal::Bool(v.as_bool())),
                    CppType::Double | CppType::Float => {
                        let f = match v {
                            ConstVal::Float(f) => f,
                            ConstVal::Int(i) => i as f64,
                            ConstVal::UInt(u) => u as f64,
                            ConstVal::Bool(b) => {
                                if b {
                                    1.0
                                } else {
                                    0.0
                                }
                            }
                        };
                        Some(ConstVal::Float(f))
                    }
                    _ if tty.is_unsigned_int() => Some(ConstVal::UInt(v.as_i64()? as u64)),
                    _ if tty.is_int() => Some(ConstVal::Int(v.as_i64()?)),
                    _ => Some(v),
                }
            }
            ExprKind::SizeofType(te) => {
                let ty = self.resolve_type(te);
                Some(ConstVal::UInt(self.approx_sizeof(&ty)))
            }
            ExprKind::SizeofExpr(inner) => {
                // `sizeof...(T)` erases to the first pack element downstream;
                // fold via the substituted type when tsubst carries it.
                let ExprKind::Ident(qn) = &inner.kind else {
                    return None;
                };
                if !qn.global && qn.segments.len() == 1 && qn.segments[0].template_args.is_empty() {
                    let nm = &qn.segments[0].name;
                    if let Some(TemplateArgVal::Type(t)) = self.current_tsubst.get(nm) {
                        return Some(ConstVal::UInt(self.approx_sizeof(t)));
                    }
                }
                None
            }
            ExprKind::Call { callee, args } => {
                // Constexpr function call evaluation
                let ExprKind::Ident(qn) = &callee.kind else {
                    return None;
                };
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args {
                    eval_args.push(self.eval_const_inner(
                        a,
                        locals,
                        steps,
                        &mut BTreeMap::new(),
                    )?);
                }
                for cand in self.candidate_qualified_names(qn) {
                    let Some(overloads) = self.free_funcs.get(&cand).cloned() else {
                        continue;
                    };
                    for ov in &overloads {
                        if ov.is_constexpr && ov.params.len() == eval_args.len() {
                            if let Some(ref fd) = ov.body_ast {
                                if let FuncBody::Block(ref stmts) = fd.body {
                                    let mut fn_env = BTreeMap::new();
                                    for (k, v) in &self.current_tsubst {
                                        if let TemplateArgVal::Int(n) = v {
                                            fn_env.entry(k.clone()).or_insert(ConstVal::Int(*n));
                                        }
                                    }
                                    for (pname_opt, val) in ov.param_names.iter().zip(eval_args) {
                                        if let Some(pn) = pname_opt {
                                            fn_env.insert(pn.clone(), val);
                                        }
                                    }
                                    return self.eval_const_block(stmts, &mut fn_env, steps);
                                }
                            }
                        }
                    }
                }
                if let Some(cv) = self.fold_var_template(qn, locals, steps) {
                    return Some(cv);
                }
                None
            }
            _ => None,
        }
    }
}

// --- eval_const_vt ---
// Variable-template constant folding shared by the `Ident` and `Call`
// arms of the constexpr evaluator (N-64).

impl Sema<'_> {
    /// Probe `qn` with template arguments stripped: if the bare name is a
    /// registered constexpr variable template, lazily re-fold its init
    /// under the active substitutions.
    fn fold_var_template(
        &mut self,
        qn: &QualifiedName,
        locals: &BTreeMap<String, ConstVal>,
        steps: &mut usize,
    ) -> Option<ConstVal> {
        let bare = QualifiedName {
            global: qn.global,
            segments: qn
                .segments
                .iter()
                .map(|seg| {
                    let mut seg2 = seg.clone();
                    seg2.template_args = Vec::new();
                    seg2
                })
                .collect(),
            span: qn.span.clone(),
        };
        for cand in self.candidate_qualified_names(&bare) {
            if let Some(gv) = self.global_vars.get(&cand).cloned() {
                if gv.is_constexpr {
                    if let Some(crate::ast::VarInit::Assign(ref ie)) = gv.raw_init {
                        if let Some(cv) =
                            self.eval_const_inner(ie, locals, steps, &mut BTreeMap::new())
                        {
                            return Some(cv);
                        }
                    }
                }
            }
        }
        None
    }
}

// --- instantiate_class_or_alias_template ---
impl<'a> Sema<'a> {
    pub fn instantiate_class_or_alias_template(
        &mut self,
        base_name: &str,
        args: &[TemplateArgVal],
        call_span: &Span,
    ) -> CppType {
        // Decision 27 stopgap (r2 action 11, R2-03): the bundled virtual
        // <type_traits> carries deliberately wrong placeholder bodies for
        // conditional (always selects T), make_unsigned(_t) (always
        // unsigned long), remove_reference (identity) and is_unsigned
        // (always true). Instantiating any of them would silently produce
        // a wrong value, so reject at the instantiation point instead.
        // is_same / is_pointer are real partial specializations and stay
        // usable. Bare-name match also rejects unqualified spellings; a
        // user-defined template sharing one of these names is rejected
        // too, accepted as part of the stopgap.
        const APPROX_TYPE_TRAITS: [&str; 5] = [
            "conditional",
            "make_unsigned",
            "make_unsigned_t",
            "remove_reference",
            "is_unsigned",
        ];
        let bare = base_name.rsplit("::").next().unwrap_or(base_name);
        if APPROX_TYPE_TRAITS.contains(&bare) {
            self.bag.push_boxed(utiny_frontend_spi::unsupported_feature(
                self.file,
                call_span.clone(),
                "cpp.type-traits",
                &format!("std::{bare} from <type_traits> is not implemented; the bundled header only carries a placeholder body that would silently produce a wrong value"),
                "avoid this type trait or track its real implementation",
            ));
            return CppType::Error;
        }

        // 1. Built-in STL templates
        if let Some(stl_ty) = self.try_instantiate_stl_template(base_name, args, call_span) {
            return stl_ty;
        }

        // 2. Alias template
        if let Some(at) = self.alias_templates.get(base_name).cloned() {
            let mut subst = BTreeMap::new();
            for (i, p) in at.params.iter().enumerate() {
                match p {
                    TemplateParam::Type { name, default, .. } => {
                        // Defaults may reference earlier parameter names
                        // ([temp.param]): resolve under the prefix mapping.
                        let val = match args.get(i).cloned() {
                            Some(v) => Some(v),
                            None => default.as_ref().map(|d| {
                                let prev =
                                    std::mem::replace(&mut self.current_tsubst, subst.clone());
                                let tv = TemplateArgVal::Type(self.resolve_type(d));
                                self.current_tsubst = prev;
                                tv
                            }),
                        };
                        if let Some(v) = val {
                            subst.insert(name.clone(), v);
                        }
                    }
                    TemplateParam::NonType { name, default, .. } => {
                        let val = args.get(i).cloned().or_else(|| {
                            default
                                .as_ref()
                                .and_then(|e| self.eval_const_expr(e))
                                .and_then(|c| c.as_i64())
                                .map(TemplateArgVal::Int)
                        });
                        if let Some(v) = val {
                            subst.insert(name.clone(), v);
                        }
                    }
                }
            }
            let prev = std::mem::replace(&mut self.current_tsubst, subst);
            let res = self.resolve_type(&at.target);
            self.current_tsubst = prev;
            return res;
        }

        // 3. User class template (primary + explicit full + partial specializations!)
        let Some(defs) = self.class_templates.get(base_name).cloned() else {
            self.emit_error(
                "E-CPP-BIND",
                call_span.clone(),
                format!("undeclared class template '{base_name}'"),
                "define or #include the template before instantiating it",
            );
            return CppType::Error;
        };

        // Depth check (SPEC-CPP-001: hard cap 64 -> E-CPP-TEMPLATE-DEPTH!)
        if self.inst_stack.len() >= MAX_TEMPLATE_DEPTH {
            self.template_depth_hit = true;
            self.emit_error(
                "E-CPP-TEMPLATE-DEPTH",
                call_span.clone(),
                format!(
                    "template instantiation depth exceeded limit ({MAX_TEMPLATE_DEPTH}) while instantiating '{base_name}<{}>'",
                    args.iter().map(TemplateArgVal::display).collect::<Vec<_>>().join(", ")
                ),
                "add a base specialization or reduce recursive template depth",
            );
            return CppType::Error;
        }

        // Fill trailing defaults from primary template so canonical instantiated name is normalized
        let primary = defs
            .iter()
            .find(|d| d.decl.partial_spec_args.is_none())
            .or_else(|| defs.first())
            .expect("template def");
        let mut full_args = args.to_vec();
        if full_args.len() < primary.decl.template_params.len() {
            // Defaults may reference earlier parameter names ([temp.param]):
            // seed the substitution map with the explicit prefix, extending it
            // as each defaulted parameter is resolved.
            let mut prefix: BTreeMap<String, TemplateArgVal> = BTreeMap::new();
            for (i, p) in primary.decl.template_params.iter().enumerate() {
                if i >= full_args.len() {
                    break;
                }
                let name = match p {
                    TemplateParam::Type { name, .. } => name.clone(),
                    TemplateParam::NonType { name, .. } => name.clone(),
                };
                prefix.insert(name, full_args[i].clone());
            }
            let prev = std::mem::replace(&mut self.current_tsubst, prefix);
            for p in &primary.decl.template_params[full_args.len()..] {
                match p {
                    TemplateParam::Type {
                        name,
                        default: Some(dty),
                        ..
                    } => {
                        let v = TemplateArgVal::Type(self.resolve_type(dty));
                        self.current_tsubst.insert(name.clone(), v.clone());
                        full_args.push(v);
                    }
                    TemplateParam::NonType {
                        name,
                        default: Some(de),
                        ..
                    } => {
                        let v = self
                            .eval_const_expr(de)
                            .and_then(|c| c.as_i64())
                            .unwrap_or(0);
                        self.current_tsubst
                            .insert(name.clone(), TemplateArgVal::Int(v));
                        full_args.push(TemplateArgVal::Int(v));
                    }
                    _ => break,
                }
            }
            self.current_tsubst = prev;
        }

        let args_disp = full_args
            .iter()
            .map(TemplateArgVal::display)
            .collect::<Vec<_>>()
            .join(", ");
        let inst_name = format!("{base_name}<{args_disp}>");
        if self.instantiated_classes.contains(&inst_name) {
            return CppType::Class(inst_name);
        }

        // Select best matching template: (1) explicit full spec, (2) most-specific partial spec, (3) primary!
        let mut chosen: Option<(usize, &ClassTemplateDef, BTreeMap<String, TemplateArgVal>)> = None;
        for def in &defs {
            if let Some(ref pat_args) = def.decl.partial_spec_args {
                if let Some((score, bindings)) =
                    self.match_template_spec(&def.decl.template_params, pat_args, &full_args)
                {
                    let is_full = def.decl.template_params.is_empty();
                    let rank = if is_full { usize::MAX } else { score + 1 };
                    if chosen.as_ref().is_none_or(|(best_r, _, _)| rank > *best_r) {
                        chosen = Some((rank, def, bindings));
                    }
                }
            } else if chosen.is_none() {
                let mut bindings = BTreeMap::new();
                for (i, p) in def.decl.template_params.iter().enumerate() {
                    if let Some(val) = full_args.get(i) {
                        let pname = match p {
                            TemplateParam::Type { name, .. }
                            | TemplateParam::NonType { name, .. } => name.clone(),
                        };
                        bindings.insert(pname, val.clone());
                    }
                }
                chosen = Some((0, def, bindings));
            }
        }

        let Some((_, chosen_def, mut bindings)) = chosen else {
            self.emit_error(
                "E-CPP-TEMPLATE-INST",
                call_span.clone(),
                format!("no matching template specialization for '{inst_name}'"),
                "check template argument count and types",
            );
            return CppType::Error;
        };

        // C++ [temp.local]: the injected-class-name — a bare `S` inside the
        // definition of `S<T>` itself — names the current specialization.
        // Seed the binding map so member signatures resolve `S&` to
        // `S<int>&` at registration time instead of falling to E-CPP-BIND.
        let simple = base_name.rsplit("::").next().unwrap_or(base_name);
        bindings
            .entry(simple.to_owned())
            .or_insert_with(|| TemplateArgVal::Type(CppType::Class(inst_name.clone())));

        self.instantiated_classes.insert(inst_name.clone());
        self.inst_stack.push(InstFrame {
            label: inst_name.clone(),
            call_span: call_span.clone(),
            def_span: chosen_def.decl.span.clone(),
        });
        let prev_ns = std::mem::replace(&mut self.current_ns, chosen_def.namespace.clone());
        let mut concrete_decl = chosen_def.decl.clone();
        concrete_decl.template_params.clear();
        concrete_decl.partial_spec_args = None;
        self.register_concrete_class(&inst_name, &concrete_decl, &bindings);
        self.current_ns = prev_ns;
        self.inst_stack.pop();

        CppType::Class(inst_name)
    }

    fn match_template_spec(
        &mut self,
        tparams: &[TemplateParam],
        pat_args: &[TemplateArg],
        concrete_args: &[TemplateArgVal],
    ) -> Option<(usize, BTreeMap<String, TemplateArgVal>)> {
        if pat_args.len() != concrete_args.len() {
            return None;
        }
        let param_names: BTreeSet<&str> = tparams
            .iter()
            .map(|p| match p {
                TemplateParam::Type { name, .. } | TemplateParam::NonType { name, .. } => {
                    name.as_str()
                }
            })
            .collect();
        let mut bindings = BTreeMap::new();
        let mut score = 0_usize;
        for (pat, conc) in pat_args.iter().zip(concrete_args) {
            score += self.match_single_template_arg(&param_names, pat, conc, &mut bindings)?;
        }
        Some((score, bindings))
    }

    fn match_single_template_arg(
        &mut self,
        param_names: &BTreeSet<&str>,
        pat: &TemplateArg,
        conc: &TemplateArgVal,
        bindings: &mut BTreeMap<String, TemplateArgVal>,
    ) -> Option<usize> {
        match (pat, conc) {
            (TemplateArg::Type(pte), TemplateArgVal::Type(cty)) => {
                self.match_type_pattern(param_names, pte, cty, bindings)
            }
            (TemplateArg::Expr(pe), TemplateArgVal::Int(cv)) => {
                if let ExprKind::Ident(qn) = &pe.kind {
                    if !qn.global && qn.segments.len() == 1 {
                        let nm = &qn.segments[0].name;
                        if param_names.contains(nm.as_str()) {
                            if let Some(prev) = bindings.get(nm) {
                                return match prev {
                                    TemplateArgVal::Int(pv) if pv == cv => Some(2),
                                    _ => None,
                                };
                            }
                            bindings.insert(nm.clone(), TemplateArgVal::Int(*cv));
                            return Some(0);
                        }
                    }
                }
                let pval = self.eval_const_expr(pe)?.as_i64()?;
                if pval == *cv { Some(3) } else { None }
            }
            _ => None,
        }
    }
}

// --- match_type_pattern ---
impl<'a> Sema<'a> {
    fn match_type_pattern(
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

    fn try_instantiate_stl_template(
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

// --- max_template_depth ---
pub const MAX_TEMPLATE_DEPTH: usize = 64;

const MAX_CONSTEXPR_STEPS: usize = 2048;

#[derive(Debug, Clone)]
pub enum TemplateArgVal {
    Type(CppType),
    Int(i64),
}

impl TemplateArgVal {
    pub fn display(&self) -> String {
        match self {
            Self::Type(t) => t.display(),
            Self::Int(v) => v.to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct InstFrame {
    pub label: String,
    pub call_span: Span,
    pub def_span: Span,
}

#[derive(Debug, Clone)]
pub struct ClassTemplateDef {
    pub namespace: Vec<String>,
    pub decl: ClassDecl,
}

#[derive(Debug, Clone)]
pub struct FuncTemplateDef {
    pub namespace: Vec<String>,
    pub owner_class: Option<String>,
    pub decl: FuncDecl,
}

#[derive(Debug, Clone)]
pub struct AliasTemplateDef {
    pub namespace: Vec<String>,
    pub name: String,
    pub params: Vec<TemplateParam>,
    pub target: TypeExpr,
}

/// A queued free-function body: (qualified name, overload idx, namespace, template subst).
pub type PendingFreeBody = (String, usize, Vec<String>, BTreeMap<String, TemplateArgVal>);

/// A generic (auto-parameter) lambda whose body is re-checked per call-site
/// with concrete argument types (monomorphized like a template).
#[derive(Debug, Clone)]
pub struct GenericLambdaDef {
    pub captures: Vec<(String, CppType, bool)>,
    pub params: Vec<super::ast::ParamDecl>,
    pub ret_type: Option<TypeExpr>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FreeFuncInfo {
    pub qualified_name: String,
    pub simple_name: String,
    pub namespace: Vec<String>,
    pub op_kind: Option<OpKind>,
    pub params: Vec<CppType>,
    pub param_names: Vec<Option<String>>,
    pub param_maybe_unused: Vec<bool>,
    pub param_spans: Vec<Span>,
    pub min_args: usize,
    pub default_args: Vec<Option<Expr>>,
    pub ret_type: CppType,
    pub mangled: String,
    pub display_sig: String,
    pub is_defined: bool,
    pub is_inline: bool,
    pub is_static: bool,
    pub is_constexpr: bool,
    pub is_deleted: bool,
    pub is_extern_c: bool,
    pub is_public: bool,
    pub body_ast: Option<FuncDecl>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct GlobalVarInfo {
    pub qualified_name: String,
    pub ty: CppType,
    pub raw_init: Option<crate::ast::VarInit>,
    pub init_expr: Option<crate::types::CheckedExpr>,
    pub is_const: bool,
    pub is_constexpr: bool,
    pub const_val: Option<ConstVal>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConstVal {
    Int(i64),
    UInt(u64),
    Float(f64),
    Bool(bool),
}

impl ConstVal {
    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            Self::Int(v) => Some(v),
            Self::UInt(v) => Some(v as i64),
            Self::Bool(b) => Some(i64::from(b)),
            Self::Float(_) => None,
        }
    }

    pub fn as_bool(&self) -> bool {
        match *self {
            Self::Bool(b) => b,
            Self::Int(v) => v != 0,
            Self::UInt(v) => v != 0,
            Self::Float(f) => f != 0.0,
        }
    }
}

pub struct PendingMethodBody {
    pub class_name: String,
    pub method_idx: usize,
    pub decl: FuncDecl,
    pub namespace: Vec<String>,
    pub tsubst: BTreeMap<String, TemplateArgVal>,
}

pub struct Sema<'a> {
    pub file: &'a str,
    pub bag: &'a mut DiagnosticBag,
    pub classes: BTreeMap<String, ClassInfo>,
    pub enums: BTreeMap<String, EnumInfo>,
    pub enum_consts: BTreeMap<String, (String, i64)>, // qualified or unscoped -> (enum_name, val)
    pub type_aliases: BTreeMap<String, CppType>,
    pub class_member_aliases: BTreeMap<String, CppType>, // "Class::alias" -> resolved type
    pub alias_templates: BTreeMap<String, AliasTemplateDef>,
    pub class_templates: BTreeMap<String, Vec<ClassTemplateDef>>, // primary + partial + full specs
    pub func_templates: BTreeMap<String, Vec<FuncTemplateDef>>,
    pub free_funcs: BTreeMap<String, Vec<FreeFuncInfo>>, // qualified_name -> overloads
    pub free_funcs_by_mangled: BTreeMap<String, (String, usize)>,
    pub global_vars: BTreeMap<String, GlobalVarInfo>,
    pub static_class_consts: BTreeMap<(String, String), ConstVal>,
    pub using_namespaces: Vec<Vec<String>>,
    pub using_decls: BTreeMap<String, String>, // short_name -> qualified_name
    pub checked_funcs: Vec<CheckedFunc>,
    pub checked_func_mangled: BTreeSet<String>,
    pub checked_lambdas: Vec<CheckedLambda>,
    pub pending_method_bodies: Vec<PendingMethodBody>,
    pub pending_free_bodies: Vec<PendingFreeBody>,
    pub current_ns: Vec<String>,
    pub current_class: Option<String>,
    pub current_tsubst: BTreeMap<String, TemplateArgVal>,
    pub inst_stack: Vec<InstFrame>,
    pub template_depth_hit: bool, // set once E-CPP-TEMPLATE-DEPTH fires; suppresses unwind cascade
    pub instantiated_classes: BTreeSet<String>,
    /// [temp.local] injected-class-name memo: one Class resolution per
    /// (bare name, current specialization) pair — keeps the body re-check
    /// fixpoint from re-entering resolve cycles on the same pair.
    pub icn_memo: BTreeSet<(String, String)>,
    pub instantiated_fn_templates: BTreeMap<String, String>, // key -> mangled
    pub generic_lambdas: BTreeMap<usize, GenericLambdaDef>,
    pub generic_lambda_inst: BTreeMap<String, usize>, // "id:t1,t2" -> instantiated lambda id
    pub next_lambda_id: usize,
    pub next_anon_ns_id: usize,
    pub in_anon_ns: bool,
    pub active_ns_stack: Vec<Vec<String>>,
    /// R2-01/R2-02 gates fire only during the single top-level item walk:
    /// Stmt::LocalItem replays collect_item on function-local items whose
    /// trailing variables arrive as Item::GlobalVar, and that replay must
    /// not re-trigger the file-scope verdicts.
    pub collecting_toplevel: bool,
}

pub fn check_unit(file: &str, tu: &TranslationUnit, bag: &mut DiagnosticBag) -> CheckedUnit {
    let mut sema = Sema::new(file, bag);
    sema.register_builtin_stl();
    sema.collecting_toplevel = true;
    sema.collect_items(&tu.items);
    sema.collecting_toplevel = false;
    super::check::check_all_bodies(&mut sema);
    super::check::check_global_inits(&mut sema);
    sema.into_checked_unit()
}

impl<'a> Sema<'a> {
    fn new(file: &'a str, bag: &'a mut DiagnosticBag) -> Self {
        Self {
            file,
            bag,
            classes: BTreeMap::new(),
            enums: BTreeMap::new(),
            enum_consts: BTreeMap::new(),
            type_aliases: BTreeMap::new(),
            alias_templates: BTreeMap::new(),
            class_templates: BTreeMap::new(),
            func_templates: BTreeMap::new(),
            free_funcs: BTreeMap::new(),
            free_funcs_by_mangled: BTreeMap::new(),
            global_vars: BTreeMap::new(),
            static_class_consts: BTreeMap::new(),
            using_namespaces: Vec::new(),
            using_decls: BTreeMap::new(),
            checked_funcs: Vec::new(),
            checked_func_mangled: BTreeSet::new(),
            checked_lambdas: Vec::new(),
            pending_method_bodies: Vec::new(),
            pending_free_bodies: Vec::new(),
            current_ns: Vec::new(),
            current_class: None,
            current_tsubst: BTreeMap::new(),
            inst_stack: Vec::new(),
            template_depth_hit: false,
            instantiated_classes: BTreeSet::new(),
            icn_memo: BTreeSet::new(),
            class_member_aliases: BTreeMap::new(),
            instantiated_fn_templates: BTreeMap::new(),
            generic_lambdas: BTreeMap::new(),
            generic_lambda_inst: BTreeMap::new(),
            next_lambda_id: 0,
            next_anon_ns_id: 0,
            in_anon_ns: false,
            active_ns_stack: Vec::new(),
            collecting_toplevel: false,
        }
    }

    pub fn into_checked_unit(self) -> CheckedUnit {
        let mut extern_fns = BTreeMap::new();
        for overloads in self.free_funcs.values() {
            for f in overloads {
                extern_fns.insert(f.mangled.clone(), (f.params.clone(), f.ret_type.clone()));
            }
        }
        CheckedUnit {
            file: self.file.to_owned(),
            classes: self.classes,
            enums: self.enums,
            functions: self.checked_funcs,
            lambdas: self.checked_lambdas,
            // Namespace-scope globals for the lower lane's per-entry cell
            // materialization (see lower_function.rs). Initializers are None
            // for now: global init expressions need a checker pass of their
            // own before they can lower (layer 2 of N-37).
            static_vars: self
                .global_vars
                .iter()
                .map(|(n, gv)| (n.clone(), (gv.ty.clone(), gv.init_expr.clone())))
                .collect(),
            extern_fns,
        }
    }

    pub fn span_of(&self, sp: &Span) -> SourceSpan {
        SourceSpan {
            file: self.file.to_owned(),
            start: sp.start,
            end: sp.end,
        }
    }

    pub fn emit_error(
        &mut self,
        code: &str,
        span: Span,
        msg: impl Into<String>,
        help: impl Into<String>,
    ) {
        self.emit_error_with_related(code, span, msg, help, Vec::new());
    }
}

// --- register_concrete_class ---
/// Accumulators for one concrete-class registration pass.
#[derive(Default)]
struct ClassRegistration {
    all_ancestors: BTreeSet<String>,
    friends: BTreeSet<String>,
    bases: Vec<BaseSubobject>,
    is_polymorphic: bool,
    has_own_vptr: bool,
    vtable: Vec<VTableSlot>,
    next_field_idx: usize,
    fields: Vec<FieldInfo>,
    methods: Vec<MethodInfo>,
    abstract_methods: Vec<(String, Span)>,
    has_user_ctor: bool,
    has_user_dtor: bool,
    dtor_mangled: Option<String>,
    needs_dtor: bool,
}

impl<'a> Sema<'a> {
    /// Registers a concrete class definition: shell, bases, fields, methods,
    /// vtables, synthesized special members, then the completed record.
    pub fn register_concrete_class(
        &mut self,
        qname: &str,
        cd: &ClassDecl,
        tsubst: &BTreeMap<String, TemplateArgVal>,
    ) {
        let Some(all_ancestors) = self.begin_class_registration(qname, cd) else {
            return;
        };

        let prev_class = self.current_class.replace(qname.to_owned());
        let prev_tsubst = std::mem::replace(&mut self.current_tsubst, tsubst.clone());

        let mut reg = ClassRegistration {
            all_ancestors,
            ..ClassRegistration::default()
        };
        self.collect_nested_members(cd, &mut reg);
        self.collect_member_type_aliases(qname, cd);
        self.collect_class_bases(cd, &mut reg);
        self.collect_class_fields(qname, cd, &mut reg);
        self.collect_class_methods(qname, cd, tsubst, &mut reg);
        self.collect_abstract_methods(&mut reg);
        self.synthesize_dtor(qname, cd, tsubst, &mut reg);
        self.synthesize_ctor(qname, cd, tsubst, &mut reg);
        self.insert_class(qname, cd, reg);
        self.apply_default_field_inits(qname, cd);

        self.current_class = prev_class;
        self.current_tsubst = prev_tsubst;
    }

    /// Registers member type aliases (`using X = ...;` / `typedef ... X;`) declared in
    /// the class body so dependent spellings `C::char_type` resolve after substitution
    /// (C++ [class.mem]/[dcl.typedef]).
    fn collect_member_type_aliases(&mut self, qname: &str, cd: &ClassDecl) {
        for m in &cd.members {
            if let ClassMember::NestedItem { item, .. } = m {
                match item.as_ref() {
                    Item::UsingAlias {
                        name,
                        template_params,
                        target,
                        ..
                    } => {
                        // Member alias *templates* register into the alias-template
                        // table (keyed `Class::name`) so use sites like `W::fa<int>`
                        // instantiate through the same path as namespace-level
                        // alias templates; plain aliases resolve eagerly.
                        if !template_params.is_empty() {
                            self.alias_templates.insert(
                                format!("{qname}::{name}"),
                                AliasTemplateDef {
                                    namespace: self.current_ns.clone(),
                                    name: name.clone(),
                                    params: template_params.clone(),
                                    target: target.clone(),
                                },
                            );
                        } else {
                            let ty = self.resolve_type(target);
                            self.class_member_aliases
                                .insert(format!("{qname}::{name}"), ty);
                        }
                    }
                    Item::Typedef { name, target, .. } => {
                        let ty = self.resolve_type(target);
                        self.class_member_aliases
                            .insert(format!("{qname}::{name}"), ty);
                    }
                    _ => {}
                }
            }
        }
    }
}

// --- bases ---
impl<'a> Sema<'a> {
    /// Resolves base classes, inherits their vtables and ancestor sets, and
    /// reserves field slots for base subobjects (including the own vptr slot).
    fn collect_class_bases(&mut self, cd: &ClassDecl, reg: &mut ClassRegistration) {
        for bspec in &cd.bases {
            if bspec.is_virtual {
                self.emit_unsupported(
                    bspec.span.clone(),
                    "virtual_base_inheritance",
                    "virtual base inheritance (diamond virtual base layout) is outside deterministic VM scope",
                );
                continue;
            }
            let bty = self.resolve_type(&bspec.ty);
            let CppType::Class(bname) = bty else {
                self.emit_error(
                    "E-CPP-BIND",
                    bspec.span.clone(),
                    format!("base specifier '{}' does not name a class", bty.display()),
                    "inherit only from a defined class or struct",
                );
                continue;
            };
            // Implicit base-class template instantiation ([temp.inst]):
            // inheriting `detail::buffer<T>` must register
            // `detail::buffer<char>` so derived-class member lookup walks
            // into the instantiated base.
            if !self.classes.contains_key(&bname) {
                if let crate::ast::TypeExprKind::Named(ref tqn) = bspec.ty.kind {
                    if let Some(seg) = tqn.segments.last() {
                        if !seg.template_args.is_empty() {
                            let mut parts = tqn.segments[..tqn.segments.len() - 1]
                                .iter()
                                .map(|x| x.name.clone())
                                .collect::<Vec<_>>();
                            parts.push(seg.name.clone());
                            let base_path = parts.join("::");
                            let mut rargs = Vec::with_capacity(seg.template_args.len());
                            for a in &seg.template_args {
                                match a {
                                    crate::ast::TemplateArg::Type(t) => {
                                        rargs.push(self.resolve_template_arg(t));
                                    }
                                    crate::ast::TemplateArg::Expr(e) => {
                                        let v = self
                                            .eval_const_expr(e)
                                            .and_then(|c| c.as_i64())
                                            .unwrap_or(0);
                                        rargs.push(TemplateArgVal::Int(v));
                                    }
                                }
                            }
                            let _ = self.instantiate_class_or_alias_template(
                                &base_path,
                                &rargs,
                                &bspec.span,
                            );
                        }
                    }
                }
            }
            if let Some(binfo) = self.classes.get(&bname).cloned() {
                if binfo.is_final {
                    self.emit_error_with_related(
                        "E-CPP-FINAL-OVERRIDE",
                        bspec.span.clone(),
                        format!("cannot inherit from `final` class '{bname}'"),
                        "remove `final` from the base class or avoid inheriting from it",
                        vec![RelatedSpan::new(
                            self.file.to_owned(),
                            binfo.span.start,
                            binfo.span.end,
                            format!("'{bname}' declared `final` here"),
                        )],
                    );
                }
                for anc in &binfo.all_ancestors {
                    reg.all_ancestors.insert(anc.clone());
                }
                if binfo.is_polymorphic {
                    reg.is_polymorphic = true;
                }
                let b_vslots = binfo.vtable.clone();
                if reg.bases.is_empty() && binfo.is_polymorphic {
                    reg.vtable = b_vslots.clone();
                }
                reg.bases.push(BaseSubobject {
                    base_class: bname,
                    access: bspec.access,
                    field_idx: reg.next_field_idx,
                    byte_offset: 0,
                    vtable_slots: b_vslots,
                });
                reg.next_field_idx += 1;
            } else {
                self.emit_error(
                    "E-CPP-BIND",
                    bspec.span.clone(),
                    format!("base class '{bname}' is not defined"),
                    "define the base class before inheriting from it",
                );
            }
        }

        // Check if this class declares any virtual methods of its own
        let has_declared_virtual = cd.members.iter().any(|m| {
            matches!(
                m,
                ClassMember::Method { func, .. } if func.is_virtual || func.is_pure_virtual
            )
        });
        if has_declared_virtual {
            reg.is_polymorphic = true;
        }
        let primary_base_has_vptr = reg
            .bases
            .first()
            .and_then(|b| self.classes.get(&b.base_class))
            .is_some_and(|bi| bi.is_polymorphic);
        let has_own_vptr = reg.is_polymorphic && !primary_base_has_vptr;
        if has_own_vptr {
            // Reserve field 0 for `__vptr` and shift base subobject indices by +1!
            for b in &mut reg.bases {
                b.field_idx += 1;
            }
            reg.next_field_idx += 1;
        }
        reg.has_own_vptr = has_own_vptr;
    }
}

// --- enter ---
impl<'a> Sema<'a> {
    /// Handles the forward-declaration shortcut, the complete-redefinition
    /// diagnostic and the early incomplete shell insert. Returns the ancestor
    /// set when the class still has to be registered, or None when this pass is
    /// already complete.
    fn begin_class_registration(
        &mut self,
        qname: &str,
        cd: &ClassDecl,
    ) -> Option<BTreeSet<String>> {
        let mut all_ancestors = BTreeSet::new();
        all_ancestors.insert(qname.to_owned());
        if cd.is_forward_decl {
            if !self.classes.contains_key(qname) {
                self.classes.insert(
                    qname.to_owned(),
                    incomplete_class_info(qname, cd, &all_ancestors),
                );
            }
            return None;
        }
        if let Some(existing) = self.classes.get(qname) {
            if existing.is_complete {
                self.emit_error_with_related(
                    "E-CPP-REDEF",
                    cd.name_span.clone(),
                    format!("redefinition of class '{qname}'"),
                    "remove the duplicate class definition",
                    vec![RelatedSpan::new(
                        self.file.to_owned(),
                        existing.span.start,
                        existing.span.end,
                        format!("previous definition of '{qname}' here"),
                    )],
                );
                return None;
            }
        }
        // Insert the shell early so self-referential pointers such as
        // Node* next; can resolve while the class is still incomplete.
        self.classes.insert(
            qname.to_owned(),
            incomplete_class_info(qname, cd, &all_ancestors),
        );
        Some(all_ancestors)
    }

    /// Collects friend declarations and registers nested items before fields
    /// and methods, so both can reference them.
    fn collect_nested_members(&mut self, cd: &ClassDecl, reg: &mut ClassRegistration) {
        for m in &cd.members {
            match m {
                ClassMember::Friend { class_name, .. } => {
                    reg.friends.insert(class_name.clone());
                    reg.friends.insert(self.qualify(class_name));
                }
                // Friend function: register as a free function of the ENCLOSING
                // namespace (no class-name push), giving it namespace-level
                // visibility for unqualified calls ([namespace.memdef]p3).
                ClassMember::FriendFunction { func, .. } => {
                    // The friend function may access this class's private
                    // members: grant it in the access-control friend set…
                    match &func.name {
                        crate::ast::FuncName::Ident(simple) => {
                            reg.friends.insert(simple.clone());
                            reg.friends.insert(self.qualify(simple));
                        }
                        // Operator friends register under the same decorated
                        // key register_free_function derives for them.
                        crate::ast::FuncName::Operator(op) => {
                            let key = format!("operator{op:?}");
                            reg.friends.insert(key.clone());
                            reg.friends.insert(self.qualify(&key));
                        }
                        _ => {}
                    }
                    // …and check its body with the class context active, so
                    // `cur == owner_class` grants private access ([class.friend]p5
                    // approximation: friends are checked as if inside the class).
                    let item = crate::ast::Item::Function(func.clone());
                    let prev_class = self.current_class.take();
                    self.current_class = Some(cd.name.clone());
                    self.collect_item(&item);
                    self.current_class = prev_class;
                }
                ClassMember::NestedItem { item, .. } => {
                    self.current_ns.push(cd.name.clone());
                    self.collect_item(item);
                    self.current_ns.pop();
                }
                _ => {}
            }
        }
    }
}

/// Builds the incomplete ClassInfo shell shared by forward declarations and
/// the early insert of a concrete class.
fn incomplete_class_info(
    qname: &str,
    cd: &ClassDecl,
    all_ancestors: &BTreeSet<String>,
) -> ClassInfo {
    ClassInfo {
        qualified_name: qname.to_owned(),
        is_final: cd.is_final,
        is_complete: false,
        stl_kind: None,
        bases: Vec::new(),
        all_ancestors: all_ancestors.clone(),
        fields: Vec::new(),
        methods: Vec::new(),
        friends: BTreeSet::new(),
        is_polymorphic: false,
        has_own_vptr: false,
        vtable: Vec::new(),
        needs_dtor: false,
        dtor_mangled: None,
        abstract_methods: Vec::new(),
        span: cd.span.clone(),
    }
}

// --- fields ---
impl<'a> Sema<'a> {
    /// Collects instance fields and static constexpr constants.
    fn collect_class_fields(&mut self, qname: &str, cd: &ClassDecl, reg: &mut ClassRegistration) {
        let mut seen_fields = BTreeSet::new();
        for m in &cd.members {
            if let ClassMember::Field { decl, access } = m {
                if !seen_fields.insert(decl.name.clone()) {
                    self.emit_error(
                        "E-CPP-REDEF",
                        decl.name_span.clone(),
                        format!("duplicate member '{}' in class '{qname}'", decl.name),
                        "rename one of the duplicate class members",
                    );
                    continue;
                }
                let fty = self.resolve_type(&decl.ty);
                if decl.is_static {
                    let cv = match &decl.init {
                        Some(VarInit::Assign(e)) => self.eval_const_expr(e),
                        Some(VarInit::Brace(es)) | Some(VarInit::Direct(es)) if es.len() == 1 => {
                            self.eval_const_expr(&es[0])
                        }
                        _ => None,
                    };
                    if let Some(v) = cv {
                        self.static_class_consts
                            .insert((qname.to_owned(), decl.name.clone()), v);
                    } else if decl.is_constexpr {
                        self.emit_error(
                            "E-CPP-CONSTEXPR",
                            decl.span.clone(),
                            format!(
                                "static constexpr member '{}::{}' is not a constant expression",
                                qname, decl.name
                            ),
                            "initialize with a compile-time constant expression",
                        );
                    }
                    continue;
                }
                let has_default = decl.init.is_some();
                let fidx = reg.next_field_idx;
                reg.next_field_idx += 1;
                reg.fields.push(FieldInfo {
                    name: decl.name.clone(),
                    ty: fty,
                    is_const: decl.ty.is_const || decl.is_constexpr,
                    is_static: false,
                    is_mutable: decl.is_mutable,
                    access: *access,
                    has_default_init: has_default,
                    default_init: None,
                    field_idx: fidx,
                    span: decl.span.clone(),
                });
            }
        }
    }
}

// --- finish ---
impl<'a> Sema<'a> {
    /// Publishes the completed class record.
    fn insert_class(&mut self, qname: &str, cd: &ClassDecl, reg: ClassRegistration) {
        self.classes.insert(
            qname.to_owned(),
            ClassInfo {
                qualified_name: qname.to_owned(),
                is_final: cd.is_final,
                is_complete: true,
                stl_kind: None,
                bases: reg.bases,
                all_ancestors: reg.all_ancestors,
                fields: reg.fields,
                methods: reg.methods,
                friends: reg.friends,
                is_polymorphic: reg.is_polymorphic,
                has_own_vptr: reg.has_own_vptr,
                vtable: reg.vtable,
                needs_dtor: reg.needs_dtor,
                dtor_mangled: reg.dtor_mangled,
                abstract_methods: reg.abstract_methods,
                span: cd.span.clone(),
            },
        );
    }

    /// Evaluates default field initializers now that the class is registered.
    fn apply_default_field_inits(&mut self, qname: &str, cd: &ClassDecl) {
        for m in &cd.members {
            if let ClassMember::Field { decl, .. } = m {
                if !decl.is_static {
                    if let Some(ref init) = decl.init {
                        let expr_opt = match init {
                            VarInit::Assign(e) => Some(e.clone()),
                            VarInit::Brace(es) | VarInit::Direct(es) if es.len() == 1 => {
                                Some(es[0].clone())
                            }
                            _ => None,
                        };
                        if let Some(expr) = expr_opt {
                            let ce = self.check_standalone_expr(&expr);
                            if let Some(ci) = self.classes.get_mut(qname) {
                                if let Some(fi) = ci.fields.iter_mut().find(|f| f.name == decl.name)
                                {
                                    fi.default_init = Some(ce);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

// --- methods ---
impl<'a> Sema<'a> {
    /// Registers every non-template member function: resolves its signature,
    /// updates the vtables, and queues its body for later lowering.
    fn collect_class_methods(
        &mut self,
        qname: &str,
        cd: &ClassDecl,
        tsubst: &BTreeMap<String, TemplateArgVal>,
        reg: &mut ClassRegistration,
    ) {
        for m in &cd.members {
            let ClassMember::Method { func, access } = m else {
                continue;
            };
            if self.register_method_template(qname, func) {
                continue;
            }
            let sig = self.class_method_signature(cd, qname, func);
            if sig.is_ctor {
                reg.has_user_ctor = true;
            }
            if sig.is_dtor {
                reg.has_user_dtor = true;
            }
            let (is_virtual, vtable_slot) =
                self.resolve_method_vtable(qname, func, &sig, &mut reg.vtable, &mut reg.bases);
            if sig.is_dtor {
                reg.dtor_mangled = Some(sig.mangled.clone());
            }
            let midx = reg.methods.len();
            let has_body = matches!(func.body, FuncBody::Block(_) | FuncBody::Defaulted);
            reg.methods.push(MethodInfo {
                name: sig.mname,
                op_kind: sig.op_kind,
                is_ctor: sig.is_ctor,
                is_dtor: sig.is_dtor,
                is_static: func.is_static,
                is_const: func.is_const,
                is_virtual,
                is_pure_virtual: func.is_pure_virtual,
                is_final: func.is_final,
                is_deleted: matches!(func.body, FuncBody::Deleted),
                is_defaulted: matches!(func.body, FuncBody::Defaulted),
                is_explicit: func.is_explicit,
                is_inline: func.is_inline,
                access: *access,
                params: sig.param_types,
                min_args: sig.min_args,
                default_args: Vec::new(),
                ret_type: sig.ret_type,
                mangled: sig.mangled.clone(),
                display_sig: sig.display_sig,
                vtable_slot,
                owner_class: qname.to_owned(),
                span: func.span.clone(),
            });

            if has_body {
                self.pending_method_bodies.push(PendingMethodBody {
                    class_name: qname.to_owned(),
                    method_idx: midx,
                    decl: func.clone(),
                    namespace: self.current_ns.clone(),
                    tsubst: tsubst.clone(),
                });
            }
        }
    }

    /// Queues a member function template instead of registering a concrete
    /// method. Returns true when the member was a template.
    fn register_method_template(&mut self, qname: &str, func: &FuncDecl) -> bool {
        if func.template_params.is_empty() {
            return false;
        }
        let mname = match &func.name {
            FuncName::Ident(n) => format!("{qname}::{n}"),
            _ => format!("{qname}::__op"),
        };
        self.func_templates
            .entry(mname)
            .or_default()
            .push(FuncTemplateDef {
                namespace: self.current_ns.clone(),
                owner_class: Some(qname.to_owned()),
                decl: func.clone(),
            });
        true
    }
}

// --- signature ---
/// The resolved signature pieces for one class method, shared by the method
/// collector and the vtable resolver.
struct MethodSig {
    mname: String,
    op_kind: Option<OpKind>,
    is_ctor: bool,
    is_dtor: bool,
    param_types: Vec<CppType>,
    min_args: usize,
    ret_type: CppType,
    mangled: String,
    display_sig: String,
}

impl<'a> Sema<'a> {
    /// Resolves the method name, parameter types, return type, mangled name and
    /// display signature for one member function declaration.
    fn class_method_signature(
        &mut self,
        cd: &ClassDecl,
        qname: &str,
        func: &FuncDecl,
    ) -> MethodSig {
        let (mname, op_kind, is_ctor, is_dtor) = match &func.name {
            FuncName::Ident(n) => (n.clone(), None, false, false),
            FuncName::Constructor(_) => ("__ctor".to_owned(), None, true, false),
            FuncName::Destructor(_) => ("__dtor".to_owned(), None, false, true),
            FuncName::Operator(op) => (format!("operator{op:?}"), Some(*op), false, false),
            FuncName::Conversion(ty) => {
                let rt = self.resolve_type(ty);
                (format!("operator {}", rt.display()), None, false, false)
            }
        };

        let mut param_types = Vec::with_capacity(func.params.len());
        let mut min_args = 0;
        for (idx, p) in func.params.iter().enumerate() {
            // Substitute class-template parameters (C=during instance registration)
            // so MethodInfo.params and the mangled name carry concrete types — the
            // body recheck substitutes too, but the LOWERER reads these slots.
            let mut ty = self.resolve_type(&p.ty);
            ty = crate::check::substitute_tparam(&ty, &self.current_tsubst);
            param_types.push(ty);
            if p.default.is_none() {
                min_args = idx + 1;
            }
        }
        let ret_type = if is_ctor || is_dtor {
            CppType::Void
        } else {
            func.return_type
                .as_ref()
                .map(|t| {
                    let mut rt = self.resolve_type(t);
                    rt = crate::check::substitute_tparam(&rt, &self.current_tsubst);
                    rt
                })
                .unwrap_or(CppType::Void)
        };
        let full_mname = format!("{qname}::{mname}");
        let mangled = mangle_function(
            &full_mname,
            &param_types,
            func.is_const,
            false,
            false,
            self.file,
        );
        let ps_disp: Vec<String> = param_types.iter().map(CppType::display).collect();
        let display_sig = if is_ctor {
            format!("{}({})", cd.name, ps_disp.join(", "))
        } else if is_dtor {
            format!("~{}()", cd.name)
        } else {
            format!(
                "{} {}::{}({}){}",
                ret_type.display(),
                cd.name,
                mname,
                ps_disp.join(", "),
                if func.is_const { " const" } else { "" }
            )
        };
        MethodSig {
            mname,
            op_kind,
            is_ctor,
            is_dtor,
            param_types,
            min_args,
            ret_type,
            mangled,
            display_sig,
        }
    }
}

// --- synth ---
impl<'a> Sema<'a> {
    /// Marks every vtable slot that still has no implementation as abstract.
    fn collect_abstract_methods(&mut self, reg: &mut ClassRegistration) {
        let mut abstract_methods = Vec::new();
        for slot in &reg.vtable {
            if slot.impl_mangled.is_none() {
                abstract_methods.push((
                    format!("{}::{}", slot.defining_class, slot.method_name),
                    slot.decl_span.clone(),
                ));
            }
        }
        for base in reg.bases.iter().skip(1) {
            for slot in &base.vtable_slots {
                if slot.impl_mangled.is_none() {
                    abstract_methods.push((
                        format!("{}::{}", slot.defining_class, slot.method_name),
                        slot.decl_span.clone(),
                    ));
                }
            }
        }
        reg.abstract_methods = abstract_methods;
    }

    /// Synthesizes an implicit destructor when one is needed and none was
    /// declared, updating the vtable slot and queueing the defaulted body.
    fn synthesize_dtor(
        &mut self,
        qname: &str,
        cd: &ClassDecl,
        tsubst: &BTreeMap<String, TemplateArgVal>,
        reg: &mut ClassRegistration,
    ) {
        let any_base_dtor = reg.bases.iter().any(|b| {
            self.classes
                .get(&b.base_class)
                .is_some_and(|bi| bi.needs_dtor)
        });
        let any_field_dtor = reg.fields.iter().any(|f| self.type_needs_dtor(&f.ty));
        let needs_dtor = reg.has_user_dtor || any_base_dtor || any_field_dtor;
        reg.needs_dtor = needs_dtor;
        if needs_dtor && reg.dtor_mangled.is_none() {
            let synth_mangled = mangle_function(
                &format!("{qname}::__dtor"),
                &[],
                false,
                false,
                false,
                self.file,
            );
            reg.dtor_mangled = Some(synth_mangled.clone());
            // Update virtual dtor slot in vtable if base had virtual dtor!
            let mut vslot = None;
            for slot in &mut reg.vtable {
                if slot.is_dtor {
                    slot.impl_mangled = Some(synth_mangled.clone());
                    vslot = Some(slot.slot_idx);
                }
            }
            let midx = reg.methods.len();
            reg.methods.push(MethodInfo {
                name: "__dtor".to_owned(),
                op_kind: None,
                is_ctor: false,
                is_dtor: true,
                is_static: false,
                is_const: false,
                is_virtual: vslot.is_some(),
                is_pure_virtual: false,
                is_final: false,
                is_deleted: false,
                is_defaulted: true,
                is_explicit: false,
                is_inline: true,
                access: Access::Public,
                params: Vec::new(),
                min_args: 0,
                default_args: Vec::new(),
                ret_type: CppType::Void,
                mangled: synth_mangled,
                display_sig: format!("~{}()", cd.name),
                vtable_slot: vslot,
                owner_class: qname.to_owned(),
                span: cd.span.clone(),
            });
            self.pending_method_bodies.push(PendingMethodBody {
                class_name: qname.to_owned(),
                method_idx: midx,
                decl: FuncDecl {
                    template_params: Vec::new(),
                    qualifier_path: Vec::new(),
                    name: FuncName::Destructor(cd.name.clone()),
                    return_type: None,
                    params: Vec::new(),
                    is_const: false,
                    is_virtual: vslot.is_some(),
                    is_override: false,
                    is_final: false,
                    is_pure_virtual: false,
                    is_static: false,
                    is_inline: true,
                    is_constexpr: false,
                    is_explicit: false,
                    is_noexcept: true,
                    is_extern_c: false,
                    ctor_inits: Vec::new(),
                    body: FuncBody::Defaulted,
                    name_span: cd.name_span.clone(),
                    span: cd.span.clone(),
                },
                namespace: self.current_ns.clone(),
                tsubst: tsubst.clone(),
            });
        }
    }

    /// Synthesizes a default constructor when the class declares none.
    fn synthesize_ctor(
        &mut self,
        qname: &str,
        cd: &ClassDecl,
        tsubst: &BTreeMap<String, TemplateArgVal>,
        reg: &mut ClassRegistration,
    ) {
        if !reg.has_user_ctor {
            let synth_ctor_mangled = mangle_function(
                &format!("{qname}::__ctor"),
                &[],
                false,
                false,
                false,
                self.file,
            );
            let midx = reg.methods.len();
            reg.methods.push(MethodInfo {
                name: "__ctor".to_owned(),
                op_kind: None,
                is_ctor: true,
                is_dtor: false,
                is_static: false,
                is_const: false,
                is_virtual: false,
                is_pure_virtual: false,
                is_final: false,
                is_deleted: false,
                is_defaulted: true,
                is_explicit: false,
                is_inline: true,
                access: Access::Public,
                params: Vec::new(),
                min_args: 0,
                default_args: Vec::new(),
                ret_type: CppType::Void,
                mangled: synth_ctor_mangled,
                display_sig: format!("{}()", cd.name),
                vtable_slot: None,
                owner_class: qname.to_owned(),
                span: cd.span.clone(),
            });
            self.pending_method_bodies.push(PendingMethodBody {
                class_name: qname.to_owned(),
                method_idx: midx,
                decl: FuncDecl {
                    template_params: Vec::new(),
                    qualifier_path: Vec::new(),
                    name: FuncName::Constructor(cd.name.clone()),
                    return_type: None,
                    params: Vec::new(),
                    is_const: false,
                    is_virtual: false,
                    is_override: false,
                    is_final: false,
                    is_pure_virtual: false,
                    is_static: false,
                    is_inline: true,
                    is_constexpr: false,
                    is_explicit: false,
                    is_noexcept: false,
                    is_extern_c: false,
                    ctor_inits: Vec::new(),
                    body: FuncBody::Defaulted,
                    name_span: cd.name_span.clone(),
                    span: cd.span.clone(),
                },
                namespace: self.current_ns.clone(),
                tsubst: tsubst.clone(),
            });
        }
    }
}

// --- vtable ---
impl<'a> Sema<'a> {
    /// Matches one method against the primary and secondary base vtables,
    /// reports final/override violations, and appends a new virtual slot when
    /// the method introduces one.
    fn resolve_method_vtable(
        &mut self,
        qname: &str,
        func: &FuncDecl,
        sig: &MethodSig,
        vtable: &mut Vec<VTableSlot>,
        bases: &mut [BaseSubobject],
    ) -> (bool, Option<usize>) {
        let is_dtor = sig.is_dtor;
        let mut vtable_slot: Option<usize> = None;
        let mut matched_base_virtual = false;
        let mut is_virtual = func.is_virtual || func.is_pure_virtual;

        // Check primary vtable
        for slot in vtable.iter_mut() {
            let matches = if is_dtor {
                slot.is_dtor
            } else {
                !slot.is_dtor
                    && slot.method_name == sig.mname
                    && slot.param_types == sig.param_types
                    && slot.is_const == func.is_const
            };
            if matches {
                matched_base_virtual = true;
                is_virtual = true;
                if slot.is_final {
                    self.emit_error_with_related(
                        "E-CPP-FINAL-OVERRIDE",
                        func.name_span.clone(),
                        format!(
                            "cannot override `final` virtual method '{}'",
                            slot.method_name
                        ),
                        "remove `final` from the base method or do not override it",
                        vec![RelatedSpan::new(
                            self.file.to_owned(),
                            slot.decl_span.start,
                            slot.decl_span.end,
                            "base `final` method declared here",
                        )],
                    );
                }
                if !func.is_pure_virtual {
                    slot.impl_mangled = Some(sig.mangled.clone());
                }
                if func.is_final {
                    slot.is_final = true;
                }
                vtable_slot = Some(slot.slot_idx);
                break;
            }
        }

        // Also update secondary base subobject vtables (for multiple interface inheritance!)
        for base in bases.iter_mut().skip(1) {
            for slot in &mut base.vtable_slots {
                let matches = if is_dtor {
                    slot.is_dtor
                } else {
                    !slot.is_dtor
                        && slot.method_name == sig.mname
                        && slot.param_types == sig.param_types
                        && slot.is_const == func.is_const
                };
                if matches {
                    matched_base_virtual = true;
                    is_virtual = true;
                    if slot.is_final {
                        self.emit_error_with_related(
                            "E-CPP-FINAL-OVERRIDE",
                            func.name_span.clone(),
                            format!(
                                "cannot override `final` virtual method '{}'",
                                slot.method_name
                            ),
                            "remove `final` from the base method or do not override it",
                            vec![RelatedSpan::new(
                                self.file.to_owned(),
                                slot.decl_span.start,
                                slot.decl_span.end,
                                "base `final` method declared here",
                            )],
                        );
                    }
                    if !func.is_pure_virtual {
                        slot.impl_mangled = Some(sig.mangled.clone());
                    }
                    if func.is_final {
                        slot.is_final = true;
                    }
                }
            }
        }

        // Check `override` mismatch!
        if func.is_override && !matched_base_virtual {
            let mut rels = Vec::new();
            for slot in vtable.iter() {
                if slot.method_name == sig.mname {
                    let bps: Vec<String> = slot.param_types.iter().map(CppType::display).collect();
                    rels.push(RelatedSpan::new(
                        self.file.to_owned(),
                        slot.decl_span.start,
                        slot.decl_span.end,
                        format!(
                            "base virtual candidate: {}::{}({}){}",
                            slot.defining_class,
                            slot.method_name,
                            bps.join(", "),
                            if slot.is_const { " const" } else { "" }
                        ),
                    ));
                }
            }
            self.emit_error_with_related(
                "E-CPP-OVERRIDE-MISMATCH",
                func.name_span.clone(),
                format!(
                    "method '{}' marked `override` does not override any base virtual method",
                    sig.mname
                ),
                "match the base virtual method's parameter types and const qualifier",
                rels,
            );
        }

        // New virtual slot if virtual and not already overriding a primary slot
        if is_virtual && vtable_slot.is_none() && !sig.is_ctor {
            let sidx = vtable.len();
            vtable.push(VTableSlot {
                slot_idx: sidx,
                method_name: sig.mname.clone(),
                is_dtor,
                param_types: sig.param_types.clone(),
                ret_type: sig.ret_type.clone(),
                is_const: func.is_const,
                defining_class: qname.to_owned(),
                impl_mangled: if func.is_pure_virtual {
                    None
                } else {
                    Some(sig.mangled.clone())
                },
                is_final: func.is_final,
                decl_span: func.name_span.clone(),
            });
            vtable_slot = Some(sidx);
        }
        (is_virtual, vtable_slot)
    }
}

// --- register_out_of_line_method ---
impl<'a> Sema<'a> {
    fn register_out_of_line_method(&mut self, fd: &FuncDecl) {
        let cname = self.qualify_segments(&fd.qualifier_path);
        let (mname, is_ctor, is_dtor) = match &fd.name {
            FuncName::Ident(n) => (n.clone(), false, false),
            FuncName::Constructor(_) => ("__ctor".to_owned(), true, false),
            FuncName::Destructor(_) => ("__dtor".to_owned(), false, true),
            FuncName::Operator(op) => (format!("operator{op:?}"), false, false),
            FuncName::Conversion(ty) => {
                let rt = self.resolve_type(ty);
                (format!("operator {}", rt.display()), false, false)
            }
        };
        let prev_class = self.current_class.replace(cname.clone());
        let param_types: Vec<CppType> =
            fd.params.iter().map(|p| self.resolve_type(&p.ty)).collect();
        self.current_class = prev_class;

        let Some(cinfo) = self.classes.get_mut(&cname) else {
            self.emit_error(
                "E-CPP-BIND",
                fd.name_span.clone(),
                format!("out-of-line definition for undeclared class '{cname}'"),
                "declare the class before defining its member functions out-of-line",
            );
            return;
        };

        let found_idx = cinfo.methods.iter().position(|m| {
            m.name == mname
                && m.is_ctor == is_ctor
                && m.is_dtor == is_dtor
                && m.params == param_types
                && m.is_const == fd.is_const
        });

        let Some(midx) = found_idx else {
            self.emit_error(
                "E-CPP-BIND",
                fd.name_span.clone(),
                format!(
                    "out-of-line definition of '{cname}::{mname}' does not match any declaration"
                ),
                "ensure parameter types and const-qualification match the class header declaration",
            );
            return;
        };

        // Out-of-line definitions in a .cpp file are non-inline public exports unless explicitly inline!
        if !fd.is_inline {
            cinfo.methods[midx].is_inline = false;
        }
        self.pending_method_bodies.push(PendingMethodBody {
            class_name: cname,
            method_idx: midx,
            decl: fd.clone(),
            namespace: self.current_ns.clone(),
            tsubst: BTreeMap::new(),
        });
    }

    fn register_free_function(&mut self, fd: &FuncDecl) {
        let (simple_name, op_kind) = match &fd.name {
            FuncName::Ident(n) => (n.clone(), None),
            FuncName::Operator(op) => (format!("operator{op:?}"), Some(*op)),
            _ => return,
        };
        let qname = self.qualify(&simple_name);
        let mut params = Vec::with_capacity(fd.params.len());
        let mut param_names = Vec::with_capacity(fd.params.len());
        let mut param_maybe_unused = Vec::with_capacity(fd.params.len());
        let mut param_spans = Vec::with_capacity(fd.params.len());
        let mut default_args = Vec::with_capacity(fd.params.len());
        let mut min_args = 0;
        for (i, p) in fd.params.iter().enumerate() {
            params.push(self.resolve_type(&p.ty));
            param_names.push(p.name.clone());
            param_maybe_unused.push(p.is_maybe_unused);
            param_spans.push(p.span.clone());
            default_args.push(p.default.clone());
            if p.default.is_none() {
                min_args = i + 1;
            }
        }
        let ret_type = fd
            .return_type
            .as_ref()
            .map(|t| self.resolve_type(t))
            .unwrap_or(CppType::Void);

        let is_internal = fd.is_static || fd.is_inline || self.in_anon_ns;
        let is_public = !is_internal || (qname == "main" && params.is_empty());
        let mangled = mangle_function(&qname, &params, false, fd.is_extern_c, false, self.file);
        let ps_disp: Vec<String> = params.iter().map(CppType::display).collect();
        let display_sig = format!(
            "{} {}({})",
            ret_type.display(),
            simple_name,
            ps_disp.join(", ")
        );
        let has_body = matches!(fd.body, FuncBody::Block(_));

        let entry = self.free_funcs.entry(qname.clone()).or_default();
        if let Some((existing_idx, existing)) = entry
            .iter_mut()
            .enumerate()
            .find(|(_, f)| f.params == params)
        {
            if existing.is_defined && has_body {
                let prev_span = existing.span.clone();
                self.emit_error_with_related(
                    "E-CPP-REDEF",
                    fd.name_span.clone(),
                    format!("redefinition of function '{display_sig}'"),
                    "remove the duplicate function definition",
                    vec![RelatedSpan::new(
                        self.file.to_owned(),
                        prev_span.start,
                        prev_span.end,
                        "previous definition here",
                    )],
                );
                return;
            }
            if has_body {
                existing.is_defined = true;
                existing.body_ast = Some(fd.clone());
                existing.param_names = param_names;
                existing.param_maybe_unused = param_maybe_unused;
                existing.param_spans = param_spans;
                existing.span = fd.span.clone();
                self.pending_free_bodies.push((
                    qname,
                    existing_idx,
                    self.current_ns.clone(),
                    BTreeMap::new(),
                ));
            }
            return;
        }

        let fidx = entry.len();
        entry.push(FreeFuncInfo {
            qualified_name: qname.clone(),
            simple_name,
            namespace: self.current_ns.clone(),
            op_kind,
            params,
            param_names,
            param_maybe_unused,
            param_spans,
            min_args,
            default_args,
            ret_type,
            mangled: mangled.clone(),
            display_sig,
            is_defined: has_body,
            is_inline: fd.is_inline,
            is_static: fd.is_static,
            is_constexpr: fd.is_constexpr,
            is_deleted: matches!(fd.body, FuncBody::Deleted),
            is_extern_c: fd.is_extern_c,
            is_public,
            body_ast: has_body.then(|| fd.clone()),
            span: fd.span.clone(),
        });
        self.free_funcs_by_mangled
            .insert(mangled, (qname.clone(), fidx));
        if has_body {
            self.pending_free_bodies
                .push((qname, fidx, self.current_ns.clone(), BTreeMap::new()));
        }
    }

    pub fn type_needs_dtor(&self, ty: &CppType) -> bool {
        match ty {
            CppType::Class(c) => self.classes.get(c).is_some_and(|ci| ci.needs_dtor),
            CppType::Array { elem, .. } => self.type_needs_dtor(elem),
            _ => false,
        }
    }

    pub fn dtor_for_type(&self, ty: &CppType) -> Option<String> {
        match ty {
            CppType::Class(c) => self.classes.get(c).and_then(|ci| ci.dtor_mangled.clone()),
            _ => None,
        }
    }

    // =========================================================================
    // Type Resolution & Class Template / Partial Specialization Monomorphizer
    // =========================================================================

    pub fn resolve_type(&mut self, te: &TypeExpr) -> CppType {
        match &te.kind {
            TypeExprKind::Void => CppType::Void,
            TypeExprKind::Bool => CppType::Bool,
            TypeExprKind::Char => CppType::Char,
            TypeExprKind::SChar => CppType::SChar,
            TypeExprKind::UChar => CppType::UChar,
            TypeExprKind::Short => CppType::Short,
            TypeExprKind::UShort => CppType::UShort,
            TypeExprKind::Int => CppType::Int,
            TypeExprKind::UInt => CppType::UInt,
            TypeExprKind::Long => CppType::Long,
            TypeExprKind::ULong => CppType::ULong,
            TypeExprKind::LongLong => CppType::LongLong,
            TypeExprKind::ULongLong => CppType::ULongLong,
            TypeExprKind::Float => CppType::Float,
            TypeExprKind::Double => CppType::Double,
            TypeExprKind::Auto => CppType::Error, // deduced by caller
            TypeExprKind::Decltype(e) => {
                if matches!(e.kind, ExprKind::Nullptr) {
                    CppType::NullptrT
                } else {
                    self.check_standalone_expr(e).ty
                }
            }
            TypeExprKind::Pointer { pointee } => {
                let inner = self.resolve_type(pointee);
                CppType::Pointer {
                    pointee: Box::new(inner),
                    is_const: pointee.is_const,
                }
            }
            TypeExprKind::LValueRef(inner) => {
                let it = self.resolve_type(inner);
                CppType::LValueRef {
                    inner: Box::new(it),
                    is_const: inner.is_const,
                }
            }
            TypeExprKind::RValueRef(inner) => {
                let it = self.resolve_type(inner);
                CppType::RValueRef {
                    inner: Box::new(it),
                    is_const: inner.is_const,
                }
            }
            TypeExprKind::Array { elem, len } => {
                let et = self.resolve_type(elem);
                let n = len
                    .as_deref()
                    .and_then(|e| self.eval_const_expr(e))
                    .and_then(|c| c.as_i64())
                    .unwrap_or(0)
                    .max(0) as u64;
                CppType::Array {
                    elem: Box::new(et),
                    len: n,
                }
            }
            TypeExprKind::FuncPtr { ret, params } => {
                let rt = self.resolve_type(ret);
                let ps = params.iter().map(|p| self.resolve_type(p)).collect();
                CppType::FuncPtr {
                    params: ps,
                    ret: Box::new(rt),
                }
            }
            TypeExprKind::Named(qn) => self.resolve_named_type(qn),
        }
    }
}

// --- resolve_named_type ---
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

// --- sema_2 ---
// ============================================================================
// Standalone expression checking (default member initializers)
// ============================================================================

impl<'a> Sema<'a> {
    /// Checks a standalone expression outside a function body (e.g., a default
    /// member initializer), producing a best-effort `CheckedExpr`.
    pub fn check_standalone_expr(&mut self, expr: &Expr) -> CheckedExpr {
        use super::ast::{BinOp, ExprKind, UnaryOp};
        match &expr.kind {
            ExprKind::IntLit { value, .. } => CheckedExpr {
                kind: CheckedExprKind::IntLit(*value as i64),
                ty: CppType::Int,
                cat: ValueCat::PRValue,
                span: expr.span.clone(),
            },
            ExprKind::FloatLit { value, .. } => CheckedExpr {
                kind: CheckedExprKind::FloatLit(*value),
                ty: CppType::Double,
                cat: ValueCat::PRValue,
                span: expr.span.clone(),
            },
            ExprKind::BoolLit(b) => CheckedExpr {
                kind: CheckedExprKind::BoolLit(*b),
                ty: CppType::Bool,
                cat: ValueCat::PRValue,
                span: expr.span.clone(),
            },
            ExprKind::CharLit(c) => CheckedExpr {
                kind: CheckedExprKind::CharLit(*c),
                ty: CppType::Char,
                cat: ValueCat::PRValue,
                span: expr.span.clone(),
            },
            ExprKind::StrLit(b) => CheckedExpr {
                kind: CheckedExprKind::StrLit(b.clone()),
                ty: CppType::Class("std::string".to_owned()),
                cat: ValueCat::PRValue,
                span: expr.span.clone(),
            },
            ExprKind::Nullptr => CheckedExpr {
                kind: CheckedExprKind::Nullptr,
                ty: CppType::NullptrT,
                cat: ValueCat::PRValue,
                span: expr.span.clone(),
            },
            ExprKind::Ident(qn) => {
                let full = qn
                    .segments
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join("::");
                if let Some(v) = self.enum_consts.get(&full).cloned() {
                    return CheckedExpr {
                        kind: CheckedExprKind::StaticConst(v.1),
                        ty: CppType::Enum(v.0),
                        cat: ValueCat::PRValue,
                        span: expr.span.clone(),
                    };
                }
                if let Some((_, v)) = self
                    .static_class_consts
                    .iter()
                    .find(|((_, m), _)| m == &full)
                {
                    let vv = v.as_i64().unwrap_or(0);
                    return CheckedExpr {
                        kind: CheckedExprKind::StaticConst(vv),
                        ty: CppType::Int,
                        cat: ValueCat::PRValue,
                        span: expr.span.clone(),
                    };
                }
                CheckedExpr {
                    kind: CheckedExprKind::IntLit(0),
                    ty: CppType::Int,
                    cat: ValueCat::PRValue,
                    span: expr.span.clone(),
                }
            }
            ExprKind::Unary { op, expr: inner } => {
                let ce = self.check_standalone_expr(inner);
                match op {
                    UnaryOp::Neg => {
                        if let CheckedExprKind::IntLit(v) = ce.kind {
                            return CheckedExpr {
                                kind: CheckedExprKind::IntLit(-v),
                                ty: ce.ty,
                                cat: ce.cat,
                                span: expr.span.clone(),
                            };
                        }
                        ce
                    }
                    UnaryOp::Pos | UnaryOp::BitNot | UnaryOp::LogNot => ce,
                    _ => ce,
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let l = self.check_standalone_expr(lhs);
                let r = self.check_standalone_expr(rhs);
                if let (CheckedExprKind::IntLit(a), CheckedExprKind::IntLit(b)) = (&l.kind, &r.kind)
                {
                    let v = match op {
                        BinOp::Add => a + b,
                        BinOp::Sub => a - b,
                        BinOp::Mul => a * b,
                        BinOp::Div if *b != 0 => a / b,
                        BinOp::Mod if *b != 0 => a % b,
                        BinOp::Div | BinOp::Mod => 0,
                        _ => 0,
                    };
                    return CheckedExpr {
                        kind: CheckedExprKind::IntLit(v),
                        ty: CppType::Int,
                        cat: ValueCat::PRValue,
                        span: expr.span.clone(),
                    };
                }
                l
            }
            ExprKind::Cast {
                target,
                expr: inner,
                ..
            } => {
                let _ = target;
                self.check_standalone_expr(inner)
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.check_standalone_expr(cond);
                if let CheckedExprKind::IntLit(v) = c.kind {
                    if v != 0 {
                        return self.check_standalone_expr(then_expr);
                    }
                    return self.check_standalone_expr(else_expr);
                }
                if let CheckedExprKind::BoolLit(b) = c.kind {
                    if b {
                        return self.check_standalone_expr(then_expr);
                    }
                    return self.check_standalone_expr(else_expr);
                }
                c
            }
            _ => CheckedExpr {
                kind: CheckedExprKind::IntLit(0),
                ty: CppType::Int,
                cat: ValueCat::PRValue,
                span: expr.span.clone(),
            },
        }
    }
}
