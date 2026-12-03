//! Error-recovering recursive-descent parser for `minilang/0.1`.

use std::ops::Range;

use utiny_core::diagnostic::{Diagnostic, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;

use super::ast::{
    BinaryOp, BlockAst, CastTarget, Expr, ExprKind, FileAst, FnDecl, ImportDecl, Item, ParamAst,
    Stmt, StructDecl, StructFieldAst, StructLitField, TypeRef, UnaryOp,
};
use super::lexer::{Token, TokenKind, lex_file};

const MAX_PARSE_DEPTH: usize = 256;

pub fn parse_file(file: &str, src: &str, bag: &mut DiagnosticBag) -> FileAst {
    let tokens = lex_file(file, src, bag);
    let max_recovery_steps = bag.limits().max_recovery_steps;
    let mut parser = Parser {
        file,
        src_len: src.len(),
        tokens,
        pos: 0,
        bag,
        recovery_steps: 0,
        max_recovery_steps,
        current_fn: String::new(),
        stmt_counter: 0,
        depth: 0,
    };
    parser.parse_file()
}

struct Parser<'a> {
    file: &'a str,
    src_len: usize,
    tokens: Vec<Token>,
    pos: usize,
    bag: &'a mut DiagnosticBag,
    recovery_steps: usize,
    max_recovery_steps: usize,
    current_fn: String,
    stmt_counter: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("lexer emits Eof"))
    }

    fn peek_next(&self) -> &Token {
        self.tokens
            .get(self.pos + 1)
            .unwrap_or_else(|| self.tokens.last().expect("lexer emits Eof"))
    }

    fn peek_at(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().expect("lexer emits Eof"))
    }

    fn prev_end(&self) -> usize {
        if self.pos > 0 {
            self.tokens[self.pos - 1].span.end.min(self.src_len)
        } else {
            0
        }
    }

    fn at_eof(&self) -> bool {
        matches!(self.peek().kind, TokenKind::Eof)
    }

    fn bump(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, expected: &TokenKind) -> Option<Token> {
        if &self.peek().kind == expected {
            Some(self.bump())
        } else {
            None
        }
    }

    fn bump_recovery(&mut self) -> bool {
        if self.recovery_steps >= self.max_recovery_steps {
            // Drain to EOF to guarantee bounded termination on pathological inputs.
            self.pos = self.tokens.len().saturating_sub(1);
            return false;
        }
        self.recovery_steps += 1;
        true
    }

    fn emit_syntax(
        &mut self,
        span: Range<usize>,
        message: impl Into<String>,
        help: impl Into<String>,
        anchor: String,
        constraint_id: Option<&str>,
    ) {
        let mut diag = Diagnostic::user_source_with_span(
            "E-MINILANG-SYNTAX",
            "parse",
            message,
            SourceSpan {
                file: self.file.to_owned(),
                start: span.start.min(self.src_len),
                end: span.end.min(self.src_len),
            },
            help,
        );
        diag.anchor = Some(anchor);
        if let Some(cid) = constraint_id {
            diag.constraint_id = Some(cid.to_owned());
        }
        self.bag.push_boxed(diag);
    }

    fn parse_file(&mut self) -> FileAst {
        let mut imports = Vec::new();
        let mut items = Vec::new();

        // Optional `module <ident>;`
        if self.peek().kind == TokenKind::Module {
            self.bump();
            match self.peek().kind {
                TokenKind::Ident(_) => {
                    self.bump();
                    if self.eat(&TokenKind::Semi).is_none() {
                        let insert = self.prev_end();
                        self.emit_syntax(
                            insert..insert,
                            "expected `;` after module declaration",
                            "insert `;` after the module name",
                            "module:semicolon".to_owned(),
                            Some("minilang.syntax.semicolon"),
                        );
                    }
                }
                _ => {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp,
                        "expected module identifier after `module`",
                        "write `module <name>;`",
                        "module:name".to_owned(),
                        None,
                    );
                    self.sync_top_level();
                }
            }
        }

        while !self.at_eof() {
            let start_pos = self.pos;
            match self.peek().kind {
                TokenKind::Import => {
                    if let Some(imp) = self.parse_import() {
                        imports.push(imp);
                    }
                }
                TokenKind::Pub | TokenKind::Struct | TokenKind::Fn => {
                    if let Some(item) = self.parse_item() {
                        items.push(item);
                    }
                }
                TokenKind::Semi => {
                    self.bump();
                }
                _ => {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp,
                        "unexpected token at top level",
                        "expected `import`, `struct`, or `fn` declaration",
                        format!("top:unexpected:{}", self.recovery_steps),
                        None,
                    );
                    self.sync_top_level();
                }
            }
            if self.pos == start_pos && !self.at_eof() {
                self.bump();
                if !self.bump_recovery() {
                    break;
                }
            }
        }

        FileAst {
            file: self.file.to_owned(),
            imports,
            items,
        }
    }

    fn sync_top_level(&mut self) {
        if !self.bump_recovery() {
            return;
        }
        let start_pos = self.pos;
        while !self.at_eof() {
            if matches!(
                self.peek().kind,
                TokenKind::Import | TokenKind::Pub | TokenKind::Struct | TokenKind::Fn
            ) && self.pos > start_pos
            {
                break;
            }
            let tok = self.bump();
            if matches!(tok.kind, TokenKind::Semi | TokenKind::RBrace) {
                break;
            }
        }
    }

    fn sync_stmt(&mut self) {
        if !self.bump_recovery() {
            return;
        }
        let start_pos = self.pos;
        while !self.at_eof() {
            if matches!(self.peek().kind, TokenKind::RBrace) {
                if self.pos == start_pos {
                    // Caller owns closing `}` of block; stop without consuming it.
                    break;
                }
                break;
            }
            if self.pos > start_pos
                && matches!(
                    self.peek().kind,
                    TokenKind::Let
                        | TokenKind::If
                        | TokenKind::While
                        | TokenKind::Return
                        | TokenKind::Pub
                        | TokenKind::Fn
                        | TokenKind::Struct
                )
            {
                break;
            }
            let tok = self.bump();
            if tok.kind == TokenKind::Semi {
                break;
            }
        }
    }

    fn parse_import(&mut self) -> Option<ImportDecl> {
        self.bump();
        match self.peek().kind.clone() {
            TokenKind::Ident(module_name) => {
                let name_tok = self.bump();
                if self.eat(&TokenKind::Semi).is_none() {
                    let insert = self.prev_end();
                    self.emit_syntax(
                        insert..insert,
                        format!("expected `;` after `import {module_name}`"),
                        "insert `;` after the import statement",
                        format!("import:{module_name}:semicolon"),
                        Some("minilang.syntax.semicolon"),
                    );
                }
                Some(ImportDecl {
                    module_name,
                    name_span: name_tok.span,
                })
            }
            _ => {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp,
                    "expected module name after `import`",
                    "write `import <module_name>;`",
                    format!("import:missing_name:{}", self.recovery_steps),
                    None,
                );
                self.sync_top_level();
                None
            }
        }
    }

    fn parse_item(&mut self) -> Option<Item> {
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
                    format!("item:after_pub:{}", self.recovery_steps),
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
                    format!("struct:name:{}", self.recovery_steps),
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

    fn parse_fn(&mut self, is_pub: bool, start: usize) -> Option<FnDecl> {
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
                    format!("fn:name:{}", self.recovery_steps),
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

    fn parse_type_ref(&mut self, anchor: &str) -> Option<TypeRef> {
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

    fn parse_block(&mut self) -> BlockAst {
        if self.depth >= MAX_PARSE_DEPTH {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp.clone(),
                "maximum block nesting depth exceeded",
                "simplify deeply nested blocks",
                format!("fn:{}:max_depth", self.current_fn),
                None,
            );
            self.pos = self.tokens.len().saturating_sub(1);
            return BlockAst {
                stmts: Vec::new(),
                span: sp,
            };
        }
        self.depth += 1;
        let start = self.bump().span.start; // `{`
        let mut stmts = Vec::new();
        while !self.at_eof() && self.peek().kind != TokenKind::RBrace {
            let before = self.pos;
            if let Some(stmt) = self.parse_stmt() {
                stmts.push(stmt);
            }
            if self.pos == before && !self.at_eof() && self.peek().kind != TokenKind::RBrace {
                self.bump();
                if !self.bump_recovery() {
                    break;
                }
            }
        }
        let end = if let Some(rb) = self.eat(&TokenKind::RBrace) {
            rb.span.end
        } else {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp,
                "unclosed block `{`",
                "insert closing `}`",
                format!("fn:{}:unclosed_block", self.current_fn),
                None,
            );
            self.prev_end()
        };
        self.depth -= 1;
        BlockAst {
            stmts,
            span: start..end,
        }
    }

    fn expect_semicolon(&mut self, stmt_idx: usize, context: &str) -> usize {
        if let Some(semi) = self.eat(&TokenKind::Semi) {
            return semi.span.end;
        }
        let insert = self.prev_end();
        self.emit_syntax(
            insert..insert,
            format!("expected `;` after {context}"),
            "insert `;` at the end of the statement",
            format!("fn:{}/stmt:{stmt_idx}/semicolon", self.current_fn),
            Some("minilang.syntax.semicolon"),
        );
        // Only skip tokens if the next token does NOT clearly begin a valid statement or close block.
        if !matches!(
            self.peek().kind,
            TokenKind::RBrace
                | TokenKind::Let
                | TokenKind::If
                | TokenKind::While
                | TokenKind::Return
                | TokenKind::Ident(_)
                | TokenKind::Eof
        ) {
            self.sync_stmt();
        }
        insert
    }

    fn parse_stmt(&mut self) -> Option<Stmt> {
        self.stmt_counter += 1;
        let stmt_idx = self.stmt_counter;
        match self.peek().kind.clone() {
            TokenKind::Semi => {
                self.bump();
                None
            }
            TokenKind::Let => {
                self.bump();
                let (name, name_span) = match self.peek().kind.clone() {
                    TokenKind::Ident(n) => {
                        let tok = self.bump();
                        (n, tok.span)
                    }
                    _ => {
                        let sp = self.peek().span.clone();
                        self.emit_syntax(
                            sp,
                            "expected variable name after `let`",
                            "write `let name: Type = expr;`",
                            format!("fn:{}/stmt:{stmt_idx}/let_name", self.current_fn),
                            None,
                        );
                        self.sync_stmt();
                        return None;
                    }
                };
                let ty = if self.eat(&TokenKind::Colon).is_some() {
                    self.parse_type_ref(&format!("fn:{}/stmt:{stmt_idx}/let_type", self.current_fn))
                } else {
                    None
                };
                if self.eat(&TokenKind::Eq).is_none() {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp,
                        format!("expected `=` in `let {name}` binding"),
                        "initialize the variable with `= expr;`",
                        format!("fn:{}/stmt:{stmt_idx}/let_eq", self.current_fn),
                        None,
                    );
                    self.sync_stmt();
                    return None;
                }
                let init = self.parse_expr(true);
                self.expect_semicolon(stmt_idx, "let binding");
                Some(Stmt::Let {
                    name,
                    name_span,
                    ty,
                    init,
                })
            }
            TokenKind::If => Some(self.parse_if(stmt_idx)),
            TokenKind::While => {
                self.bump();
                let cond = self.parse_expr(false);
                let body = if self.peek().kind == TokenKind::LBrace {
                    self.parse_block()
                } else {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp.clone(),
                        "expected `{` after `while` condition",
                        "enclose the loop body in `{ ... }`",
                        format!("fn:{}/stmt:{stmt_idx}/while_body", self.current_fn),
                        None,
                    );
                    self.sync_stmt();
                    BlockAst {
                        stmts: Vec::new(),
                        span: sp,
                    }
                };
                Some(Stmt::While { cond, body })
            }
            TokenKind::Return => {
                self.bump();
                let value = self.parse_expr(true);
                self.expect_semicolon(stmt_idx, "return statement");
                Some(Stmt::Return { value })
            }
            TokenKind::Ident(target) if self.peek_next().kind == TokenKind::Eq => {
                let target_tok = self.bump();
                self.bump(); // `=`
                let value = self.parse_expr(true);
                self.expect_semicolon(stmt_idx, "assignment statement");
                Some(Stmt::Assign {
                    target,
                    target_span: target_tok.span,
                    value,
                })
            }
            _ => {
                let expr = self.parse_expr(true);
                if matches!(expr.kind, ExprKind::Error) {
                    self.sync_stmt();
                    return None;
                }
                self.expect_semicolon(stmt_idx, "expression statement");
                Some(Stmt::Expr { expr })
            }
        }
    }

    fn parse_if(&mut self, stmt_idx: usize) -> Stmt {
        let start = self.bump().span.start; // `if`
        let cond = self.parse_expr(false);
        let then_block = if self.peek().kind == TokenKind::LBrace {
            self.parse_block()
        } else {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp.clone(),
                "expected `{` after `if` condition",
                "enclose the `if` branch in `{ ... }`",
                format!("fn:{}/stmt:{stmt_idx}/if_body", self.current_fn),
                None,
            );
            self.sync_stmt();
            BlockAst {
                stmts: Vec::new(),
                span: sp,
            }
        };
        let else_block = if self.eat(&TokenKind::Else).is_some() {
            if self.peek().kind == TokenKind::If {
                let nested_if = self.parse_if(stmt_idx);
                let nspan = match &nested_if {
                    Stmt::If { span, .. } => span.clone(),
                    _ => unreachable!(),
                };
                Some(BlockAst {
                    stmts: vec![nested_if],
                    span: nspan,
                })
            } else if self.peek().kind == TokenKind::LBrace {
                Some(self.parse_block())
            } else {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp.clone(),
                    "expected `{` or `if` after `else`",
                    "enclose the `else` branch in `{ ... }`",
                    format!("fn:{}/stmt:{stmt_idx}/else_body", self.current_fn),
                    None,
                );
                self.sync_stmt();
                Some(BlockAst {
                    stmts: Vec::new(),
                    span: sp,
                })
            }
        } else {
            None
        };
        let end = else_block
            .as_ref()
            .map(|b| b.span.end)
            .unwrap_or(then_block.span.end);
        Stmt::If {
            cond,
            then_block,
            else_block,
            span: start..end,
        }
    }

    fn parse_expr(&mut self, allow_struct_lit: bool) -> Expr {
        if self.depth >= MAX_PARSE_DEPTH {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp.clone(),
                "maximum expression nesting depth exceeded",
                "simplify deeply nested expressions",
                format!("fn:{}:max_expr_depth", self.current_fn),
                None,
            );
            self.pos = self.tokens.len().saturating_sub(1);
            return Expr {
                kind: ExprKind::Error,
                span: sp,
            };
        }
        self.depth += 1;
        let expr = self.parse_or(allow_struct_lit);
        self.depth -= 1;
        expr
    }

    fn parse_or(&mut self, allow_struct_lit: bool) -> Expr {
        let mut lhs = self.parse_and(allow_struct_lit);
        while self.eat(&TokenKind::OrOr).is_some() {
            let rhs = self.parse_and(allow_struct_lit);
            let span = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::Or,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        lhs
    }

    fn parse_and(&mut self, allow_struct_lit: bool) -> Expr {
        let mut lhs = self.parse_eq(allow_struct_lit);
        while self.eat(&TokenKind::AndAnd).is_some() {
            let rhs = self.parse_eq(allow_struct_lit);
            let span = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::And,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        lhs
    }

    fn parse_eq(&mut self, allow_struct_lit: bool) -> Expr {
        let mut lhs = self.parse_cmp(allow_struct_lit);
        loop {
            let op = match self.peek().kind {
                TokenKind::EqEq => BinaryOp::Eq,
                TokenKind::NotEq => BinaryOp::Ne,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_cmp(allow_struct_lit);
            let span = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        lhs
    }

    fn parse_cmp(&mut self, allow_struct_lit: bool) -> Expr {
        let mut lhs = self.parse_add(allow_struct_lit);
        loop {
            let op = match self.peek().kind {
                TokenKind::Lt => BinaryOp::Lt,
                TokenKind::LtEq => BinaryOp::Le,
                TokenKind::Gt => BinaryOp::Gt,
                TokenKind::GtEq => BinaryOp::Ge,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_add(allow_struct_lit);
            let span = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        lhs
    }

    fn parse_add(&mut self, allow_struct_lit: bool) -> Expr {
        let mut lhs = self.parse_mul(allow_struct_lit);
        loop {
            let op = match self.peek().kind {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_mul(allow_struct_lit);
            let span = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        lhs
    }

    fn parse_mul(&mut self, allow_struct_lit: bool) -> Expr {
        let mut lhs = self.parse_unary(allow_struct_lit);
        loop {
            let op = match self.peek().kind {
                TokenKind::Star => BinaryOp::Mul,
                TokenKind::Slash => BinaryOp::Div,
                TokenKind::Percent => BinaryOp::Rem,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_unary(allow_struct_lit);
            let span = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        lhs
    }

    fn parse_unary(&mut self, allow_struct_lit: bool) -> Expr {
        match self.peek().kind {
            TokenKind::Minus => {
                let start = self.bump().span.start;
                let inner = self.parse_unary(allow_struct_lit);
                let span = start..inner.span.end;
                Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(inner),
                    },
                    span,
                }
            }
            TokenKind::Bang => {
                let start = self.bump().span.start;
                let inner = self.parse_unary(allow_struct_lit);
                let span = start..inner.span.end;
                Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(inner),
                    },
                    span,
                }
            }
            _ => self.parse_postfix(allow_struct_lit),
        }
    }

    fn parse_postfix(&mut self, allow_struct_lit: bool) -> Expr {
        let mut expr = self.parse_primary(allow_struct_lit);
        while self.eat(&TokenKind::Dot).is_some() {
            match self.peek().kind.clone() {
                TokenKind::Ident(field) => {
                    let tok = self.bump();
                    let span = expr.span.start..tok.span.end;
                    expr = Expr {
                        kind: ExprKind::FieldAccess {
                            base: Box::new(expr),
                            field,
                            field_span: tok.span,
                        },
                        span,
                    };
                }
                _ => {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp,
                        "expected field name after `.`",
                        "provide a struct field identifier after `.`",
                        format!("fn:{}:field_access", self.current_fn),
                        None,
                    );
                    break;
                }
            }
        }
        expr
    }

    fn parse_primary(&mut self, allow_struct_lit: bool) -> Expr {
        match self.peek().kind.clone() {
            TokenKind::IntLit(v) => {
                let tok = self.bump();
                Expr {
                    kind: ExprKind::IntLit(v),
                    span: tok.span,
                }
            }
            TokenKind::FloatLit(v) => {
                let tok = self.bump();
                Expr {
                    kind: ExprKind::FloatLit(v),
                    span: tok.span,
                }
            }
            TokenKind::True => {
                let tok = self.bump();
                Expr {
                    kind: ExprKind::BoolLit(true),
                    span: tok.span,
                }
            }
            TokenKind::False => {
                let tok = self.bump();
                Expr {
                    kind: ExprKind::BoolLit(false),
                    span: tok.span,
                }
            }
            TokenKind::LParen => {
                let start = self.bump().span.start;
                let inner = self.parse_expr(true);
                let end = if let Some(rp) = self.eat(&TokenKind::RParen) {
                    rp.span.end
                } else {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp,
                        "expected closing `)`",
                        "close the parenthesized expression with `)`",
                        format!("fn:{}:rparen", self.current_fn),
                        None,
                    );
                    inner.span.end
                };
                Expr {
                    kind: inner.kind,
                    span: start..end,
                }
            }
            TokenKind::Ident(name) => {
                let tok = self.bump();
                let start = tok.span.start;

                // Explicit numeric conversion: `i32(expr)`, `i64(expr)`, `f64(expr)`
                if self.peek().kind == TokenKind::LParen {
                    if let Some(target) = match name.as_str() {
                        "i32" => Some(CastTarget::I32),
                        "i64" => Some(CastTarget::I64),
                        "f64" => Some(CastTarget::F64),
                        _ => None,
                    } {
                        self.bump(); // `(`
                        let inner = self.parse_expr(true);
                        let end = if let Some(rp) = self.eat(&TokenKind::RParen) {
                            rp.span.end
                        } else {
                            let sp = self.peek().span.clone();
                            self.emit_syntax(
                                sp,
                                format!("expected `)` after `{}()` conversion", target.as_str()),
                                "close the explicit conversion with `)`",
                                format!("fn:{}:cast_rparen", self.current_fn),
                                None,
                            );
                            inner.span.end
                        };
                        return Expr {
                            kind: ExprKind::Cast {
                                target,
                                expr: Box::new(inner),
                            },
                            span: start..end,
                        };
                    }
                    // Local function call: `callee(args...)`
                    return self.parse_call_args(None, name, tok.span, start);
                }

                // Cross-module qualified expression: `mod::name(...)` or `mod::Struct { ... }`
                if self.eat(&TokenKind::ColonColon).is_some() {
                    let (member, member_span) = match self.peek().kind.clone() {
                        TokenKind::Ident(m) => {
                            let mt = self.bump();
                            (m, mt.span)
                        }
                        _ => {
                            let sp = self.peek().span.clone();
                            self.emit_syntax(
                                sp.clone(),
                                format!("expected identifier after `{name}::`"),
                                "write `module::symbol(...)` or `module::Struct { ... }`",
                                format!("fn:{}:qual_ident", self.current_fn),
                                None,
                            );
                            return Expr {
                                kind: ExprKind::Error,
                                span: start..sp.end,
                            };
                        }
                    };
                    let full_name_span = start..member_span.end;
                    if self.peek().kind == TokenKind::LParen {
                        return self.parse_call_args(Some(name), member, full_name_span, start);
                    }
                    if allow_struct_lit && self.peek().kind == TokenKind::LBrace {
                        return self.parse_struct_lit(Some(name), member, full_name_span, start);
                    }
                    self.emit_syntax(
                        full_name_span.clone(),
                        format!(
                            "expected `(` for call or `{{` for struct literal after `{name}::{member}`"
                        ),
                        "invoke the imported function with `(...)` or construct the struct with `{ ... }`",
                        format!("fn:{}:qual_expr", self.current_fn),
                        None,
                    );
                    return Expr {
                        kind: ExprKind::Error,
                        span: full_name_span,
                    };
                }

                // Local struct literal: `Point { x: 1, y: 2 }`
                if allow_struct_lit && self.peek().kind == TokenKind::LBrace {
                    // Guard: check `{ }` or `{ ident : ... }` so malformed blocks don't confuse struct lits.
                    let looks_like_struct_lit = matches!(self.peek_next().kind, TokenKind::RBrace)
                        || (matches!(self.peek_next().kind, TokenKind::Ident(_))
                            && matches!(self.peek_at(2).kind, TokenKind::Colon));
                    if looks_like_struct_lit {
                        return self.parse_struct_lit(None, name, tok.span, start);
                    }
                }

                Expr {
                    kind: ExprKind::Ident(name),
                    span: tok.span,
                }
            }
            _ => {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp.clone(),
                    "expected expression",
                    "provide a valid expression",
                    format!("fn:{}/stmt:{}/expr", self.current_fn, self.stmt_counter),
                    None,
                );
                Expr {
                    kind: ExprKind::Error,
                    span: sp,
                }
            }
        }
    }

    fn parse_call_args(
        &mut self,
        module: Option<String>,
        callee: String,
        callee_span: Range<usize>,
        start: usize,
    ) -> Expr {
        self.bump(); // `(`
        let mut args = Vec::new();
        while !self.at_eof() && self.peek().kind != TokenKind::RParen {
            let before = self.pos;
            args.push(self.parse_expr(true));
            if self.eat(&TokenKind::Comma).is_none() && self.peek().kind != TokenKind::RParen {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp,
                    format!("expected `,` or `)` in call to `{callee}`"),
                    "separate call arguments with `,` and close with `)`",
                    format!("fn:{}:call:{callee}:sep", self.current_fn),
                    None,
                );
                if !self.bump_recovery() {
                    break;
                }
                while !self.at_eof()
                    && !matches!(
                        self.peek().kind,
                        TokenKind::Comma | TokenKind::RParen | TokenKind::Semi | TokenKind::RBrace
                    )
                {
                    self.bump();
                }
                if self.eat(&TokenKind::Comma).is_none() {
                    break;
                }
            }
            if self.pos == before && !self.at_eof() {
                self.bump();
                if !self.bump_recovery() {
                    break;
                }
            }
        }
        let end = if let Some(rp) = self.eat(&TokenKind::RParen) {
            rp.span.end
        } else {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp,
                format!("unclosed argument list in call to `{callee}`"),
                "close the function call with `)`",
                format!("fn:{}:call:{callee}:rparen", self.current_fn),
                None,
            );
            self.prev_end()
        };
        Expr {
            kind: ExprKind::Call {
                module,
                callee,
                callee_span,
                args,
            },
            span: start..end,
        }
    }

    fn parse_struct_lit(
        &mut self,
        module: Option<String>,
        name: String,
        name_span: Range<usize>,
        start: usize,
    ) -> Expr {
        self.bump(); // `{`
        let mut fields = Vec::new();
        while !self.at_eof() && self.peek().kind != TokenKind::RBrace {
            let before = self.pos;
            let (fname, fname_span) = match self.peek().kind.clone() {
                TokenKind::Ident(n) => {
                    let tok = self.bump();
                    (n, tok.span)
                }
                _ => {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp,
                        format!("expected field name in `{name}` struct literal"),
                        "write struct fields as `field: value`",
                        format!("fn:{}:struct_lit:{name}:field", self.current_fn),
                        None,
                    );
                    if !self.bump_recovery() {
                        break;
                    }
                    while !self.at_eof()
                        && !matches!(
                            self.peek().kind,
                            TokenKind::Comma | TokenKind::RBrace | TokenKind::Semi
                        )
                    {
                        self.bump();
                    }
                    if self.eat(&TokenKind::Comma).is_none() {
                        break;
                    }
                    continue;
                }
            };
            if self.eat(&TokenKind::Colon).is_none() {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp,
                    format!("expected `:` after field `{fname}` in `{name}` literal"),
                    "write `field: value`",
                    format!("fn:{}:struct_lit:{name}:{fname}:colon", self.current_fn),
                    None,
                );
                if !self.bump_recovery() {
                    break;
                }
                continue;
            }
            let value = self.parse_expr(true);
            fields.push(StructLitField {
                name: fname,
                name_span: fname_span,
                value,
            });
            if self.eat(&TokenKind::Comma).is_none() && self.peek().kind != TokenKind::RBrace {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp,
                    format!("expected `,` or `}}` in `{name}` struct literal"),
                    "separate struct literal fields with `,`",
                    format!("fn:{}:struct_lit:{name}:sep", self.current_fn),
                    None,
                );
                if !self.bump_recovery() {
                    break;
                }
            }
            if self.pos == before && !self.at_eof() {
                self.bump();
                if !self.bump_recovery() {
                    break;
                }
            }
        }
        let end = if let Some(rb) = self.eat(&TokenKind::RBrace) {
            rb.span.end
        } else {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp,
                format!("unclosed `{name}` struct literal"),
                "close the struct literal with `}`",
                format!("fn:{}:struct_lit:{name}:rbrace", self.current_fn),
                None,
            );
            self.prev_end()
        };
        Expr {
            kind: ExprKind::StructLit {
                module,
                name,
                name_span,
                fields,
            },
            span: start..end,
        }
    }
}
