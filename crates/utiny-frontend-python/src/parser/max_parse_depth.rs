use super::*;

use utiny_frontends_common::DepthGuard;

pub(super) const MAX_PARSE_DEPTH: usize = 96;

pub fn parse_module(file: &str, src: &str, limits: DiagnosticLimits) -> (PyModule, DiagnosticBag) {
    let mut bag = DiagnosticBag::new(limits);
    let tokens = lex(file, src, &mut bag);
    let mut parser = Parser {
        file,
        tokens,
        pos: 0,
        depth: DepthGuard::new(MAX_PARSE_DEPTH),
        recovery_steps: 0,
        max_recovery: limits.max_recovery_steps,
        bag: &mut bag,
    };
    let body = parser.parse_file_stmts();
    (
        PyModule {
            file: file.to_owned(),
            body,
        },
        bag,
    )
}

pub(super) struct Parser<'a> {
    pub(super) file: &'a str,
    pub(super) tokens: Vec<Token>,
    pub(super) pos: usize,
    pub(super) depth: DepthGuard,
    pub(super) recovery_steps: usize,
    pub(super) max_recovery: usize,
    pub(super) bag: &'a mut DiagnosticBag,
}

impl<'a> Parser<'a> {
    pub(super) fn cur(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("lexer emits Eof"))
    }

    pub(super) fn peek(&self) -> &TokenKind {
        &self.cur().kind
    }

    pub(super) fn peek_at(&self, offset: usize) -> &TokenKind {
        self.tokens
            .get(self.pos + offset)
            .map(|t| &t.kind)
            .unwrap_or(&TokenKind::Eof)
    }

    pub(super) fn cur_span(&self) -> Span {
        self.cur().span.clone()
    }

    pub(super) fn prev_span(&self) -> Span {
        if self.pos > 0 {
            self.tokens[self.pos - 1].span.clone()
        } else {
            self.cur_span()
        }
    }

    pub(super) fn at_eof(&self) -> bool {
        matches!(self.peek(), TokenKind::Eof)
    }

    pub(super) fn advance(&mut self) -> Token {
        let tok = self.cur().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    pub(super) fn eat(&mut self, expected: &TokenKind) -> bool {
        if self.peek() == expected {
            self.advance();
            true
        } else {
            false
        }
    }

    pub(super) fn expect(&mut self, expected: &TokenKind, label: &str) -> bool {
        if self.peek() == expected {
            self.advance();
            true
        } else {
            let sp = self.cur_span();
            self.err_syntax(sp, format!("expected {label}"), format!("insert {label}"));
            false
        }
    }

    pub(super) fn expect_colon(&mut self, context: &str) -> bool {
        if self.eat(&TokenKind::Colon) {
            true
        } else {
            let sp = self.cur_span();
            let mut diag = Diagnostic::user_source_with_span(
                "E-PY-SYNTAX",
                "parse",
                format!("expected `:` after {context}"),
                SourceSpan {
                    file: self.file.to_owned(),
                    start: sp.start,
                    end: sp.end,
                },
                format!("add a trailing `:` at the end of the {context} header"),
            );
            diag.constraint_id = Some("py3.syntax.colon".to_owned());
            self.bag.push_boxed(diag);
            false
        }
    }

    pub(super) fn err_syntax(
        &mut self,
        span: Span,
        msg: impl Into<String>,
        help: impl Into<String>,
    ) {
        let diag = Diagnostic::user_source_with_span(
            "E-PY-SYNTAX",
            "parse",
            msg,
            SourceSpan {
                file: self.file.to_owned(),
                start: span.start,
                end: span.end,
            },
            help,
        );
        self.bag.push_boxed(diag);
    }

    pub(super) fn sync_to_stmt(&mut self) {
        self.recovery_steps += 1;
        if self.recovery_steps > self.max_recovery {
            self.pos = self.tokens.len().saturating_sub(1);
            return;
        }
        while !self.at_eof() {
            match self.peek() {
                TokenKind::Newline => {
                    self.advance();
                    break;
                }
                TokenKind::Dedent | TokenKind::Def | TokenKind::Class => break,
                _ => {
                    self.advance();
                }
            }
        }
    }

    fn parse_file_stmts(&mut self) -> Vec<Stmt> {
        let mut stmts = Vec::new();
        while !self.at_eof() {
            while self.eat(&TokenKind::Newline) {}
            if self.at_eof() {
                break;
            }
            if self.eat(&TokenKind::Dedent) || self.eat(&TokenKind::Indent) {
                continue;
            }
            let before = self.pos;
            self.parse_stmt_into(&mut stmts);
            if self.pos == before && !self.at_eof() {
                let sp = self.cur_span();
                self.err_syntax(sp, "unexpected token in statement", "check Python syntax");
                self.advance();
                self.sync_to_stmt();
            }
        }
        stmts
    }

    pub(super) fn parse_suite(&mut self) -> Vec<Stmt> {
        if !self.depth.enter() {
            let sp = self.cur_span();
            self.err_syntax(sp, "maximum nesting depth exceeded", "reduce block nesting");
            self.sync_to_stmt();
            return Vec::new();
        }
        let mut out = Vec::new();
        if self.eat(&TokenKind::Newline) {
            while self.eat(&TokenKind::Newline) {}
            if !self.eat(&TokenKind::Indent) {
                let sp = self.cur_span();
                let diag = Diagnostic::user_source_with_span(
                    "E-PY-INDENT",
                    "lex",
                    "expected an indented block",
                    SourceSpan {
                        file: self.file.to_owned(),
                        start: sp.start,
                        end: sp.end,
                    },
                    "indent the body statements under the compound header",
                );
                self.bag.push_boxed(diag);
                self.depth.leave();
                return out;
            }
            while !self.at_eof() && !matches!(self.peek(), TokenKind::Dedent) {
                while self.eat(&TokenKind::Newline) {}
                if self.at_eof() || matches!(self.peek(), TokenKind::Dedent) {
                    break;
                }
                let before = self.pos;
                self.parse_stmt_into(&mut out);
                if self.pos == before && !self.at_eof() && !matches!(self.peek(), TokenKind::Dedent)
                {
                    let sp = self.cur_span();
                    self.err_syntax(sp, "unexpected token in block", "check Python syntax");
                    self.advance();
                    self.sync_to_stmt();
                }
            }
            self.eat(&TokenKind::Dedent);
        } else {
            // Single-line suite: `simple_stmt (; simple_stmt)* [;] NEWLINE`
            self.parse_simple_stmt_line(&mut out);
        }
        self.depth.leave();
        out
    }

    fn parse_stmt_into(&mut self, out: &mut Vec<Stmt>) {
        match self.peek() {
            TokenKind::At => {
                if let Some(s) = self.parse_decorated() {
                    out.push(s);
                }
            }
            TokenKind::Def => {
                if let Some(s) = self.parse_funcdef(Vec::new()) {
                    out.push(s);
                }
            }
            TokenKind::Async => {
                let sp = self.cur_span();
                self.advance();
                self.err_syntax(
                    sp,
                    "`async`/`await` syntax is not supported in deterministic `py3/0.1`",
                    "write synchronous deterministic Python functions",
                );
                self.sync_to_stmt();
            }
            TokenKind::Class => {
                if let Some(s) = self.parse_classdef(Vec::new()) {
                    out.push(s);
                }
            }
            TokenKind::If => out.push(self.parse_if()),
            TokenKind::While => out.push(self.parse_while()),
            TokenKind::For => out.push(self.parse_for()),
            TokenKind::With => out.push(self.parse_with()),
            TokenKind::Try => out.push(self.parse_try()),
            _ => self.parse_simple_stmt_line(out),
        }
    }
}
