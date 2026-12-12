use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_postfix(&mut self) -> Result<Expr, ()> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.consume_sym("(") {
                let args = self.parse_arg_list(")")?;
                let end = self.expect_sym(")")?.end;
                let sp = expr.span.start..end;
                expr = Expr {
                    kind: ExprKind::Call {
                        callee: Box::new(expr),
                        args,
                    },
                    span: sp,
                };
            } else if self.consume_sym("[") {
                let idx = self.parse_expr()?;
                let end = self.expect_sym("]")?.end;
                let sp = expr.span.start..end;
                expr = Expr {
                    kind: ExprKind::Index {
                        base: Box::new(expr),
                        index: Box::new(idx),
                    },
                    span: sp,
                };
            } else if self.consume_sym(".") || self.peek_sym("->") {
                let is_arrow = self.consume_sym("->");
                let _ = self.consume_kw("template");
                let (name, mspan) = self.expect_ident()?;
                let template_args = self.try_parse_expr_template_args();
                let sp = expr.span.start..self.prev_span().end;
                expr = Expr {
                    kind: ExprKind::Member {
                        base: Box::new(expr),
                        is_arrow,
                        name,
                        template_args,
                        member_span: mspan,
                    },
                    span: sp,
                };
            } else if self.consume_sym("++") {
                let sp = expr.span.start..self.prev_span().end;
                expr = Expr {
                    kind: ExprKind::PostIncDec {
                        is_inc: true,
                        expr: Box::new(expr),
                    },
                    span: sp,
                };
            } else if self.consume_sym("--") {
                let sp = expr.span.start..self.prev_span().end;
                expr = Expr {
                    kind: ExprKind::PostIncDec {
                        is_inc: false,
                        expr: Box::new(expr),
                    },
                    span: sp,
                };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, ()> {
        let start = self.cur_span().start;

        // Named C++ casts: static_cast<T>(e), const_cast<T>(e), dynamic_cast<T>(e), reinterpret_cast<T>(e)
        let named_cast = if self.consume_kw("static_cast") {
            Some(CastKind::Static)
        } else if self.consume_kw("const_cast") {
            Some(CastKind::Const)
        } else if self.consume_kw("dynamic_cast") {
            Some(CastKind::Dynamic)
        } else if self.consume_kw("reinterpret_cast") {
            Some(CastKind::Reinterpret)
        } else {
            None
        };
        if let Some(kind) = named_cast {
            self.expect_sym("<")?;
            let target = self.parse_type_expr()?;
            if !self.consume_template_gt() {
                self.err_here("expected `>` in C++ cast");
                return Err(());
            }
            self.expect_sym("(")?;
            let inner = self.parse_expr()?;
            let end = self.expect_sym(")")?.end;
            return Ok(Expr {
                kind: ExprKind::Cast {
                    kind,
                    target,
                    expr: Box::new(inner),
                },
                span: start..end,
            });
        }

        // Functional primitive cast: `int(x)`, `double(x)`, `unsigned int(x)`
        if self.peek_kw("bool")
            || self.peek_kw("char")
            || self.peek_kw("short")
            || self.peek_kw("int")
            || self.peek_kw("long")
            || self.peek_kw("unsigned")
            || self.peek_kw("signed")
            || self.peek_kw("float")
            || self.peek_kw("double")
        {
            let ty = self.parse_type_expr_base()?;
            if self.consume_sym("(") {
                let args = self.parse_arg_list(")")?;
                let end = self.expect_sym(")")?.end;
                if args.len() == 1 {
                    return Ok(Expr {
                        kind: ExprKind::Cast {
                            kind: CastKind::Functional,
                            target: ty,
                            expr: Box::new(args.into_iter().next().unwrap()),
                        },
                        span: start..end,
                    });
                }
                return Ok(Expr {
                    kind: ExprKind::Construct {
                        ty,
                        args,
                        is_brace: false,
                    },
                    span: start..end,
                });
            }
            if self.consume_sym("{") {
                let args = self.parse_arg_list("}")?;
                let end = self.expect_sym("}")?.end;
                return Ok(Expr {
                    kind: ExprKind::Construct {
                        ty,
                        args,
                        is_brace: true,
                    },
                    span: start..end,
                });
            }
            self.err_here("expected `(` or `{` after primitive type in expression");
            return Err(());
        }

        // Lambda `[captures](params) -> ret { body }`
        if self.peek_sym("[") {
            return self.parse_lambda(start);
        }

        // Braced initializer list `{1, 2, 3}`
        if self.consume_sym("{") {
            let items = self.parse_arg_list("}")?;
            let end = self.expect_sym("}")?.end;
            return Ok(Expr {
                kind: ExprKind::InitList(items),
                span: start..end,
            });
        }

        // Parenthesized expression `(expr)`
        if self.consume_sym("(") {
            let e = self.parse_expr()?;
            let _ = self.expect_sym(")")?;
            return Ok(e);
        }

        // Literals
        if self.consume_kw("true") {
            return Ok(Expr {
                kind: ExprKind::BoolLit(true),
                span: self.prev_span(),
            });
        }
        if self.consume_kw("false") {
            return Ok(Expr {
                kind: ExprKind::BoolLit(false),
                span: self.prev_span(),
            });
        }
        if self.consume_kw("nullptr") {
            return Ok(Expr {
                kind: ExprKind::Nullptr,
                span: self.prev_span(),
            });
        }
        if self.consume_kw("this") {
            return Ok(Expr {
                kind: ExprKind::This,
                span: self.prev_span(),
            });
        }

        if let Some(tok) = self.peek().cloned() {
            match tok.kind {
                TokenKind::IntLit { value, suffix } => {
                    self.pos += 1;
                    return Ok(Expr {
                        kind: ExprKind::IntLit { value, suffix },
                        span: tok.span,
                    });
                }
                TokenKind::FloatLit { value, is_f32 } => {
                    self.pos += 1;
                    return Ok(Expr {
                        kind: ExprKind::FloatLit { value, is_f32 },
                        span: tok.span,
                    });
                }
                TokenKind::CharLit(c) => {
                    self.pos += 1;
                    return Ok(Expr {
                        kind: ExprKind::CharLit(c),
                        span: tok.span,
                    });
                }
                TokenKind::StrLit(mut bytes) => {
                    self.pos += 1;
                    let mut end = tok.span.end;
                    // Adjacent string literal concatenation
                    while let Some(Token {
                        kind: TokenKind::StrLit(more),
                        span: msp,
                    }) = self.peek().cloned()
                    {
                        self.pos += 1;
                        bytes.extend_from_slice(&more);
                        end = msp.end;
                    }
                    return Ok(Expr {
                        kind: ExprKind::StrLit(bytes),
                        span: tok.span.start..end,
                    });
                }
                TokenKind::Ident(_) | TokenKind::Sym("::") | TokenKind::Kw("typename") => {
                    // `typename` disambiguates a dependent qualified name in
                    // expression position (`typename T::value_type()`).
                    let _ = self.consume_kw("typename");
                    let qn = self.parse_expr_qualified_name()?;
                    // Brace construction: `Type{a, b}` or `std::vector<int>{1, 2}`
                    if self.peek_sym("{") && self.looks_like_type_brace_init(&qn) {
                        self.pos += 1;
                        let args = self.parse_arg_list("}")?;
                        let end = self.expect_sym("}")?.end;
                        let ty = TypeExpr {
                            kind: TypeExprKind::Named(qn),
                            is_const: false,
                            is_volatile: false,
                            span: start..end,
                        };
                        return Ok(Expr {
                            kind: ExprKind::Construct {
                                ty,
                                args,
                                is_brace: true,
                            },
                            span: start..end,
                        });
                    }
                    let sp = qn.span.clone();
                    return Ok(Expr {
                        kind: ExprKind::Ident(qn),
                        span: sp,
                    });
                }
                _ => {}
            }
        }

        self.err_here("expected expression");
        Err(())
    }

    fn looks_like_type_brace_init(&self, qn: &QualifiedName) -> bool {
        if qn.segments.iter().any(|s| !s.template_args.is_empty()) {
            return true;
        }
        let last = qn.last_name();
        self.known_types.contains(last) || qn.segments.len() > 1
    }
}
