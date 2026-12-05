use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[inline(never)]
    pub(super) fn parse_postfix_step(&mut self, expr: Expr) -> Go1Result<Expr> {
        if expr.is_poisoned() {
            let (root_fp, recorded) = expr.poison_info();
            if self.cursor.consume(".") {
                if self.cursor.consume("(") {
                    let _ = self.cursor.expect_type(self.env);
                    let end = self
                        .cursor
                        .peek()
                        .map_or(self.cursor.source_len, |t| t.span.end);
                    let _ = self.cursor.consume(")");
                    if !recorded {
                        self.record_suppressed(root_fp.as_deref());
                    }
                    return Ok(Expr::error_expr(expr.span.start..end, root_fp, true));
                }
                let end = self
                    .cursor
                    .tokens
                    .next()
                    .map_or(expr.span.end, |t| t.span.end);
                if !recorded {
                    self.record_suppressed(root_fp.as_deref());
                }
                return Ok(Expr::error_expr(expr.span.start..end, root_fp, true));
            }
            if self.cursor.consume("(") {
                while let Some(t) = self.cursor.peek() {
                    if t.text == ")" {
                        let end = t.span.end;
                        self.cursor.tokens.next();
                        if !recorded {
                            self.record_suppressed(root_fp.as_deref());
                        }
                        return Ok(Expr::error_expr(expr.span.start..end, root_fp, true));
                    }
                    let _ = self.parse_expr(1);
                    if !self.cursor.consume(",") {
                        let _ = self.cursor.consume(")");
                        break;
                    }
                }
                if !recorded {
                    self.record_suppressed(root_fp.as_deref());
                }
                return Ok(Expr::error_expr(expr.span, root_fp, true));
            }
            if self.cursor.consume("[") {
                let mut depth = 1usize;
                let mut end = expr.span.end;
                while depth > 0 {
                    let Some(t) = self.cursor.tokens.next() else {
                        break;
                    };
                    end = t.span.end;
                    if t.text == "[" {
                        depth += 1;
                    } else if t.text == "]" {
                        depth -= 1;
                    }
                }
                if !recorded {
                    self.record_suppressed(root_fp.as_deref());
                }
                return Ok(Expr::error_expr(expr.span.start..end, root_fp, true));
            }
            return Ok(expr);
        }
        if self.cursor.consume(".") {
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
                if let Some((embed_path, info)) = self.env.resolve_method(&base_ty, field_tok.text)
                {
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
        } else if self.cursor.consume("(") {
            self.parse_indirect_call(expr)
        } else if self.cursor.consume("[") {
            let base_ty = expr.concrete_ty();
            let under = self.env.underlying(&base_ty).clone();
            let low = if self.cursor.peek().is_some_and(|t| t.text == ":") {
                None
            } else {
                Some(self.parse_expr(1)?)
            };
            if self.cursor.consume(":") {
                let high = if self
                    .cursor
                    .peek()
                    .is_some_and(|t| matches!(t.text, "]" | ":"))
                {
                    None
                } else {
                    Some(self.parse_expr(1)?)
                };
                let max = if self.cursor.consume(":") {
                    Some(self.parse_expr(1)?)
                } else {
                    None
                };
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect("]")?;
                let span = expr.span.start..end;
                return match under {
                    GoType::Slice(_) => Ok(Expr {
                        span,
                        ty: Some(base_ty),
                        multi: Vec::new(),
                        kind: ExprKind::SliceSub {
                            base: Box::new(expr),
                            low: low.map(Box::new),
                            high: high.map(Box::new),
                            max: max.map(Box::new),
                            slice_ty: under,
                        },
                    }),
                    GoType::Array(elem_ty, _) => {
                        let slice_ty = GoType::Slice(elem_ty);
                        self.env.intern_ir(&slice_ty);
                        Ok(Expr {
                            span,
                            ty: Some(slice_ty.clone()),
                            multi: Vec::new(),
                            kind: ExprKind::SliceSub {
                                base: Box::new(expr),
                                low: low.map(Box::new),
                                high: high.map(Box::new),
                                max: max.map(Box::new),
                                slice_ty,
                            },
                        })
                    }
                    GoType::String => {
                        if max.is_some() {
                            return Err(go1_error(
                                self.cursor.file,
                                span,
                                "E-TYPE-INDEX",
                                "type_check",
                                "3-index slice is not allowed on string",
                            ));
                        }
                        Ok(Expr {
                            span,
                            ty: Some(GoType::String),
                            multi: Vec::new(),
                            kind: ExprKind::StringSub {
                                base: Box::new(expr),
                                low: low.map(Box::new),
                                high: high.map(Box::new),
                            },
                        })
                    }
                    _ => Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-INDEX",
                        "type_check",
                        format!("cannot slice type {}", self.env.display_name(&base_ty)),
                    )),
                };
            }

            let idx_expr = low.ok_or_else(|| self.cursor.error("expected index expression"))?;
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect("]")?;
            let span = expr.span.start..end;
            match under.clone() {
                GoType::Array(elem_ty, len) => {
                    if let ExprKind::Const(ref cval) = idx_expr.kind {
                        let Some(bi) = cval.as_exact_bigint() else {
                            return Err(go1_error(
                                self.cursor.file,
                                idx_expr.span.clone(),
                                "E-TYPE-INDEX",
                                "type_check",
                                "array index must be integer",
                            ));
                        };
                        if bi.is_negative() || bi.to_u64().is_none_or(|u| u >= len) {
                            return Err(go1_error(
                                self.cursor.file,
                                idx_expr.span.clone(),
                                "E-CHECK-ARRAY-BOUNDS",
                                "type_check",
                                format!("constant array index out of bounds for length {len}"),
                            ));
                        }
                    } else if !self.env.underlying(&idx_expr.concrete_ty()).is_integer() {
                        return Err(go1_error(
                            self.cursor.file,
                            idx_expr.span.clone(),
                            "E-TYPE-INDEX",
                            "type_check",
                            "array index must be integer",
                        ));
                    }
                    Ok(Expr {
                        span,
                        ty: Some(*elem_ty),
                        multi: Vec::new(),
                        kind: ExprKind::Index {
                            base: Box::new(expr),
                            index: Box::new(idx_expr),
                            array_ty: under,
                        },
                    })
                }
                GoType::Slice(elem_ty) => {
                    if !self.env.underlying(&idx_expr.concrete_ty()).is_integer() {
                        return Err(go1_error(
                            self.cursor.file,
                            idx_expr.span.clone(),
                            "E-TYPE-INDEX",
                            "type_check",
                            "slice index must be integer",
                        ));
                    }
                    Ok(Expr {
                        span,
                        ty: Some(*elem_ty),
                        multi: Vec::new(),
                        kind: ExprKind::SliceIndex {
                            base: Box::new(expr),
                            index: Box::new(idx_expr),
                            slice_ty: under,
                        },
                    })
                }
                GoType::String => {
                    if !self.env.underlying(&idx_expr.concrete_ty()).is_integer() {
                        return Err(go1_error(
                            self.cursor.file,
                            idx_expr.span.clone(),
                            "E-TYPE-INDEX",
                            "type_check",
                            "string index must be integer",
                        ));
                    }
                    Ok(Expr {
                        span,
                        ty: Some(GoType::Uint8),
                        multi: Vec::new(),
                        kind: ExprKind::StringIndex {
                            base: Box::new(expr),
                            index: Box::new(idx_expr),
                        },
                    })
                }
                GoType::Map(kty, vty) => {
                    self.check_assignable(&idx_expr, &kty, None, "E-TYPE-INDEX")?;
                    Ok(Expr {
                        span,
                        ty: Some(*vty),
                        multi: Vec::new(),
                        kind: ExprKind::MapIndex {
                            base: Box::new(expr),
                            key: Box::new(idx_expr),
                            map_ty: under,
                        },
                    })
                }
                _ => Err(go1_error(
                    self.cursor.file,
                    expr.span.clone(),
                    "E-TYPE-INDEX",
                    "type_check",
                    format!("cannot index type {}", self.env.display_name(&base_ty)),
                )),
            }
        } else {
            Ok(expr)
        }
    }
}
