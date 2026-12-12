use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_param_list(&mut self) -> Result<Vec<ParamDecl>, ()> {
        self.expect_sym("(")?;
        let mut params = Vec::new();
        if self.consume_sym(")") {
            return Ok(params);
        }
        // `(void)` -> 0 params
        if self.peek_kw("void")
            && matches!(
                self.peek_at(1),
                Some(Token {
                    kind: TokenKind::Sym(")"),
                    ..
                })
            )
        {
            self.pos += 2;
            return Ok(params);
        }
        while !self.at_end() && !self.peek_sym(")") {
            if self.consume_sym("...") {
                break;
            }
            let pstart = self.cur_span().start;
            let (is_maybe_unused, _) = self.parse_attributes();
            let base0 = self.parse_type_expr_base()?;
            let (mut ty, mut name): (TypeExpr, Option<String>) =
                if let Some((gt, gname, _)) = self.try_parse_group_declarator(base0.clone()) {
                    (gt, Some(gname))
                } else {
                    let t = self.parse_ptr_ref_suffixes(base0)?;
                    // [dcl.decl]: an identifier after the pointer/ref
                    // suffixes names the parameter (`const T* e`).
                    let name = self.consume_any_ident().map(|(n, _)| n);
                    (t, name)
                };
            // Abstract pack expansion on a typed parameter, e.g.
            // `const T&...` / `Args...`: swallow the ellipsis marker; packs are
            // erased downstream, so the parameter keeps its element type.
            let _ = self.consume_sym("...");
            if name.is_none() {
                name = self.consume_any_ident().map(|(n, _)| n);
            }
            while self.consume_sym("[") {
                let len = if !self.peek_sym("]") {
                    Some(Box::new(self.parse_expr()?))
                } else {
                    None
                };
                let end = self.expect_sym("]")?.end;
                ty = TypeExpr {
                    kind: TypeExprKind::Array {
                        elem: Box::new(ty),
                        len,
                    },
                    is_const: false,
                    is_volatile: false,
                    span: pstart..end,
                };
            }
            let default = if self.consume_sym("=") {
                Some(self.parse_expr_no_comma()?)
            } else {
                None
            };
            let pend = self.prev_span().end;
            params.push(ParamDecl {
                ty,
                name,
                default,
                is_maybe_unused,
                span: pstart..pend,
            });
            if !self.consume_sym(",") {
                break;
            }
        }
        self.expect_sym(")")?;
        Ok(params)
    }

    pub(super) fn looks_like_param_list(&self) -> bool {
        if !self.peek_sym("(") {
            return false;
        }
        let Some(t1) = self.peek_at(1) else {
            return false;
        };
        match &t1.kind {
            TokenKind::Sym(")") => true,
            TokenKind::Kw(
                "void" | "bool" | "char" | "char8_t" | "char16_t" | "char32_t" | "short" | "int"
                | "long" | "signed" | "unsigned" | "float" | "double" | "const" | "volatile"
                | "auto" | "struct" | "class" | "enum" | "typename",
            ) => true,
            TokenKind::Sym("[") => true,   // [[maybe_unused]]
            TokenKind::Sym("...") => true, // pure C-style varargs `(...)`
            TokenKind::Ident(id) => {
                self.known_types.contains(id)
                    || matches!(
                        self.peek_at(2),
                        Some(Token {
                            kind: TokenKind::Sym("::" | "*" | "&" | "&&" | "<"),
                            ..
                        }) | Some(Token {
                            kind: TokenKind::Ident(_),
                            ..
                        })
                    )
            }
            TokenKind::Sym("::") => true,
            _ => false,
        }
    }

    pub(super) fn parse_declarator(
        &mut self,
        base_ty: TypeExpr,
    ) -> Result<(TypeExpr, Vec<QualifiedSeg>, FuncName, Span), ()> {
        // Parenthesized declarator with inner name: `Ret (*name)(Params)` or
        // `Ret (&name)[N]` — the name lives inside the pointer/ref group.
        if let Some((gt, gname, gspan)) = self.try_parse_group_declarator(base_ty.clone()) {
            return Ok((gt, Vec::new(), FuncName::Ident(gname), gspan));
        }
        let ty = self.parse_ptr_ref_suffixes(base_ty)?;
        let mut qualifier = Vec::new();
        let _ = self.consume_sym("::");

        if self.peek_kw("operator") {
            let (op_name, nspan) = self.parse_operator_name()?;
            return Ok((ty, qualifier, op_name, nspan));
        }

        // Parse optional `A::B::` qualifier before final name / `operator...`
        let (mut cur_name, mut cur_span) = self.expect_ident()?;
        loop {
            let targs = if self.peek_sym("<") {
                self.parse_template_args()?
            } else {
                Vec::new()
            };
            if self.consume_sym("::") {
                qualifier.push(QualifiedSeg {
                    name: cur_name,
                    template_args: targs,
                    span: cur_span,
                });
                if self.peek_kw("operator") {
                    let (op_name, nspan) = self.parse_operator_name()?;
                    return Ok((ty, qualifier, op_name, nspan));
                }
                if self.consume_sym("~") {
                    let (dname, nspan) = self.expect_ident()?;
                    return Ok((ty, qualifier, FuncName::Destructor(dname), nspan));
                }
                let (next_n, next_sp) = self.expect_ident()?;
                cur_name = next_n;
                cur_span = next_sp;
            } else {
                return Ok((ty, qualifier, FuncName::Ident(cur_name), cur_span));
            }
        }
    }

    pub(super) fn parse_type_expr(&mut self) -> Result<TypeExpr, ()> {
        let base = self.parse_type_expr_base()?;
        self.parse_ptr_ref_suffixes(base)
    }

    pub(super) fn parse_ptr_ref_suffixes(&mut self, mut ty: TypeExpr) -> Result<TypeExpr, ()> {
        loop {
            if let Some(fpt) = self.try_parse_fnptr_suffix(ty.clone()) {
                ty = fpt;
            } else if self.consume_sym("*") {
                let is_const = self.consume_kw("const");
                let is_volatile = self.consume_kw("volatile");
                let sp = ty.span.start..self.prev_span().end;
                ty = TypeExpr {
                    kind: TypeExprKind::Pointer {
                        pointee: Box::new(ty),
                    },
                    is_const,
                    is_volatile,
                    span: sp,
                };
            } else if self.consume_sym("&&") {
                let sp = ty.span.start..self.prev_span().end;
                ty = TypeExpr {
                    kind: TypeExprKind::RValueRef(Box::new(ty)),
                    is_const: false,
                    is_volatile: false,
                    span: sp,
                };
            } else if self.consume_sym("&") {
                let sp = ty.span.start..self.prev_span().end;
                ty = TypeExpr {
                    kind: TypeExprKind::LValueRef(Box::new(ty)),
                    is_const: false,
                    is_volatile: false,
                    span: sp,
                };
            } else if self.consume_kw("const") {
                ty.is_const = true;
            } else if self.consume_kw("volatile") {
                ty.is_volatile = true;
            } else if self.consume_sym("[") {
                // Array suffix on a type expression, including the unsized
                // form used by alias targets: `using unused = int[];`.
                let tstart = ty.span.start;
                let len = if !self.peek_sym("]") {
                    Some(Box::new(self.parse_expr()?))
                } else {
                    None
                };
                let end = self.expect_sym("]")?.end;
                ty = TypeExpr {
                    kind: TypeExprKind::Array {
                        elem: Box::new(ty),
                        len,
                    },
                    is_const: false,
                    is_volatile: false,
                    span: tstart..end,
                };
            } else {
                break;
            }
        }
        Ok(ty)
    }
}
