use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_fn(&mut self, is_pub: bool, start: usize) -> Option<FnDecl> {
        self.bump(); // `fn`
        let (name, name_span) = match self.peek().kind.clone() {
            TokenKind::Ident(n) => {
                let tok = self.bump();
                (n, tok.span)
            }
            _ => {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp,
                    "expected function name after `fn`",
                    "write `fn name(params) -> Type { ... }`",
                    format!("fn:name:{}", self.recovery.steps()),
                    None,
                );
                self.sync_top_level();
                return None;
            }
        };
        self.current_fn = name.clone();
        self.stmt_counter = 0;

        if self.eat(&TokenKind::LParen).is_none() {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp,
                format!("expected `(` after function name `{name}`"),
                "add parameter list `( ... )`",
                format!("fn:{name}:lparen"),
                None,
            );
            self.sync_top_level();
            return None;
        }
        let mut params = Vec::new();
        while !self.at_eof() && self.peek().kind != TokenKind::RParen {
            let iter_pos = self.pos;
            let (pname, pname_span) = match self.peek().kind.clone() {
                TokenKind::Ident(n) => {
                    let tok = self.bump();
                    (n, tok.span)
                }
                _ => {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp,
                        format!("expected parameter name in function `{name}`"),
                        "write parameters as `name: Type`",
                        format!("fn:{name}:param:{}", params.len()),
                        None,
                    );
                    if !self.bump_recovery() {
                        break;
                    }
                    while !self.at_eof()
                        && !matches!(
                            self.peek().kind,
                            TokenKind::Comma | TokenKind::RParen | TokenKind::LBrace
                        )
                    {
                        self.bump();
                    }
                    self.eat(&TokenKind::Comma);
                    if self.peek().kind == TokenKind::LBrace {
                        break;
                    }
                    if self.pos == iter_pos && !self.at_eof() {
                        self.bump();
                    }
                    continue;
                }
            };
            if self.eat(&TokenKind::Colon).is_none() {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp,
                    format!("expected `:` after parameter `{pname}` in function `{name}`"),
                    "annotate parameter with `: Type`",
                    format!("fn:{name}:param:{pname}:colon"),
                    None,
                );
                if !self.bump_recovery() {
                    break;
                }
                while !self.at_eof()
                    && !matches!(
                        self.peek().kind,
                        TokenKind::Comma | TokenKind::RParen | TokenKind::LBrace
                    )
                {
                    self.bump();
                }
                self.eat(&TokenKind::Comma);
                if self.peek().kind == TokenKind::LBrace {
                    break;
                }
                continue;
            }
            if let Some(ty) = self.parse_type_ref(&format!("fn:{name}:param:{pname}:type")) {
                params.push(ParamAst {
                    name: pname,
                    name_span: pname_span,
                    ty,
                });
            }
            if self.eat(&TokenKind::Comma).is_none() && self.peek().kind != TokenKind::RParen {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp,
                    format!("expected `,` or `)` in parameter list of `{name}`"),
                    "separate parameters with `,` and close with `)`",
                    format!("fn:{name}:param_sep:{}", params.len()),
                    None,
                );
                if !self.bump_recovery() {
                    break;
                }
                if self.peek().kind == TokenKind::LBrace {
                    break;
                }
            }
            if self.pos == iter_pos && !self.at_eof() {
                self.bump();
                if !self.bump_recovery() {
                    break;
                }
            }
        }
        if self.eat(&TokenKind::RParen).is_none() {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp,
                format!("expected `)` to close parameter list of `{name}`"),
                "close parameter list with `)`",
                format!("fn:{name}:rparen"),
                None,
            );
        }

        let ret_ty = if self.eat(&TokenKind::Arrow).is_some() {
            self.parse_type_ref(&format!("fn:{name}:ret_type"))
                .unwrap_or(TypeRef {
                    module: None,
                    name: "i32".to_owned(),
                    span: self.prev_end()..self.prev_end(),
                })
        } else {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp.clone(),
                format!("expected `-> Type` return annotation for function `{name}`"),
                "annotate function return type with `-> i32` (or another type)",
                format!("fn:{name}:arrow"),
                None,
            );
            TypeRef {
                module: None,
                name: "i32".to_owned(),
                span: sp,
            }
        };

        let body = if self.peek().kind == TokenKind::LBrace {
            self.parse_block()
        } else {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp.clone(),
                format!("expected `{{` to start body of function `{name}`"),
                "add a function body block `{ ... }`",
                format!("fn:{name}:body"),
                None,
            );
            self.sync_top_level();
            BlockAst {
                stmts: Vec::new(),
                span: sp,
            }
        };

        let end = body.span.end;
        Some(FnDecl {
            is_pub,
            name,
            name_span,
            params,
            ret_ty,
            body,
            span: start..end,
        })
    }

    pub(super) fn parse_type_ref(&mut self, anchor: &str) -> Option<TypeRef> {
        let first = match self.peek().kind.clone() {
            TokenKind::Ident(n) => {
                let tok = self.bump();
                (n, tok.span)
            }
            _ => {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp,
                    "expected type name",
                    "use `i32`, `i64`, `f64`, `bool`, or a struct name",
                    anchor.to_owned(),
                    None,
                );
                return None;
            }
        };
        if self.eat(&TokenKind::ColonColon).is_some() {
            match self.peek().kind.clone() {
                TokenKind::Ident(member) => {
                    let tok = self.bump();
                    Some(TypeRef {
                        module: Some(first.0),
                        name: member,
                        span: first.1.start..tok.span.end,
                    })
                }
                _ => {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp,
                        format!("expected type name after `{}::`", first.0),
                        "write a qualified struct type such as `mod::Name`",
                        format!("{anchor}:qual"),
                        None,
                    );
                    None
                }
            }
        } else {
            Some(TypeRef {
                module: None,
                name: first.0,
                span: first.1,
            })
        }
    }
}
