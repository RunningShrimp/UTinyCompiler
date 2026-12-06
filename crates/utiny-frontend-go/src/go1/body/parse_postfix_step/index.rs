use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_index_suffix(&mut self, expr: Expr) -> Go1Result<Expr> {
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
    }
}
