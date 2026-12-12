use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_unary(&mut self) -> Result<Expr, ()> {
        let start = self.cur_span().start;

        if self.consume_sym("++") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::PreInc,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_sym("--") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::PreDec,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_sym("-") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_sym("+") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Pos,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_sym("!") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::LogNot,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_sym("~") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::BitNot,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_sym("*") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Deref,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_sym("&") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::AddrOf,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_kw("sizeof") {
            // C++17 pack query `sizeof...(T)`: swallow the ellipsis, then reuse
            // the paren-body path below (packs are erased downstream).
            let _ = self.consume_sym("...");
            if self.consume_sym("(") {
                let save = self.pos;
                let save_bag = self.bag.len();
                if self.starts_like_type_for_template_arg() {
                    if let Ok(ty) = self.parse_type_expr() {
                        if self.bag.len() == save_bag && self.consume_sym(")") {
                            return Ok(Expr {
                                kind: ExprKind::SizeofType(ty),
                                span: start..self.prev_span().end,
                            });
                        }
                    }
                }
                self.pos = save;
                let e = self.parse_expr()?;
                let end = self.expect_sym(")")?.end;
                return Ok(Expr {
                    kind: ExprKind::SizeofExpr(Box::new(e)),
                    span: start..end,
                });
            }
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::SizeofExpr(Box::new(e)),
                span: sp,
            });
        }
        if self.consume_kw("new") {
            let ty = self.parse_type_expr()?;
            if self.consume_sym("[") {
                let len = self.parse_expr()?;
                let end = self.expect_sym("]")?.end;
                return Ok(Expr {
                    kind: ExprKind::New {
                        ty,
                        args: Vec::new(),
                        is_array: true,
                        array_len: Some(Box::new(len)),
                    },
                    span: start..end,
                });
            }
            let args = if self.consume_sym("(") {
                let a = self.parse_arg_list(")")?;
                self.expect_sym(")")?;
                a
            } else if self.consume_sym("{") {
                let a = self.parse_arg_list("}")?;
                self.expect_sym("}")?;
                a
            } else {
                Vec::new()
            };
            let end = self.prev_span().end;
            return Ok(Expr {
                kind: ExprKind::New {
                    ty,
                    args,
                    is_array: false,
                    array_len: None,
                },
                span: start..end,
            });
        }
        if self.consume_kw("delete") {
            let is_array = if self.consume_sym("[") {
                self.expect_sym("]")?;
                true
            } else {
                false
            };
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Delete {
                    expr: Box::new(e),
                    is_array,
                },
                span: sp,
            });
        }

        // Expression-position `decltype(expr[, expr...])` — the comma form is
        // `decltype(a, b)` whose value type is that of `b`. A trailing
        // `::member` turns the decltype into a qualified name
        // (e.g. `decltype(f())::value`).
        if self.consume_kw("decltype") {
            self.expect_sym("(")?;
            loop {
                self.parse_expr_no_comma()?;
                if !self.consume_sym(",") {
                    break;
                }
            }
            self.expect_sym(")")?;
            let mut qn = QualifiedName {
                global: false,
                segments: Vec::new(),
                span: start..self.prev_span().end,
            };
            if self.peek_sym("::") {
                loop {
                    if !self.consume_sym("::") {
                        break;
                    }
                    let _ = self.consume_kw("template");
                    let (name, nsp) = self.expect_ident()?;
                    let template_args = self.try_parse_expr_template_args();
                    qn.segments.push(QualifiedSeg {
                        name,
                        template_args,
                        span: nsp,
                    });
                }
            }
            qn.span.end = self.prev_span().end;
            let end = qn.span.end;
            return Ok(Expr {
                kind: ExprKind::Ident(qn),
                span: start..end,
            });
        }

        // C-style cast `(Type)expr`
        if self.peek_sym("(") {
            let save = self.pos;
            let save_bag = self.bag.len();
            self.pos += 1;
            if self.starts_like_c_cast_type() {
                if let Ok(target) = self.parse_type_expr() {
                    if self.bag.len() == save_bag && self.consume_sym(")") {
                        // Must be followed by something that can start a unary operand!
                        if self.can_start_unary_after_cast() {
                            let e = self.parse_unary()?;
                            let sp = start..e.span.end;
                            return Ok(Expr {
                                kind: ExprKind::Cast {
                                    kind: CastKind::CStyle,
                                    target,
                                    expr: Box::new(e),
                                },
                                span: sp,
                            });
                        }
                    }
                }
            }
            self.pos = save;
        }

        self.parse_postfix()
    }

    fn starts_like_c_cast_type(&self) -> bool {
        let Some(tok) = self.peek() else {
            return false;
        };
        match &tok.kind {
            TokenKind::Kw(
                "void" | "bool" | "char" | "char8_t" | "char16_t" | "char32_t" | "short" | "int"
                | "long" | "signed" | "unsigned" | "float" | "double" | "const" | "volatile"
                | "struct" | "class" | "enum",
            ) => true,
            TokenKind::Ident(id) => self.known_types.contains(id),
            _ => false,
        }
    }

    fn can_start_unary_after_cast(&self) -> bool {
        let Some(tok) = self.peek() else {
            return false;
        };
        matches!(
            tok.kind,
            TokenKind::Ident(_)
                | TokenKind::IntLit { .. }
                | TokenKind::FloatLit { .. }
                | TokenKind::CharLit(_)
                | TokenKind::StrLit(_)
                | TokenKind::Kw(
                    "true"
                        | "false"
                        | "nullptr"
                        | "this"
                        | "sizeof"
                        | "static_cast"
                        | "const_cast"
                        | "dynamic_cast"
                        | "reinterpret_cast"
                )
                | TokenKind::Sym("(" | "!" | "~" | "*" | "&" | "++" | "--" | "::")
        )
    }
}
