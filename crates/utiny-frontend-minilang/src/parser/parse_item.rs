use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_item(&mut self) -> Option<Item> {
        let start = self.peek().span.start;
        let is_pub = self.eat(&TokenKind::Pub).is_some();
        match self.peek().kind {
            TokenKind::Struct => self.parse_struct(is_pub).map(Item::Struct),
            TokenKind::Fn => self.parse_fn(is_pub, start).map(Item::Function),
            _ => {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp,
                    "expected `fn` or `struct` after `pub`",
                    "declare a public function (`pub fn ...`) or struct (`pub struct ...`)",
                    format!("item:after_pub:{}", self.recovery.steps()),
                    None,
                );
                self.sync_top_level();
                None
            }
        }
    }

    fn parse_struct(&mut self, is_pub: bool) -> Option<StructDecl> {
        self.bump(); // `struct`
        let (name, name_span) = match self.peek().kind.clone() {
            TokenKind::Ident(n) => {
                let tok = self.bump();
                (n, tok.span)
            }
            _ => {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp,
                    "expected struct name after `struct`",
                    "write `struct Name { field: Type }`",
                    format!("struct:name:{}", self.recovery.steps()),
                    None,
                );
                self.sync_top_level();
                return None;
            }
        };
        if self.eat(&TokenKind::LBrace).is_none() {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp,
                format!("expected `{{` after `struct {name}`"),
                "enclose struct fields in `{ ... }`",
                format!("struct:{name}:lbrace"),
                None,
            );
            self.sync_top_level();
            return None;
        }
        let mut fields = Vec::new();
        while !self.at_eof() && self.peek().kind != TokenKind::RBrace {
            let iter_pos = self.pos;
            let (fname, fname_span) = match self.peek().kind.clone() {
                TokenKind::Ident(n) => {
                    let tok = self.bump();
                    (n, tok.span)
                }
                _ => {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp,
                        format!("expected field name in `struct {name}`"),
                        "declare fields as `name: Type,`",
                        format!("struct:{name}:field:{}", fields.len()),
                        None,
                    );
                    if !self.bump_recovery() {
                        break;
                    }
                    while !self.at_eof()
                        && !matches!(
                            self.peek().kind,
                            TokenKind::Comma | TokenKind::Semi | TokenKind::RBrace
                        )
                    {
                        self.bump();
                    }
                    self.eat(&TokenKind::Comma);
                    self.eat(&TokenKind::Semi);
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
                    format!("expected `:` after field `{fname}` in `struct {name}`"),
                    "specify field type as `name: Type`",
                    format!("struct:{name}:field:{fname}:colon"),
                    None,
                );
                if !self.bump_recovery() {
                    break;
                }
                while !self.at_eof()
                    && !matches!(
                        self.peek().kind,
                        TokenKind::Comma | TokenKind::Semi | TokenKind::RBrace
                    )
                {
                    self.bump();
                }
                self.eat(&TokenKind::Comma);
                self.eat(&TokenKind::Semi);
                continue;
            }
            if let Some(ty) = self.parse_type_ref(&format!("struct:{name}:field:{fname}:type")) {
                let fspan = fname_span.start..ty.span.end;
                fields.push(StructFieldAst {
                    name: fname,
                    name_span: fname_span,
                    ty,
                    span: fspan,
                });
            }
            if self.eat(&TokenKind::Comma).is_none()
                && self.eat(&TokenKind::Semi).is_none()
                && self.peek().kind != TokenKind::RBrace
            {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp,
                    format!("expected `,` or `}}` in `struct {name}`"),
                    "separate struct fields with `,` or `;`",
                    format!("struct:{name}:sep:{}", fields.len()),
                    None,
                );
                if !self.bump_recovery() {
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
        if self.eat(&TokenKind::RBrace).is_none() {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp,
                format!("unclosed `struct {name}` declaration"),
                "add closing `}` for the struct definition",
                format!("struct:{name}:rbrace"),
                None,
            );
        }
        Some(StructDecl {
            is_pub,
            name,
            name_span,
            fields,
        })
    }
}
