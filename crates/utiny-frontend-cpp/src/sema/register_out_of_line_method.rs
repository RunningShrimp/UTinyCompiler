use super::*;

impl<'a> Sema<'a> {
    pub(super) fn register_out_of_line_method(&mut self, fd: &FuncDecl) {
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

    pub(super) fn register_free_function(&mut self, fd: &FuncDecl) {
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
