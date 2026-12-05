use super::*;

pub(super) const MAX_PARSE_DEPTH: usize = 256;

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

pub(super) struct Parser<'a> {
    file: &'a str,
    src_len: usize,
    pub(super) tokens: Vec<Token>,
    pub(super) pos: usize,
    bag: &'a mut DiagnosticBag,
    pub(super) recovery_steps: usize,
    max_recovery_steps: usize,
    pub(super) current_fn: String,
    pub(super) stmt_counter: usize,
    pub(super) depth: usize,
}

impl<'a> Parser<'a> {
    pub(super) fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("lexer emits Eof"))
    }

    pub(super) fn peek_next(&self) -> &Token {
        self.tokens
            .get(self.pos + 1)
            .unwrap_or_else(|| self.tokens.last().expect("lexer emits Eof"))
    }

    pub(super) fn peek_at(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().expect("lexer emits Eof"))
    }

    pub(super) fn prev_end(&self) -> usize {
        if self.pos > 0 {
            self.tokens[self.pos - 1].span.end.min(self.src_len)
        } else {
            0
        }
    }

    pub(super) fn at_eof(&self) -> bool {
        matches!(self.peek().kind, TokenKind::Eof)
    }

    pub(super) fn bump(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    pub(super) fn eat(&mut self, expected: &TokenKind) -> Option<Token> {
        if &self.peek().kind == expected {
            Some(self.bump())
        } else {
            None
        }
    }

    pub(super) fn bump_recovery(&mut self) -> bool {
        if self.recovery_steps >= self.max_recovery_steps {
            // Drain to EOF to guarantee bounded termination on pathological inputs.
            self.pos = self.tokens.len().saturating_sub(1);
            return false;
        }
        self.recovery_steps += 1;
        true
    }

    pub(super) fn emit_syntax(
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

    pub(super) fn sync_top_level(&mut self) {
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

    pub(super) fn sync_stmt(&mut self) {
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
}
