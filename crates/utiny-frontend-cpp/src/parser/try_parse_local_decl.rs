use super::*;

impl<'a> Parser<'a> {
    pub(super) fn try_parse_local_decl(
        &mut self,
        start: usize,
        attr_maybe_unused: bool,
    ) -> Option<Stmt> {
        // C++11 alignment specifier: `alignas(16) type name = init;`
        // Skip the balanced parenthesised constant expression; the alignment
        // value itself is irrelevant to lowering.
        while self.peek_kw("alignas") {
            self.pos += 1;
            if self.peek_sym("(") {
                let mut depth = 0_usize;
                while !self.at_end() {
                    let closed = match &self.tokens[self.pos].kind {
                        TokenKind::Sym("(") => {
                            depth += 1;
                            false
                        }
                        TokenKind::Sym(")") => {
                            depth = depth.saturating_sub(1);
                            depth == 0
                        }
                        _ => false,
                    };
                    self.pos += 1;
                    if closed {
                        break;
                    }
                }
            }
        }
        let mut specs = self.parse_decl_specs();
        if attr_maybe_unused {
            specs.is_maybe_unused = true;
        }
        let mut is_const = false;
        if self.consume_kw("const") {
            is_const = true;
        }

        // Structured binding: `[const] auto [&|&&] [a, b] = expr;`
        if self.peek_kw("auto") {
            let after_auto = self.pos + 1;
            let mut j = after_auto;
            let mut is_ref = false;
            let mut is_rval_ref = false;
            if matches!(
                self.tokens.get(j),
                Some(Token {
                    kind: TokenKind::Sym("&&"),
                    ..
                })
            ) {
                is_rval_ref = true;
                j += 1;
            } else if matches!(
                self.tokens.get(j),
                Some(Token {
                    kind: TokenKind::Sym("&"),
                    ..
                })
            ) {
                is_ref = true;
                j += 1;
            }
            if matches!(
                self.tokens.get(j),
                Some(Token {
                    kind: TokenKind::Sym("["),
                    ..
                })
            ) {
                self.pos = j + 1;
                let mut names = Vec::new();
                while !self.at_end() && !self.peek_sym("]") {
                    names.push(self.expect_ident().ok()?);
                    if !self.consume_sym(",") {
                        break;
                    }
                }
                self.expect_sym("]").ok()?;
                let init = if self.consume_sym("=") {
                    self.parse_expr().ok()?
                } else if self.consume_sym("(") {
                    let e = self.parse_expr().ok()?;
                    self.expect_sym(")").ok()?;
                    e
                } else if self.consume_sym("{") {
                    let e = self.parse_expr().ok()?;
                    self.expect_sym("}").ok()?;
                    e
                } else {
                    return None;
                };
                let end = self.expect_sym(";").ok()?.end;
                return Some(Stmt::StructuredBinding {
                    is_const,
                    is_ref,
                    is_rval_ref,
                    names,
                    init,
                    span: start..end,
                });
            }
        }

        // Backtrack `const` so `parse_type_expr_base` sees it cleanly
        if is_const {
            self.pos -= 1;
        }

        // Quick rejection for obvious expressions (literals, unary ops, control flow)
        if !self.can_start_local_decl() {
            return None;
        }

        let base_ty = self.parse_type_expr_base().ok()?;
        // Name-bearing fn-ptr declarator `Ret (*name)(Params)`: the name lives
        // inside the pointer group.
        let (mut cur_ty, mut cur_name, mut cur_nspan) =
            if let Some((fpt, fname, fspan)) = self.try_parse_group_declarator(base_ty.clone()) {
                (fpt, fname, fspan)
            } else {
                let t = self.parse_ptr_ref_suffixes(base_ty.clone()).ok()?;
                let (n, s) = self.consume_any_ident()?;
                (t, n, s)
            };

        // Ambiguity check for `a * b;`: if `cur_ty` is `Pointer(Named(simple))` with no `const`/`static`/`constexpr`
        // and next token is `;` AND base name is NOT in `known_types`, treat as multiplication expression!
        if !specs.is_static && !specs.is_constexpr && self.peek_sym(";") {
            if let TypeExprKind::Pointer { ref pointee } = cur_ty.kind {
                if let TypeExprKind::Named(ref qn) = pointee.kind {
                    if !qn.global
                        && qn.segments.len() == 1
                        && qn.segments[0].template_args.is_empty()
                        && !self.known_types.contains(&qn.segments[0].name)
                    {
                        return None;
                    }
                }
            }
        }

        // Must be followed by `;`, `=`, `(`, `{`, `[`, or `,`
        if !(self.peek_sym(";")
            || self.peek_sym("=")
            || self.peek_sym("(")
            || self.peek_sym("{")
            || self.peek_sym("[")
            || self.peek_sym(","))
        {
            return None;
        }

        let mut vars = Vec::new();
        loop {
            while self.consume_sym("[") {
                let len = if !self.peek_sym("]") {
                    Some(Box::new(self.parse_expr().ok()?))
                } else {
                    None
                };
                let end = self.expect_sym("]").ok()?.end;
                cur_ty = TypeExpr {
                    kind: TypeExprKind::Array {
                        elem: Box::new(cur_ty),
                        len,
                    },
                    is_const: false,
                    is_volatile: false,
                    span: start..end,
                };
            }
            let init = self.parse_var_init_opt().ok()?;
            let vend = self.prev_span().end;
            vars.push(VarDecl {
                ty: cur_ty,
                name: cur_name,
                init,
                is_static: specs.is_static,
                is_extern: specs.is_extern,
                is_constexpr: specs.is_constexpr,
                is_mutable: specs.is_mutable,
                is_maybe_unused: specs.is_maybe_unused,
                span: start..vend,
                name_span: cur_nspan,
            });
            if !self.consume_sym(",") {
                break;
            }
            let (nt, nn, nsp) = if let Some((fpt, fname, fspan)) =
                self.try_parse_group_declarator(base_ty.clone())
            {
                (fpt, fname, fspan)
            } else {
                let t = self.parse_ptr_ref_suffixes(base_ty.clone()).ok()?;
                let (n, s) = self.consume_any_ident()?;
                (t, n, s)
            };
            cur_ty = nt;
            cur_name = nn;
            cur_nspan = nsp;
        }
        let end = self.expect_sym(";").ok()?.end;
        Some(Stmt::VarDecl(vars, start..end))
    }

