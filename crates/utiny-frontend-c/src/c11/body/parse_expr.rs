use super::*;
use crate::c11::parse_abstract_type_name_fn::parse_abstract_type_name;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn parse_expr(&mut self) -> C11Result<Expr> {
        if self.expr_depth >= MAX_PARSE_DEPTH {
            return Err(c11_error(
                self.file,
                self.current_span(),
                "E-C11-SYNTAX",
                "parse",
                "expression nesting exceeds maximum depth",
            ));
        }
        self.expr_depth += 1;
        let res = self.parse_expr_inner();
        self.expr_depth -= 1;
        res
    }

    fn parse_expr_inner(&mut self) -> C11Result<Expr> {
        let mut lhs = self.parse_expr_no_comma()?;
        while self.consume_sym(",") {
            let rhs = self.parse_expr_no_comma()?;
            let span = lhs.span().start..rhs.span().end;
            lhs = Expr::Comma(Box::new(lhs), Box::new(rhs), span);
        }
        Ok(lhs)
    }

    pub(super) fn parse_expr_no_comma(&mut self) -> C11Result<Expr> {
        self.parse_assign()
    }

    fn parse_assign(&mut self) -> C11Result<Expr> {
        let lhs = self.parse_ternary()?;
        let op = match self.peek() {
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) => match s.as_str() {
                "=" => Some(None),
                "+=" => Some(Some(BinOp::Add)),
                "-=" => Some(Some(BinOp::Sub)),
                "*=" => Some(Some(BinOp::Mul)),
                "/=" => Some(Some(BinOp::Div)),
                "%=" => Some(Some(BinOp::Rem)),
                "<<=" => Some(Some(BinOp::Shl)),
                ">>=" => Some(Some(BinOp::Shr)),
                "&=" => Some(Some(BinOp::BitAnd)),
                "^=" => Some(Some(BinOp::BitXor)),
                "|=" => Some(Some(BinOp::BitOr)),
                _ => None,
            },
            _ => None,
        };
        if let Some(compound) = op {
            self.index += 1;
            let rhs = self.parse_assign()?;
            let span = lhs.span().start..rhs.span().end;
            return Ok(Expr::Assign(Box::new(lhs), compound, Box::new(rhs), span));
        }
        Ok(lhs)
    }

    fn parse_ternary(&mut self) -> C11Result<Expr> {
        let cond = self.parse_binary(1)?;
        if self.consume_sym("?") {
            // GNU `a ?: b`: the middle operand is omitted and `a` itself
            // is the taken branch (evaluated exactly once).
            if self.peek_sym(":") {
                self.index += 1;
                let no = self.parse_ternary()?;
                let span = cond.span().start..no.span().end;
                return Ok(Expr::CondOmitted(Box::new(cond), Box::new(no), span));
            }
            let yes = self.parse_expr()?;
            self.expect_sym(":")?;
            let no = self.parse_ternary()?;
            let span = cond.span().start..no.span().end;
            return Ok(Expr::Ternary(
                Box::new(cond),
                Box::new(yes),
                Box::new(no),
                span,
            ));
        }
        Ok(cond)
    }

    fn parse_binary(&mut self, min_prec: u8) -> C11Result<Expr> {
        let mut left = self.parse_unary()?;
        while let Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) = self.peek()
        {
            let Some((op, prec)) = binary_op(s) else {
                break;
            };
            if prec < min_prec {
                break;
            }
            self.index += 1;
            let right = self.parse_binary(prec + 1)?;
            let span = left.span().start..right.span().end;
            left = Expr::Binary(op, Box::new(left), Box::new(right), span);
        }
        Ok(left)
    }

    pub(super) fn parse_unary(&mut self) -> C11Result<Expr> {
        let span = self.current_span();
        if let Some(builtin) = self.try_parse_builtin_unary() {
            return builtin;
        }
        if self.consume_kw("__real__") {
            let operand = self.parse_unary()?;
            let end = operand.span().end;
            return Ok(Expr::Unary(
                UnaryOp::Real,
                Box::new(operand),
                span.start..end,
            ));
        }
        if self.consume_kw("__imag__") {
            let operand = self.parse_unary()?;
            let end = operand.span().end;
            return Ok(Expr::Unary(
                UnaryOp::Imag,
                Box::new(operand),
                span.start..end,
            ));
        }
        let cast_entry = self.peek_sym("(")
            && (is_type_specifier_start(self.tokens.get(self.index + 1), self.env)
                || is_declaration_attribute_start(self.tokens, self.index + 1));
        if cast_entry {
            self.index += 1;
            let (ty, q) = parse_type_specifier_with_quals(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?;
            let mut ty =
                if crate::c11::parse_declaration_attribute_fn::paren_declarator_starts_fn_ptr(
                    self.tokens,
                    self.index,
                ) {
                    parse_abstract_type_name(
                        ty,
                        q,
                        self.tokens,
                        &mut self.index,
                        self.file,
                        self.source_len,
                        self.env,
                    )?
                } else {
                    let (ty, _) = parse_pointer_stars(
                        ty,
                        q,
                        self.tokens,
                        &mut self.index,
                        self.file,
                        self.env,
                    )?;
                    ty
                };
            // GNU cast attribute: `( __force unsigned long )x` consumes
            // declaration attributes between '(' and the type as well.
            while is_declaration_attribute_start(self.tokens, self.index) {
                consume_declaration_attribute(
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                )?;
            }
            // Optional array suffix for compound literal `(int[]){ 1, 2, 3 }` or `(int[4]){ ... }`
            let mut is_unsized_array_lit = false;
            if matches!(
                (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
                (
                    Some(Token { kind: TokenKind::Symbol(a), .. }),
                    Some(Token { kind: TokenKind::Symbol(b), .. })
                ) if a == "[" && b == "]"
            ) {
                self.index += 2;
                is_unsized_array_lit = true;
            } else if self.peek_sym("[") {
                ty = parse_array_suffixes(
                    ty,
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                    self.env,
                )?;
            }
            self.expect_sym(")")?;
            if self.peek_sym("{") {
                let init = self.parse_initializer()?;
                let end = match &init {
                    InitItem::List(_, sp) => sp.end,
                    InitItem::Expr(e) => e.span().end,
                };
                if is_unsized_array_lit {
                    let count = match &init {
                        InitItem::List(items, _) => items.len().max(1) as u64,
                        InitItem::Expr(Expr::StringLit(bytes, _)) => (bytes.len() + 1) as u64,
                        _ => 1,
                    };
                    ty = C11Type::Array(Box::new(ty), count);
                    self.env.intern_ir(&ty);
                }
                return Ok(Expr::CompoundLiteral(ty, Box::new(init), span.start..end));
            }
            let operand = self.parse_unary()?;
            let end = operand.span().end;
            return Ok(Expr::Cast(ty, Box::new(operand), span.start..end));
        }
        if self.consume_sym("++") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            let one = Expr::IntLit(C11Type::Int, 1, span.clone());
            return Ok(Expr::Assign(
                Box::new(e),
                Some(BinOp::Add),
                Box::new(one),
                span.start..end,
            ));
        }
        if self.consume_sym("--") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            let one = Expr::IntLit(C11Type::Int, 1, span.clone());
            return Ok(Expr::Assign(
                Box::new(e),
                Some(BinOp::Sub),
                Box::new(one),
                span.start..end,
            ));
        }
        if self.consume_sym("&") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::AddrOf(Box::new(e), span.start..end));
        }
        if self.consume_sym("*") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Deref(Box::new(e), span.start..end));
        }
        if self.consume_sym("+") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Unary(UnaryOp::Plus, Box::new(e), span.start..end));
        }
        if self.consume_sym("-") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Unary(UnaryOp::Neg, Box::new(e), span.start..end));
        }
        if self.consume_sym("!") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Unary(UnaryOp::Not, Box::new(e), span.start..end));
        }
        if self.consume_sym("~") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Unary(UnaryOp::BitNot, Box::new(e), span.start..end));
        }
        self.parse_postfix()
    }
}
