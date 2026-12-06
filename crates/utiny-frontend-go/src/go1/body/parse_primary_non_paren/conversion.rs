use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn primary_template_conversion(
        &mut self,
        tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let text = tok.text;
        let target = self.parse_generic_type_instantiation(text, span.clone())?;
        if self.cursor.consume("{") {
            return self.parse_struct_literal(target, span);
        }
        self.cursor.expect("(")?;
        let inner = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        self.check_conversion(target, inner, span.start..end)
    }

    pub(super) fn primary_named_conversion(
        &mut self,
        tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let text = tok.text;
        let target = self.env.lookup_type(text).unwrap();
        if self.cursor.consume("{") {
            return self.parse_struct_literal(target, span);
        }
        self.cursor.expect("(")?;
        let inner = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        self.check_conversion(target, inner, span.start..end)
    }

    pub(super) fn primary_identifier(
        &mut self,
        tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let name = tok.text;
        if self.templates.funcs.contains_key(name) {
            if self
                .cursor
                .peek()
                .is_some_and(|t| matches!(t.text, "(" | "["))
            {
                return self.parse_generic_call(tok);
            }
            // Go 1.27: uninstantiated generic function used as value (inferred in assignment/conversion/composite/send context)
            return Ok(Expr {
                span,
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::GenericFuncRef(name.to_owned()),
            });
        }
        if self.cursor.consume("(") {
            if let Some(intr) = self.try_parse_stdlib_intrinsic(tok)? {
                return Ok(intr);
            }
            if let Some(local) = self.find_local(name) {
                self.mark_local_read(name);
                let callee = Expr {
                    span: span.clone(),
                    ty: Some(local.ty.clone()),
                    multi: Vec::new(),
                    kind: if local.is_heap_cell {
                        ExprKind::LoadCell {
                            slot: local.slot,
                            ty: local.ty,
                        }
                    } else {
                        ExprKind::Load(local.slot)
                    },
                };
                return self.parse_indirect_call(callee);
            }
            return self.parse_call(tok);
        }
        if let Some(local) = self.find_local(name) {
            self.mark_local_read(name);
            if let Some(facts) = self.facts.as_deref_mut() {
                facts.local(self.cursor.file, &span, &local.declaration);
            }
            if local.ty.is_poisoned() {
                return Ok(Expr::error_expr(span, local.poison_root, false));
            }
            let kind = if local.is_heap_cell {
                ExprKind::LoadCell {
                    slot: local.slot,
                    ty: local.ty.clone(),
                }
            } else {
                ExprKind::Load(local.slot)
            };
            return Ok(Expr {
                span,
                ty: Some(local.ty),
                multi: Vec::new(),
                kind,
            });
        }
        if let Some(cdef) = self.find_const(name) {
            return Ok(Expr {
                span,
                ty: cdef.ty.clone(),
                multi: Vec::new(),
                kind: ExprKind::Const(cdef.value.clone()),
            });
        }
        let pkgvar_name = format!("__utiny_pkgvar_{name}");
        if let Some(vdecl) = self.definitions.get(&pkgvar_name) {
            if let Some(&vidx) = self.indices.get(&pkgvar_name) {
                let ty = vdecl.results.first().cloned().unwrap_or(GoType::Unit);
                return Ok(Expr {
                    span,
                    ty: Some(ty),
                    multi: Vec::new(),
                    kind: ExprKind::CallDirectTyped {
                        function: vidx,
                        param_tys: Vec::new(),
                        args: Vec::new(),
                    },
                });
            }
        }
        if let Some(fdecl) = self.definitions.get(name) {
            if fdecl.receiver.is_none() {
                let func_ty = GoType::Func {
                    params: fdecl.params.iter().map(|p| p.ty.clone()).collect(),
                    results: fdecl.results.clone(),
                };
                self.env.intern_ir(&func_ty);
                return Ok(Expr {
                    span,
                    ty: Some(func_ty.clone()),
                    multi: Vec::new(),
                    kind: ExprKind::FuncValue {
                        func_ty,
                        function: self.indices[name],
                    },
                });
            }
        }
        let mut err = go1_error(
            self.cursor.file,
            span.clone(),
            "E-GO1-BIND",
            "bind",
            format!("undeclared identifier {name:?}"),
        );
        err.anchor = Some(format!("fn:{}/ident:{name}", self.function));
        self.attach_ident_typo_help(name, &mut err);
        if self.in_recovery_mode() {
            let fp = self.push_diag(err);
            return Ok(Expr::error_expr(span, Some(fp), true));
        }
        Err(err)
    }
}