    pub(super) fn can_start_local_decl(&self) -> bool {
        let Some(tok) = self.peek() else {
            return false;
        };
        match &tok.kind {
            TokenKind::Kw(
                "void" | "bool" | "char" | "char8_t" | "char16_t" | "char32_t" | "wchar_t"
                | "short" | "int" | "long" | "signed" | "unsigned" | "float" | "double" | "const"
                | "volatile" | "auto" | "decltype" | "struct" | "class" | "enum" | "typename"
                | "static" | "constexpr" | "constinit" | "extern" | "mutable",
            ) => true,
            TokenKind::Sym("::") => true,
            _ => matches!(tok.kind, TokenKind::Ident(_)),
        }
    }

    pub(super) fn parse_var_init_opt(&mut self) -> Result<Option<VarInit>, ()> {
        if self.consume_sym("=") {
            let e = self.parse_expr_no_comma()?;
            return Ok(Some(VarInit::Assign(e)));
        }
        if self.consume_sym("(") {
            let args = self.parse_arg_list(")")?;
            self.expect_sym(")")?;
            return Ok(Some(VarInit::Direct(args)));
        }
        if self.consume_sym("{") {
            let args = self.parse_arg_list("}")?;
            self.expect_sym("}")?;
            return Ok(Some(VarInit::Brace(args)));
        }
        Ok(None)
    }

    pub(super) fn parse_arg_list(&mut self, close: &str) -> Result<Vec<Expr>, ()> {
        let mut args = Vec::new();
        while !self.at_end() && !self.peek_sym(close) {
            args.push(self.parse_expr_no_comma()?);
            let _ = self.consume_sym("..."); // pack expansion marker: `expr...`
            if !self.consume_sym(",") {
                break;
            }
        }
        Ok(args)
    }

    // =========================================================================
    // Expressions (Precedence Climbing)
    // =========================================================================

    pub(super) fn parse_expr(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_expr_no_comma()?;
        while self.consume_sym(",") {
            let rhs = self.parse_expr_no_comma()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Comma,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    pub(super) fn parse_expr_no_comma(&mut self) -> Result<Expr, ()> {
        self.enter_depth()?;
        let res = self.parse_assignment();
        self.leave_depth();
        res
    }
}
