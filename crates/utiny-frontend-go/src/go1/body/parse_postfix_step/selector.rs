use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_selector_suffix(&mut self, expr: Expr) -> Go1Result<Expr> {
        // Type assertion: `x.(T)`
        if self.cursor.consume("(") {
            let target_ty = self.cursor.expect_type(self.env)?;
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect(")")?;
            let base_ty = expr.concrete_ty();
            if !matches!(self.env.underlying(&base_ty), GoType::Interface(_)) {
                return Err(go1_error(
                    self.cursor.file,
                    expr.span.start..end,
                    "E-TYPE-TYPE-ASSERT",
                    "type_check",
                    format!(
                        "invalid type assertion on non-interface type {}",
                        self.env.display_name(&base_ty)
                    ),
                ));
            }
            return Ok(Expr {
                span: expr.span.start..end,
                ty: Some(target_ty.clone()),
                multi: Vec::new(),
                kind: ExprKind::TypeAssert {
                    base: Box::new(expr),
                    src_iface_ty: base_ty,
                    target_ty,
                    checked: false,
                },
            });
        }

        let field_tok = self.cursor.expect_identifier()?;
        let base_ty = expr.concrete_ty();
        let under = self.env.underlying(&base_ty).clone();

        // Check interface method call first
        if let GoType::Interface(iid) = under {
            if self.cursor.consume("(") {
                let methods = self.env.interfaces[iid].methods.clone();
                let Some(midx) = methods.iter().position(|m| m.name == field_tok.text) else {
                    return Err(go1_error(
                        self.cursor.file,
                        field_tok.span.clone(),
                        "E-TYPE-UNKNOWN-METHOD",
                        "type_check",
                        format!(
                            "interface {} has no method {:?}",
                            self.env.display_name(&base_ty),
                            field_tok.text
                        ),
                    ));
                };
                let sig = &methods[midx];
                let (args, end) = self.parse_call_arg_list(&sig.params, &field_tok.span)?;
                let (ty, multi) = match sig.results.as_slice() {
                    [] => (Some(GoType::Unit), Vec::new()),
                    [single] => (Some(single.clone()), Vec::new()),
                    many => (None, many.to_vec()),
                };
                return Ok(Expr {
                    span: expr.span.start..end,
                    ty,
                    multi,
                    kind: ExprKind::CallInterface {
                        receiver: Box::new(expr),
                        iface_ty: base_ty,
                        method_idx: midx,
                        param_tys: sig.params.clone(),
                        args,
                    },
                });
            }
            return Err(go1_error(
                self.cursor.file,
                field_tok.span.clone(),
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                format!(
                    "cannot select field {:?} on interface {}",
                    field_tok.text,
                    self.env.display_name(&base_ty)
                ),
            ));
        }

        // Check concrete method call `x.Method(...)`
        if self.cursor.peek().is_some_and(|t| t.text == "(") {
            if let Some((embed_path, info)) = self.env.resolve_method(&base_ty, field_tok.text) {
                self.cursor.expect("(")?;
                let (args, end) = self.parse_call_arg_list_variadic(
                    &info.params,
                    info.variadic,
                    &field_tok.span,
                )?;
                let base_is_ptr = matches!(base_ty, GoType::Pointer(_));
                let auto_addr = info.is_ptr_recv && !base_is_ptr;
                let auto_deref = !info.is_ptr_recv && base_is_ptr;
                let (ty, multi) = match info.results.as_slice() {
                    [] => (Some(GoType::Unit), Vec::new()),
                    [single] => (Some(single.clone()), Vec::new()),
                    many => (None, many.to_vec()),
                };
                return Ok(Expr {
                    span: expr.span.start..end,
                    ty,
                    multi,
                    kind: ExprKind::CallMethod {
                        receiver: Box::new(expr),
                        auto_addr,
                        auto_deref,
                        embed_path,
                        function: info.fn_index,
                        param_tys: info.params,
                        args,
                    },
                });
            }
        }

        // Go 1.27: Generic method call `x.Method[T](...)` or `x.Method(...)`
        if self
            .cursor
            .peek()
            .is_some_and(|t| matches!(t.text, "(" | "["))
        {
            let base_inner = match &base_ty {
                GoType::Pointer(inner) => inner.as_ref(),
                other => other,
            };
            if let Some(base_name) = self.env.type_base_name(base_inner) {
                let gkey = (base_name.clone(), field_tok.text.to_owned());
                if self.templates.generic_methods.contains_key(&gkey) {
                    return self.parse_generic_method_call(expr, &base_ty, &gkey, field_tok);
                }
            }
        }

        match under {
            GoType::Struct(sid) => {
                let (path, leaf_ty) = self.env.resolve_selector(
                    sid,
                    field_tok.text,
                    self.cursor.file,
                    field_tok.span.clone(),
                )?;
                let span = expr.span.start..field_tok.span.end;
                Ok(Expr {
                    span,
                    ty: Some(leaf_ty),
                    multi: Vec::new(),
                    kind: ExprKind::Field {
                        base: Box::new(expr),
                        path,
                    },
                })
            }
            GoType::Pointer(target) => {
                let GoType::Struct(sid) = *self.env.underlying(&target) else {
                    return Err(go1_error(
                        self.cursor.file,
                        field_tok.span.clone(),
                        "E-TYPE-UNKNOWN-FIELD",
                        "type_check",
                        format!(
                            "cannot select field {:?} on pointer to non-struct",
                            field_tok.text
                        ),
                    ));
                };
                let (path, leaf_ty) = self.env.resolve_selector(
                    sid,
                    field_tok.text,
                    self.cursor.file,
                    field_tok.span.clone(),
                )?;
                let span = expr.span.start..field_tok.span.end;
                Ok(Expr {
                    span,
                    ty: Some(leaf_ty),
                    multi: Vec::new(),
                    kind: ExprKind::PtrField {
                        base_ptr: Box::new(expr),
                        path,
                    },
                })
            }
            _ => Err(go1_error(
                self.cursor.file,
                field_tok.span.clone(),
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                format!(
                    "cannot select field {:?} on non-struct type {}",
                    field_tok.text,
                    self.env.display_name(&base_ty)
                ),
            )),
        }
    }
}
