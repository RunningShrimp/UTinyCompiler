use super::*;

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn check_assign_target(
        &mut self,
        target: &Expr,
        val_ty: &PyType,
        val_span: &Span,
        seq_len: Option<(usize, Span)>,
    ) {
        match &target.kind {
            ExprKind::Name(name) => {
                // Check if this name is already explicitly annotated in current scope
                let existing_ann = self.cur_scope().bindings.get(name).and_then(|b| {
                    if b.annotated {
                        Some((b.ty.clone(), b.ann_span.clone()))
                    } else {
                        None
                    }
                });
                if let Some((ann_ty, ann_span)) = existing_ann {
                    if !self.proj.is_compatible(val_ty, &ann_ty) {
                        self.emit_type_error(val_span, &ann_ty, val_ty, ann_span);
                    }
                    self.mark_var_mutated(name);
                } else if self.cur_scope().globals.contains(name) {
                    if let Some(b) = self.scopes[0].bindings.get_mut(name) {
                        b.mutated = true;
                    } else {
                        self.scopes[0].bindings.insert(
                            name.clone(),
                            VarBinding {
                                ty: val_ty.clone(),
                                annotated: false,
                                decl_span: target.span.clone(),
                                ann_span: None,
                                reads: 1,
                                is_param: false,
                                is_import: false,
                                const_seq_len: None,
                                mutated: true,
                            },
                        );
                    }
                } else if self.cur_scope().nonlocals.contains(name) {
                    for idx in (1..self.scopes.len().saturating_sub(1)).rev() {
                        if let Some(b) = self.scopes[idx].bindings.get_mut(name) {
                            b.mutated = true;
                            b.reads += 1;
                            break;
                        }
                    }
                } else {
                    self.bind_var(
                        name,
                        val_ty.clone(),
                        false,
                        target.span.clone(),
                        None,
                        false,
                        false,
                        seq_len,
                    );
                }
            }
            ExprKind::Tuple(elts) | ExprKind::List(elts) => {
                for (i, e) in elts.iter().enumerate() {
                    let ety = match val_ty {
                        PyType::Tuple(ts, false) => ts.get(i).cloned().unwrap_or(PyType::Any),
                        PyType::Tuple(ts, true) => ts.first().cloned().unwrap_or(PyType::Any),
                        PyType::List(t) => (**t).clone(),
                        _ => PyType::Any,
                    };
                    self.check_assign_target(e, &ety, val_span, None);
                }
            }
            ExprKind::Starred(inner) => {
                self.check_assign_target(
                    inner,
                    &PyType::List(Box::new(PyType::Any)),
                    val_span,
                    None,
                );
            }
            ExprKind::Subscript { value, slice } => {
                // Detect unsupported `globals()[...] = ...`
                if let ExprKind::Call { func, .. } = &value.kind {
                    if matches!(&func.kind, ExprKind::Name(n) if n == "globals") {
                        self.proj.push_unsupported(
                            &self.pm.file,
                            target.span.clone(),
                            "runtime monkey-patching via `globals()[...]` is unsupported in `py3/0.1`",
                            "assign module variables directly instead of mutating `globals()`",
                        );
                    }
                }
                let cont_ty = self.check_expr(value);
                self.check_expr(slice);
                if let ExprKind::Name(n) = &value.kind {
                    self.mark_var_mutated(n);
                }
                let is_slice_assign = matches!(&slice.kind, ExprKind::Slice { .. });
                match cont_ty {
                    PyType::List(elem_ty) => {
                        if is_slice_assign {
                            // Slice assignment expects an iterable of the element type.
                            let elem = (*elem_ty).clone();
                            let iter_ty = PyType::Union(vec![
                                PyType::List(Box::new(elem.clone())),
                                PyType::Tuple(vec![elem], true),
                                PyType::Any,
                            ]);
                            if !self.proj.is_compatible(val_ty, &iter_ty) {
                                self.emit_type_error(val_span, &iter_ty, val_ty, None);
                            }
                        } else if !self.proj.is_compatible(val_ty, &elem_ty) {
                            self.emit_type_error(val_span, &elem_ty, val_ty, None);
                        }
                    }
                    PyType::Dict(_, dv_ty) if !self.proj.is_compatible(val_ty, &dv_ty) => {
                        self.emit_type_error(val_span, &dv_ty, val_ty, None);
                    }
                    _ => {}
                }
            }
            ExprKind::Attribute { value, .. } => {
                self.check_expr(value);
            }
            _ => {}
        }
    }

    pub(super) fn check_annotated_value(
        &mut self,
        val_ty: &PyType,
        val_expr: &Expr,
        ann_ty: &PyType,
        ann_span: &Span,
    ) {
        if !self.proj.is_compatible(val_ty, ann_ty) {
            self.emit_type_error(&val_expr.span, ann_ty, val_ty, Some(ann_span.clone()));
            return;
        }
        // Check literal container element types against annotated container element type
        match (&val_expr.kind, ann_ty) {
            (ExprKind::List(elts), PyType::List(elem_ann)) => {
                for e in elts {
                    let ety = self.infer_expr_quick(e);
                    if !self.proj.is_compatible(&ety, elem_ann) {
                        self.emit_type_error(&e.span, elem_ann, &ety, Some(ann_span.clone()));
                    }
                }
            }
            (ExprKind::Set(elts), PyType::Set(elem_ann)) => {
                for e in elts {
                    let ety = self.infer_expr_quick(e);
                    if !self.proj.is_compatible(&ety, elem_ann) {
                        self.emit_type_error(&e.span, elem_ann, &ety, Some(ann_span.clone()));
                    }
                }
            }
            (ExprKind::Dict { keys, values }, PyType::Dict(k_ann, v_ann)) => {
                for (ko, v) in keys.iter().zip(values) {
                    if let Some(k) = ko {
                        let kty = self.infer_expr_quick(k);
                        if !self.proj.is_compatible(&kty, k_ann) {
                            self.emit_type_error(&k.span, k_ann, &kty, Some(ann_span.clone()));
                        }
                    }
                    let vty = self.infer_expr_quick(v);
                    if !self.proj.is_compatible(&vty, v_ann) {
                        self.emit_type_error(&v.span, v_ann, &vty, Some(ann_span.clone()));
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn emit_type_error(
        &mut self,
        span: &Span,
        expected: &PyType,
        actual: &PyType,
        ann_span: Option<Span>,
    ) {
        let mut diag = Diagnostic::user_source_with_span(
            "E-PY-TYPE",
            "type_check",
            format!(
                "type mismatch: expected `{}`, found `{}`",
                expected.display(),
                actual.display()
            ),
            SourceSpan {
                file: self.pm.file.clone(),
                start: span.start,
                end: span.end,
            },
            format!(
                "provide a value compatible with `{}` or update the type annotation",
                expected.display()
            ),
        );
        diag.expected = Some(Box::new(expected.display().into()));
        diag.actual = Some(Box::new(actual.display().into()));
        if let Some(asp) = ann_span {
            diag.related.push(RelatedSpan::new(
                self.pm.file.clone(),
                asp.start,
                asp.end,
                format!("type `{}` declared here", expected.display()),
            ));
        }
        self.proj.bag.push_boxed(diag);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn bind_var(
        &mut self,
        name: &str,
        ty: PyType,
        annotated: bool,
        decl_span: Span,
        ann_span: Option<Span>,
        is_param: bool,
        is_import: bool,
        const_seq_len: Option<(usize, Span)>,
    ) {
        let scope = self.cur_scope_mut();
        if let Some(existing) = scope.bindings.get_mut(name) {
            existing.mutated = true;
            existing.const_seq_len = None;
            if annotated {
                existing.ty = ty;
                existing.annotated = true;
                existing.ann_span = ann_span;
            } else if !existing.annotated {
                existing.ty = if existing.ty == ty { ty } else { PyType::Any };
            }
        } else {
            scope.bindings.insert(
                name.to_owned(),
                VarBinding {
                    ty,
                    annotated,
                    decl_span,
                    ann_span,
                    reads: 0,
                    is_param,
                    is_import,
                    const_seq_len,
                    mutated: false,
                },
            );
        }
    }

    pub(super) fn mark_var_mutated(&mut self, name: &str) {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(b) = scope.bindings.get_mut(name) {
                b.mutated = true;
                b.const_seq_len = None;
                return;
            }
        }
    }
}
