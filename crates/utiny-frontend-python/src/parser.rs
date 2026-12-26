//! Python 3.12+ recursive-descent & Pratt parser with bounded error recovery (`SPEC-PY-001 AC-PY-02`).

use utiny_frontends_common::DepthGuard;

use super::ast::{
    Alias, Arg, Arguments, BinOp, BoolOp, ClassDef, CmpOp, Comprehension, Constant, ExceptHandler,
    Expr, ExprKind, FStringPart, FunctionDef, Keyword, PyModule, Span, Stmt, StmtKind, TypeParam,
    UnaryOp, WithItem,
};
use super::lexer::{Token, TokenKind, lex, lex_fragment, unescape_fstring_chunk};
use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;

// --- max_parse_depth ---
const MAX_PARSE_DEPTH: usize = 96;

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

struct Parser<'a> {
    file: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    depth: DepthGuard,
    recovery_steps: usize,
    max_recovery: usize,
    bag: &'a mut DiagnosticBag,
}

impl<'a> Parser<'a> {
    fn cur(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("lexer emits Eof"))
    }

    fn peek(&self) -> &TokenKind {
        &self.cur().kind
    }

    fn peek_at(&self, offset: usize) -> &TokenKind {
        self.tokens
            .get(self.pos + offset)
            .map(|t| &t.kind)
            .unwrap_or(&TokenKind::Eof)
    }

    fn cur_span(&self) -> Span {
        self.cur().span.clone()
    }

    fn prev_span(&self) -> Span {
        if self.pos > 0 {
            self.tokens[self.pos - 1].span.clone()
        } else {
            self.cur_span()
        }
    }

    fn at_eof(&self) -> bool {
        matches!(self.peek(), TokenKind::Eof)
    }

    fn advance(&mut self) -> Token {
        let tok = self.cur().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, expected: &TokenKind) -> bool {
        if self.peek() == expected {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &TokenKind, label: &str) -> bool {
        if self.peek() == expected {
            self.advance();
            true
        } else {
            let sp = self.cur_span();
            self.err_syntax(sp, format!("expected {label}"), format!("insert {label}"));
            false
        }
    }

    fn expect_colon(&mut self, context: &str) -> bool {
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

    fn err_syntax(&mut self, span: Span, msg: impl Into<String>, help: impl Into<String>) {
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

    fn sync_to_stmt(&mut self) {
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

    fn parse_suite(&mut self) -> Vec<Stmt> {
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

// --- parse_assign_or_expr_stmt ---
impl<'a> Parser<'a> {
    fn parse_assign_or_expr_stmt(&mut self) -> Stmt {
        let start = self.cur_span().start;
        let first = self.parse_star_expressions_or_yield();

        // Annotated assignment: `target: ann [= val]`
        if self.eat(&TokenKind::Colon) {
            let annotation = self.parse_expr();
            let value = if self.eat(&TokenKind::Assign) {
                Some(self.parse_star_expressions_or_yield())
            } else {
                None
            };
            let end = self.prev_span().end.max(start);
            return Stmt {
                kind: StmtKind::AnnAssign {
                    target: first,
                    annotation,
                    value,
                },
                span: start..end,
            };
        }

        // Augmented assignment: `target += val`
        if let Some(op) = self.eat_aug_assign_op() {
            let value = self.parse_star_expressions_or_yield();
            let end = self.prev_span().end.max(start);
            return Stmt {
                kind: StmtKind::AugAssign {
                    target: first,
                    op,
                    value,
                },
                span: start..end,
            };
        }

        // Chained assignment: `t1 = t2 = ... = val`
        if self.eat(&TokenKind::Assign) {
            let mut targets = vec![first];
            loop {
                let rhs = self.parse_star_expressions_or_yield();
                if self.eat(&TokenKind::Assign) {
                    targets.push(rhs);
                } else {
                    let end = self.prev_span().end.max(start);
                    return Stmt {
                        kind: StmtKind::Assign {
                            targets,
                            value: rhs,
                        },
                        span: start..end,
                    };
                }
            }
        }

        let end = first.span.end;
        Stmt {
            kind: StmtKind::Expr(first),
            span: start..end,
        }
    }

    fn eat_aug_assign_op(&mut self) -> Option<BinOp> {
        let op = match self.peek() {
            TokenKind::PlusEq => BinOp::Add,
            TokenKind::MinusEq => BinOp::Sub,
            TokenKind::StarEq => BinOp::Mult,
            TokenKind::AtEq => BinOp::MatMult,
            TokenKind::SlashEq => BinOp::Div,
            TokenKind::DoubleSlashEq => BinOp::FloorDiv,
            TokenKind::PercentEq => BinOp::Mod,
            TokenKind::DoubleStarEq => BinOp::Pow,
            TokenKind::LShiftEq => BinOp::LShift,
            TokenKind::RShiftEq => BinOp::RShift,
            TokenKind::AmpEq => BinOp::BitAnd,
            TokenKind::PipeEq => BinOp::BitOr,
            TokenKind::CaretEq => BinOp::BitXor,
            _ => return None,
        };
        self.advance();
        Some(op)
    }

    fn parse_star_targets(&mut self) -> Expr {
        let start = self.cur_span().start;
        let first = self.parse_star_target_item();
        if !self.eat(&TokenKind::Comma) {
            return first;
        }
        let mut elts = vec![first];
        while !matches!(
            self.peek(),
            TokenKind::In
                | TokenKind::Assign
                | TokenKind::Colon
                | TokenKind::Newline
                | TokenKind::Eof
        ) {
            elts.push(self.parse_star_target_item());
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let end = self.prev_span().end.max(start);
        Expr {
            kind: ExprKind::Tuple(elts),
            span: start..end,
        }
    }

    fn parse_star_target_item(&mut self) -> Expr {
        if self.eat(&TokenKind::Star) {
            let start = self.prev_span().start;
            let inner = self.parse_single_target();
            let end = inner.span.end;
            Expr {
                kind: ExprKind::Starred(Box::new(inner)),
                span: start..end,
            }
        } else {
            self.parse_single_target()
        }
    }

    fn parse_single_target(&mut self) -> Expr {
        self.parse_postfix()
    }

    fn parse_star_expressions_or_yield(&mut self) -> Expr {
        if matches!(self.peek(), TokenKind::Yield) {
            return self.parse_yield();
        }
        self.parse_star_expressions()
    }

    fn parse_yield(&mut self) -> Expr {
        let start = self.cur_span().start;
        self.advance(); // `yield`
        if self.eat(&TokenKind::From) {
            let val = self.parse_expr();
            let end = val.span.end;
            return Expr {
                kind: ExprKind::YieldFrom(Box::new(val)),
                span: start..end,
            };
        }
        if matches!(
            self.peek(),
            TokenKind::Newline
                | TokenKind::Semi
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
                | TokenKind::Comma
                | TokenKind::Eof
                | TokenKind::Dedent
        ) {
            let end = self.prev_span().end;
            return Expr {
                kind: ExprKind::Yield(None),
                span: start..end,
            };
        }
        let val = self.parse_star_expressions();
        let end = val.span.end;
        Expr {
            kind: ExprKind::Yield(Some(Box::new(val))),
            span: start..end,
        }
    }

    fn parse_star_expressions(&mut self) -> Expr {
        let start = self.cur_span().start;
        let first = self.parse_star_or_named_expr();
        if !self.eat(&TokenKind::Comma) {
            return first;
        }
        let mut elts = vec![first];
        while !matches!(
            self.peek(),
            TokenKind::Newline
                | TokenKind::Semi
                | TokenKind::Assign
                | TokenKind::Colon
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
                | TokenKind::Eof
                | TokenKind::Dedent
                | TokenKind::PlusEq
                | TokenKind::MinusEq
                | TokenKind::StarEq
                | TokenKind::SlashEq
                | TokenKind::DoubleSlashEq
                | TokenKind::PercentEq
                | TokenKind::DoubleStarEq
                | TokenKind::AmpEq
                | TokenKind::PipeEq
                | TokenKind::CaretEq
                | TokenKind::LShiftEq
                | TokenKind::RShiftEq
                | TokenKind::AtEq
        ) {
            elts.push(self.parse_star_or_named_expr());
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let end = self.prev_span().end.max(start);
        Expr {
            kind: ExprKind::Tuple(elts),
            span: start..end,
        }
    }

    fn parse_star_or_named_expr(&mut self) -> Expr {
        if self.eat(&TokenKind::Star) {
            let start = self.prev_span().start;
            let inner = self.parse_bitor();
            let end = inner.span.end;
            Expr {
                kind: ExprKind::Starred(Box::new(inner)),
                span: start..end,
            }
        } else {
            self.parse_named_expr()
        }
    }

    fn parse_expr(&mut self) -> Expr {
        self.parse_named_expr()
    }

    fn parse_named_expr(&mut self) -> Expr {
        if !self.depth.enter() {
            let sp = self.cur_span();
            self.err_syntax(
                sp.clone(),
                "maximum expression nesting depth exceeded",
                "simplify expression",
            );
            return Expr {
                kind: ExprKind::Constant(Constant::None),
                span: sp,
            };
        }
        let res = if matches!(self.peek(), TokenKind::Ident(_))
            && matches!(self.peek_at(1), TokenKind::ColonEqual)
        {
            let tok = self.advance();
            let target = match tok.kind {
                TokenKind::Ident(s) => s,
                _ => unreachable!(),
            };
            let target_span = tok.span;
            self.advance(); // `:=`
            let value = self.parse_named_expr();
            let end = value.span.end;
            Expr {
                kind: ExprKind::NamedExpr {
                    target,
                    target_span: target_span.clone(),
                    value: Box::new(value),
                },
                span: target_span.start..end,
            }
        } else {
            self.parse_conditional()
        };
        self.depth.leave();
        res
    }
}

// --- parse_atom ---
impl<'a> Parser<'a> {
    fn parse_atom(&mut self) -> Expr {
        let tok = self.cur().clone();
        match tok.kind {
            TokenKind::Ident(name) => {
                self.advance();
                Expr {
                    kind: ExprKind::Name(name),
                    span: tok.span,
                }
            }
            TokenKind::None => {
                self.advance();
                Expr {
                    kind: ExprKind::Constant(Constant::None),
                    span: tok.span,
                }
            }
            TokenKind::True => {
                self.advance();
                Expr {
                    kind: ExprKind::Constant(Constant::Bool(true)),
                    span: tok.span,
                }
            }
            TokenKind::False => {
                self.advance();
                Expr {
                    kind: ExprKind::Constant(Constant::Bool(false)),
                    span: tok.span,
                }
            }
            TokenKind::Ellipsis => {
                self.advance();
                Expr {
                    kind: ExprKind::Constant(Constant::Ellipsis),
                    span: tok.span,
                }
            }
            TokenKind::Int(dec) => {
                self.advance();
                Expr {
                    kind: ExprKind::Constant(Constant::Int(dec)),
                    span: tok.span,
                }
            }
            TokenKind::Float(f) => {
                self.advance();
                Expr {
                    kind: ExprKind::Constant(Constant::Float(f)),
                    span: tok.span,
                }
            }
            TokenKind::Imag(im) => {
                self.advance();
                Expr {
                    kind: ExprKind::Constant(Constant::Complex(0.0, im)),
                    span: tok.span,
                }
            }
            TokenKind::Bytes(mut bytes) => {
                let start = tok.span.start;
                self.advance();
                let mut end = tok.span.end;
                while let TokenKind::Bytes(next) = self.peek().clone() {
                    let t = self.advance();
                    bytes.extend_from_slice(&next);
                    end = t.span.end;
                }
                Expr {
                    kind: ExprKind::Constant(Constant::Bytes(bytes)),
                    span: start..end,
                }
            }
            TokenKind::Str(_) | TokenKind::FString { .. } => self.parse_string_concat(),
            TokenKind::LParen => self.parse_paren_expr(),
            TokenKind::LBracket => self.parse_list_or_comp(),
            TokenKind::LBrace => self.parse_dict_or_set(),
            _ => {
                self.err_syntax(
                    tok.span.clone(),
                    "expected an expression",
                    "write a valid Python expression",
                );
                if !self.at_eof()
                    && !matches!(
                        self.peek(),
                        TokenKind::Newline
                            | TokenKind::Dedent
                            | TokenKind::RParen
                            | TokenKind::RBracket
                            | TokenKind::RBrace
                            | TokenKind::Colon
                            | TokenKind::Comma
                    )
                {
                    self.advance();
                }
                Expr {
                    kind: ExprKind::Constant(Constant::None),
                    span: tok.span,
                }
            }
        }
    }

    fn parse_string_concat(&mut self) -> Expr {
        let start = self.cur_span().start;
        let mut end = start;
        let mut has_fstring = false;
        let mut raw_pieces: Vec<Token> = Vec::new();
        while matches!(self.peek(), TokenKind::Str(_) | TokenKind::FString { .. }) {
            let t = self.advance();
            end = t.span.end;
            if matches!(t.kind, TokenKind::FString { .. }) {
                has_fstring = true;
            }
            raw_pieces.push(t);
        }
        if !has_fstring {
            let mut combined = String::new();
            for p in raw_pieces {
                if let TokenKind::Str(s) = p.kind {
                    combined.push_str(&s);
                }
            }
            return Expr {
                kind: ExprKind::Constant(Constant::Str(combined)),
                span: start..end,
            };
        }
        let mut parts = Vec::new();
        for p in raw_pieces {
            match p.kind {
                TokenKind::Str(s) => {
                    if !s.is_empty() {
                        parts.push(FStringPart::Literal(s));
                    }
                }
                TokenKind::FString {
                    raw,
                    content,
                    body_offset,
                } => {
                    self.parse_fstring_parts(&content, raw, body_offset, &mut parts);
                }
                _ => {}
            }
        }
        Expr {
            kind: ExprKind::JoinedStr(parts),
            span: start..end,
        }
    }
}

// --- parse_conditional ---
impl<'a> Parser<'a> {
    fn parse_conditional(&mut self) -> Expr {
        if matches!(self.peek(), TokenKind::Lambda) {
            return self.parse_lambda();
        }
        let body = self.parse_or();
        if self.eat(&TokenKind::If) {
            let test = self.parse_or();
            self.expect(&TokenKind::Else, "`else`");
            let orelse = self.parse_conditional();
            let span = body.span.start..orelse.span.end;
            return Expr {
                kind: ExprKind::IfExp {
                    test: Box::new(test),
                    body: Box::new(body),
                    orelse: Box::new(orelse),
                },
                span,
            };
        }
        body
    }

    fn parse_lambda(&mut self) -> Expr {
        let start = self.cur_span().start;
        self.advance(); // `lambda`
        let args = if matches!(self.peek(), TokenKind::Colon) {
            Arguments::default()
        } else {
            self.parse_parameters(TokenKind::Colon)
        };
        self.expect_colon("`lambda` parameters");
        let body = self.parse_conditional();
        let end = body.span.end;
        Expr {
            kind: ExprKind::Lambda {
                args: Box::new(args),
                body: Box::new(body),
            },
            span: start..end,
        }
    }

    fn parse_or(&mut self) -> Expr {
        let first = self.parse_and();
        if !matches!(self.peek(), TokenKind::Or) {
            return first;
        }
        let start = first.span.start;
        let mut values = vec![first];
        while self.eat(&TokenKind::Or) {
            values.push(self.parse_and());
        }
        let end = values.last().map_or(start, |v| v.span.end);
        Expr {
            kind: ExprKind::BoolOp {
                op: BoolOp::Or,
                values,
            },
            span: start..end,
        }
    }

    fn parse_and(&mut self) -> Expr {
        let first = self.parse_not();
        if !matches!(self.peek(), TokenKind::And) {
            return first;
        }
        let start = first.span.start;
        let mut values = vec![first];
        while self.eat(&TokenKind::And) {
            values.push(self.parse_not());
        }
        let end = values.last().map_or(start, |v| v.span.end);
        Expr {
            kind: ExprKind::BoolOp {
                op: BoolOp::And,
                values,
            },
            span: start..end,
        }
    }

    fn parse_not(&mut self) -> Expr {
        if self.eat(&TokenKind::Not) {
            let start = self.prev_span().start;
            let operand = self.parse_not();
            let end = operand.span.end;
            return Expr {
                kind: ExprKind::UnaryOp {
                    op: UnaryOp::Not,
                    operand: Box::new(operand),
                },
                span: start..end,
            };
        }
        self.parse_compare()
    }

    fn parse_compare(&mut self) -> Expr {
        let left = self.parse_bitor();
        let mut ops = Vec::new();
        let mut comparators = Vec::new();
        while let Some(op) = self.eat_cmp_op() {
            ops.push(op);
            comparators.push(self.parse_bitor());
        }
        if ops.is_empty() {
            return left;
        }
        let start = left.span.start;
        let end = comparators.last().map_or(left.span.end, |c| c.span.end);
        Expr {
            kind: ExprKind::Compare {
                left: Box::new(left),
                ops,
                comparators,
            },
            span: start..end,
        }
    }

    fn eat_cmp_op(&mut self) -> Option<CmpOp> {
        match self.peek() {
            TokenKind::EqEq => {
                self.advance();
                Some(CmpOp::Eq)
            }
            TokenKind::NotEq => {
                self.advance();
                Some(CmpOp::NotEq)
            }
            TokenKind::Lt => {
                self.advance();
                Some(CmpOp::Lt)
            }
            TokenKind::LtEq => {
                self.advance();
                Some(CmpOp::LtE)
            }
            TokenKind::Gt => {
                self.advance();
                Some(CmpOp::Gt)
            }
            TokenKind::GtEq => {
                self.advance();
                Some(CmpOp::GtE)
            }
            TokenKind::In => {
                self.advance();
                Some(CmpOp::In)
            }
            TokenKind::Is => {
                self.advance();
                if self.eat(&TokenKind::Not) {
                    Some(CmpOp::IsNot)
                } else {
                    Some(CmpOp::Is)
                }
            }
            TokenKind::Not if matches!(self.peek_at(1), TokenKind::In) => {
                self.advance();
                self.advance();
                Some(CmpOp::NotIn)
            }
            _ => None,
        }
    }

    fn parse_bitor(&mut self) -> Expr {
        let mut left = self.parse_bitxor();
        while self.eat(&TokenKind::Pipe) {
            let right = self.parse_bitxor();
            let span = left.span.start..right.span.end;
            left = Expr {
                kind: ExprKind::BinOp {
                    left: Box::new(left),
                    op: BinOp::BitOr,
                    right: Box::new(right),
                },
                span,
            };
        }
        left
    }

    fn parse_bitxor(&mut self) -> Expr {
        let mut left = self.parse_bitand();
        while self.eat(&TokenKind::Caret) {
            let right = self.parse_bitand();
            let span = left.span.start..right.span.end;
            left = Expr {
                kind: ExprKind::BinOp {
                    left: Box::new(left),
                    op: BinOp::BitXor,
                    right: Box::new(right),
                },
                span,
            };
        }
        left
    }

    fn parse_bitand(&mut self) -> Expr {
        let mut left = self.parse_shift();
        while self.eat(&TokenKind::Amp) {
            let right = self.parse_shift();
            let span = left.span.start..right.span.end;
            left = Expr {
                kind: ExprKind::BinOp {
                    left: Box::new(left),
                    op: BinOp::BitAnd,
                    right: Box::new(right),
                },
                span,
            };
        }
        left
    }

    fn parse_shift(&mut self) -> Expr {
        let mut left = self.parse_add();
        loop {
            let op = match self.peek() {
                TokenKind::LShift => BinOp::LShift,
                TokenKind::RShift => BinOp::RShift,
                _ => break,
            };
            self.advance();
            let right = self.parse_add();
            let span = left.span.start..right.span.end;
            left = Expr {
                kind: ExprKind::BinOp {
                    left: Box::new(left),
                    op,
                    right: Box::new(right),
                },
                span,
            };
        }
        left
    }

    fn parse_add(&mut self) -> Expr {
        let mut left = self.parse_mul();
        loop {
            let op = match self.peek() {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            self.advance();
            let right = self.parse_mul();
            let span = left.span.start..right.span.end;
            left = Expr {
                kind: ExprKind::BinOp {
                    left: Box::new(left),
                    op,
                    right: Box::new(right),
                },
                span,
            };
        }
        left
    }
}

// --- parse_decorated ---
impl<'a> Parser<'a> {
    fn parse_decorated(&mut self) -> Option<Stmt> {
        let mut decorators = Vec::new();
        while self.eat(&TokenKind::At) {
            let dec = self.parse_expr();
            decorators.push(dec);
            if !self.eat(&TokenKind::Newline) && !self.at_eof() {
                let sp = self.cur_span();
                self.err_syntax(
                    sp,
                    "expected newline after decorator expression",
                    "place the decorated `def` or `class` on the next line",
                );
                self.sync_to_stmt();
            }
            while self.eat(&TokenKind::Newline) {}
        }
        match self.peek() {
            TokenKind::Def => self.parse_funcdef(decorators),
            TokenKind::Class => self.parse_classdef(decorators),
            _ => {
                let sp = self.cur_span();
                self.err_syntax(
                    sp,
                    "decorator must be followed by `def` or `class`",
                    "apply `@decorator` directly above a function or class definition",
                );
                self.sync_to_stmt();
                None
            }
        }
    }

    fn parse_type_params(&mut self) -> Vec<TypeParam> {
        let mut params = Vec::new();
        if !self.eat(&TokenKind::LBracket) {
            return params;
        }
        while !self.at_eof() && !matches!(self.peek(), TokenKind::RBracket) {
            // Optional `*` or `**` for TypeVarTuple / ParamSpec
            let _ = self.eat(&TokenKind::DoubleStar) || self.eat(&TokenKind::Star);
            let (name, span) = self.expect_ident("type parameter name");
            let bound = if self.eat(&TokenKind::Colon) {
                Some(self.parse_expr())
            } else {
                None
            };
            // Optional default `= T` (PEP 696)
            if self.eat(&TokenKind::Assign) {
                let _ = self.parse_expr();
            }
            if !name.is_empty() {
                params.push(TypeParam { name, span, bound });
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RBracket, "`]`");
        params
    }

    fn parse_funcdef(&mut self, decorators: Vec<Expr>) -> Option<Stmt> {
        let start = self.cur_span().start;
        self.advance(); // `def`
        let (name, name_span) = self.expect_ident("function name");
        let type_params = self.parse_type_params();
        let args = if self.expect(&TokenKind::LParen, "`(`") {
            let a = self.parse_parameters(TokenKind::RParen);
            self.expect(&TokenKind::RParen, "`)`");
            a
        } else {
            Arguments::default()
        };
        let returns = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_expr())
        } else {
            None
        };
        self.expect_colon("function definition");
        let body = self.parse_suite();
        let end = self.prev_span().end.max(start);
        Some(Stmt {
            kind: StmtKind::FunctionDef(FunctionDef {
                name,
                name_span,
                type_params,
                args,
                body,
                decorators,
                returns,
            }),
            span: start..end,
        })
    }

    fn parse_classdef(&mut self, decorators: Vec<Expr>) -> Option<Stmt> {
        let start = self.cur_span().start;
        self.advance(); // `class`
        let (name, name_span) = self.expect_ident("class name");
        let type_params = self.parse_type_params();
        let mut bases = Vec::new();
        let mut keywords = Vec::new();
        if self.eat(&TokenKind::LParen) {
            let (b, k) = self.parse_call_arg_list();
            bases = b;
            keywords = k;
        }
        self.expect_colon("class definition");
        let body = self.parse_suite();
        let end = self.prev_span().end.max(start);
        Some(Stmt {
            kind: StmtKind::ClassDef(ClassDef {
                name,
                name_span,
                type_params,
                bases,
                keywords,
                body,
                decorators,
            }),
            span: start..end,
        })
    }

    fn parse_parameters(&mut self, end_tok: TokenKind) -> Arguments {
        let mut args = Arguments::default();
        let mut all_pos: Vec<(Arg, Option<Expr>)> = Vec::new();
        let mut saw_star = false;
        let mut saw_slash = false;
        let mut saw_kwarg = false;

        while !self.at_eof() && self.peek() != &end_tok {
            if self.eat(&TokenKind::Slash) {
                if saw_slash || saw_star {
                    let sp = self.prev_span();
                    self.err_syntax(
                        sp,
                        "invalid `/` positional-only parameter separator",
                        "place `/` once before regular and `*` parameters",
                    );
                } else {
                    saw_slash = true;
                    // Move currently parsed positional args into posonlyargs
                    for (a, _) in &all_pos {
                        args.posonlyargs.push(a.clone());
                    }
                }
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                continue;
            }
            if self.eat(&TokenKind::DoubleStar) {
                let (name, span) = self.expect_ident("`**kwargs` parameter name");
                let annotation = if end_tok == TokenKind::RParen && self.eat(&TokenKind::Colon) {
                    Some(self.parse_expr())
                } else {
                    None
                };
                if saw_kwarg {
                    self.err_syntax(
                        span.clone(),
                        "duplicate `**kwargs` parameter",
                        "declare at most one `**kwargs` parameter",
                    );
                }
                saw_kwarg = true;
                args.kwarg = Some(Arg {
                    name,
                    annotation,
                    span,
                });
                let _ = self.eat(&TokenKind::Comma);
                continue;
            }
            if self.eat(&TokenKind::Star) {
                if saw_star || saw_kwarg {
                    let sp = self.prev_span();
                    self.err_syntax(
                        sp,
                        "duplicate `*` or `*args` parameter",
                        "declare `*` or `*args` at most once before `**kwargs`",
                    );
                }
                saw_star = true;
                if matches!(self.peek(), TokenKind::Ident(_)) {
                    let (name, span) = self.expect_ident("`*args` parameter name");
                    let annotation = if end_tok == TokenKind::RParen && self.eat(&TokenKind::Colon)
                    {
                        Some(self.parse_expr())
                    } else {
                        None
                    };
                    args.vararg = Some(Arg {
                        name,
                        annotation,
                        span,
                    });
                }
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                continue;
            }

            let before = self.pos;
            let (name, span) = self.expect_ident("parameter name");
            let annotation = if end_tok == TokenKind::RParen && self.eat(&TokenKind::Colon) {
                Some(self.parse_expr())
            } else {
                None
            };
            let default_val = if self.eat(&TokenKind::Assign) {
                Some(self.parse_expr())
            } else {
                None
            };
            let arg = Arg {
                name,
                annotation,
                span: span.clone(),
            };
            if saw_kwarg {
                self.err_syntax(
                    span,
                    "parameter cannot follow `**kwargs`",
                    "move `**kwargs` to the end of the parameter list",
                );
            } else if saw_star {
                args.kwonlyargs.push(arg);
                args.kw_defaults.push(default_val);
            } else {
                all_pos.push((arg, default_val));
            }
            if !self.eat(&TokenKind::Comma) {
                if self.pos == before {
                    self.advance();
                }
                break;
            }
        }

        // Partition `all_pos` into posonlyargs + args and check default ordering
        let posonly_len = args.posonlyargs.len();
        args.posonlyargs.clear();
        let mut seen_default = false;
        for (idx, (arg, def)) in all_pos.into_iter().enumerate() {
            if idx < posonly_len {
                args.posonlyargs.push(arg);
            } else {
                args.args.push(arg);
            }
            if let Some(d) = def {
                seen_default = true;
                args.defaults.push(d);
            } else if seen_default {
                let sp = self.prev_span();
                self.err_syntax(
                    sp,
                    "non-default argument follows default argument",
                    "give trailing positional parameters default values or reorder them",
                );
            }
        }
        args
    }
}

// --- parse_fstring_parts ---
impl<'a> Parser<'a> {
    fn parse_fstring_parts(
        &mut self,
        content: &str,
        raw: bool,
        body_offset: usize,
        out: &mut Vec<FStringPart>,
    ) {
        let bytes = content.as_bytes();
        let mut i = 0usize;
        let mut lit_buf = String::new();

        while i < bytes.len() {
            if bytes[i] == b'{' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    lit_buf.push('{');
                    i += 2;
                    continue;
                }
                if !lit_buf.is_empty() {
                    let dec = unescape_fstring_chunk(&lit_buf, raw);
                    if !dec.is_empty() {
                        out.push(FStringPart::Literal(dec));
                    }
                    lit_buf.clear();
                }
                let expr_open = i;
                i += 1;
                let expr_start = i;
                // Scan matching `}` respecting nested quotes & brackets
                let mut depth = 1usize;
                let mut quote: Option<(u8, bool)> = None;
                let mut conv_pos: Option<usize> = None;
                let mut spec_pos: Option<usize> = None;
                let mut paren_d = 0usize;

                while i < bytes.len() && depth > 0 {
                    let b = bytes[i];
                    if let Some((q, tri)) = quote {
                        if b == b'\\' && i + 1 < bytes.len() {
                            i += 2;
                            continue;
                        }
                        if b == q {
                            if tri {
                                if i + 2 < bytes.len() && bytes[i + 1] == q && bytes[i + 2] == q {
                                    i += 3;
                                    quote = None;
                                    continue;
                                }
                            } else {
                                i += 1;
                                quote = None;
                                continue;
                            }
                        }
                        i += 1;
                        continue;
                    }
                    match b {
                        b'\'' | b'"' => {
                            let tri = i + 2 < bytes.len() && bytes[i + 1] == b && bytes[i + 2] == b;
                            i += if tri { 3 } else { 1 };
                            quote = Some((b, tri));
                        }
                        b'(' | b'[' => {
                            paren_d += 1;
                            i += 1;
                        }
                        b')' | b']' => {
                            paren_d = paren_d.saturating_sub(1);
                            i += 1;
                        }
                        b'{' => {
                            depth += 1;
                            i += 1;
                        }
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                            i += 1;
                        }
                        b'!' if depth == 1
                            && paren_d == 0
                            && spec_pos.is_none()
                            && i + 1 < bytes.len()
                            && bytes[i + 1] != b'=' =>
                        {
                            conv_pos = Some(i);
                            i += 1;
                        }
                        b':' if depth == 1
                            && paren_d == 0
                            && spec_pos.is_none()
                            && !(i + 1 < bytes.len() && bytes[i + 1] == b'=') =>
                        {
                            spec_pos = Some(i);
                            i += 1;
                        }
                        _ => i += 1,
                    }
                }
                if depth != 0 {
                    self.err_syntax(
                        (body_offset + expr_open)..(body_offset + bytes.len()),
                        "unclosed `{` in f-string",
                        "add matching `}` or double `{{` for a literal brace",
                    );
                    break;
                }
                let expr_close = i;
                i += 1; // consume `}`

                let expr_end = conv_pos.or(spec_pos).unwrap_or(expr_close);
                let mut expr_slice = &content[expr_start..expr_end];
                let mut conversion = None;
                if let Some(cp) = conv_pos {
                    let conv_end = spec_pos.unwrap_or(expr_close);
                    let cstr = content[cp + 1..conv_end].trim();
                    match cstr {
                        "s" => conversion = Some('s'),
                        "r" => conversion = Some('r'),
                        "a" => conversion = Some('a'),
                        _ => {
                            self.err_syntax(
                                (body_offset + cp)..(body_offset + conv_end),
                                format!("invalid f-string conversion `!{cstr}`"),
                                "use `!s`, `!r`, or `!a`",
                            );
                        }
                    }
                }
                // Support debug `f"{x=}"` syntax cleanly
                let mut debug_prefix: Option<String> = None;
                let trimmed_end = expr_slice.trim_end();
                if let Some(stripped) = trimmed_end.strip_suffix('=') {
                    if !stripped.ends_with(['=', '!', '<', '>', ':']) {
                        debug_prefix = Some(expr_slice.to_owned());
                        expr_slice = stripped;
                        if conversion.is_none() && spec_pos.is_none() {
                            conversion = Some('r');
                        }
                    }
                }
                if let Some(pref) = debug_prefix {
                    out.push(FStringPart::Literal(pref));
                }

                let expr = self.parse_sub_expr(expr_slice, body_offset + expr_start);
                let format_spec = if let Some(sp) = spec_pos {
                    let spec_str = &content[sp + 1..expr_close];
                    let mut spec_parts = Vec::new();
                    self.parse_fstring_parts(spec_str, raw, body_offset + sp + 1, &mut spec_parts);
                    Some(spec_parts)
                } else {
                    None
                };
                out.push(FStringPart::FormattedValue {
                    expr,
                    conversion,
                    format_spec,
                });
            } else if bytes[i] == b'}' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'}' {
                    lit_buf.push('}');
                    i += 2;
                    continue;
                }
                self.err_syntax(
                    (body_offset + i)..(body_offset + i + 1),
                    "single `}` is not allowed in f-string",
                    "escape literal braces as `}}`",
                );
                i += 1;
            } else {
                let ch = content[i..].chars().next().unwrap_or('\0');
                lit_buf.push(ch);
                i += ch.len_utf8();
            }
        }
        if !lit_buf.is_empty() {
            let dec = unescape_fstring_chunk(&lit_buf, raw);
            if !dec.is_empty() {
                out.push(FStringPart::Literal(dec));
            }
        }
    }

    fn parse_sub_expr(&mut self, fragment: &str, base_offset: usize) -> Expr {
        if fragment.trim().is_empty() {
            self.err_syntax(
                base_offset..base_offset,
                "empty expression inside f-string `{}`",
                "provide a Python expression inside `{...}`",
            );
            return Expr {
                kind: ExprKind::Constant(Constant::Str(String::new())),
                span: base_offset..base_offset,
            };
        }
        let tokens = lex_fragment(self.file, fragment, base_offset, self.bag);
        let mut sub = Parser {
            file: self.file,
            tokens,
            pos: 0,
            depth: DepthGuard::resumed(self.depth.depth() + 1, MAX_PARSE_DEPTH),
            recovery_steps: self.recovery_steps,
            max_recovery: self.max_recovery,
            bag: self.bag,
        };
        let expr = sub.parse_star_expressions();
        self.recovery_steps = sub.recovery_steps;
        expr
    }

    fn parse_paren_expr(&mut self) -> Expr {
        let start = self.advance().span.start; // `(`
        if self.eat(&TokenKind::RParen) {
            let end = self.prev_span().end;
            return Expr {
                kind: ExprKind::Tuple(Vec::new()),
                span: start..end,
            };
        }
        if matches!(self.peek(), TokenKind::Yield) {
            let y = self.parse_yield();
            self.expect(&TokenKind::RParen, "`)`");
            return Expr {
                kind: y.kind,
                span: start..self.prev_span().end,
            };
        }
        let first = self.parse_star_or_named_expr();
        if matches!(self.peek(), TokenKind::For) {
            let generators = self.parse_comprehensions();
            self.expect(&TokenKind::RParen, "`)`");
            let end = self.prev_span().end;
            return Expr {
                kind: ExprKind::GeneratorExp {
                    elt: Box::new(first),
                    generators,
                },
                span: start..end,
            };
        }
        if self.eat(&TokenKind::Comma) {
            let mut elts = vec![first];
            while !self.at_eof() && !matches!(self.peek(), TokenKind::RParen) {
                elts.push(self.parse_star_or_named_expr());
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "`)`");
            let end = self.prev_span().end;
            return Expr {
                kind: ExprKind::Tuple(elts),
                span: start..end,
            };
        }
        self.expect(&TokenKind::RParen, "`)`");
        let end = self.prev_span().end;
        Expr {
            kind: first.kind,
            span: start..end,
        }
    }
}

// --- parse_if ---
impl<'a> Parser<'a> {
    fn parse_if(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.advance(); // `if` or `elif`
        let test = self.parse_expr();
        self.expect_colon("`if` condition");
        let body = self.parse_suite();
        let orelse = if matches!(self.peek(), TokenKind::Elif) {
            vec![self.parse_if()]
        } else if self.eat(&TokenKind::Else) {
            self.expect_colon("`else`");
            self.parse_suite()
        } else {
            Vec::new()
        };
        let end = self.prev_span().end.max(start);
        Stmt {
            kind: StmtKind::If { test, body, orelse },
            span: start..end,
        }
    }

    fn parse_while(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.advance(); // `while`
        let test = self.parse_expr();
        self.expect_colon("`while` condition");
        let body = self.parse_suite();
        let orelse = if self.eat(&TokenKind::Else) {
            self.expect_colon("`else`");
            self.parse_suite()
        } else {
            Vec::new()
        };
        let end = self.prev_span().end.max(start);
        Stmt {
            kind: StmtKind::While { test, body, orelse },
            span: start..end,
        }
    }

    fn parse_for(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.advance(); // `for`
        let target = self.parse_star_targets();
        self.expect(&TokenKind::In, "`in`");
        let iter = self.parse_star_expressions();
        self.expect_colon("`for` header");
        let body = self.parse_suite();
        let orelse = if self.eat(&TokenKind::Else) {
            self.expect_colon("`else`");
            self.parse_suite()
        } else {
            Vec::new()
        };
        let end = self.prev_span().end.max(start);
        Stmt {
            kind: StmtKind::For {
                target,
                iter,
                body,
                orelse,
            },
            span: start..end,
        }
    }

    fn parse_with(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.advance(); // `with`
        let mut items = Vec::new();
        // Support parenthesized multi-item `with (a as x, b as y):`
        let paren_multi =
            matches!(self.peek(), TokenKind::LParen) && self.looks_like_paren_with_items();
        if paren_multi {
            self.advance(); // `(`
            while !self.at_eof() && !matches!(self.peek(), TokenKind::RParen) {
                let context_expr = self.parse_expr();
                let optional_vars = if self.eat(&TokenKind::As) {
                    Some(self.parse_single_target())
                } else {
                    None
                };
                items.push(WithItem {
                    context_expr,
                    optional_vars,
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "`)`");
        } else {
            loop {
                let context_expr = self.parse_expr();
                let optional_vars = if self.eat(&TokenKind::As) {
                    Some(self.parse_single_target())
                } else {
                    None
                };
                items.push(WithItem {
                    context_expr,
                    optional_vars,
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        self.expect_colon("`with` header");
        let body = self.parse_suite();
        let end = self.prev_span().end.max(start);
        Stmt {
            kind: StmtKind::With { items, body },
            span: start..end,
        }
    }

    fn looks_like_paren_with_items(&self) -> bool {
        let mut i = self.pos + 1;
        let mut depth = 1usize;
        while i < self.tokens.len() && depth > 0 {
            match self.tokens[i].kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        return matches!(
                            self.tokens.get(i + 1).map(|t| &t.kind),
                            Some(TokenKind::Colon)
                        );
                    }
                }
                TokenKind::As if depth == 1 => return true,
                TokenKind::Eof => return false,
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn parse_try(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.advance(); // `try`
        self.expect_colon("`try`");
        let body = self.parse_suite();
        let mut handlers = Vec::new();
        let mut seen_bare_except = false;
        while matches!(self.peek(), TokenKind::Except) {
            let h_start = self.cur_span().start;
            self.advance();
            let _ = self.eat(&TokenKind::Star); // PEP 654 `except*` tolerance
            let (typ, name) = if !matches!(
                self.peek(),
                TokenKind::Colon | TokenKind::Newline | TokenKind::Eof
            ) {
                let t = self.parse_expr();
                let n = if self.eat(&TokenKind::As) {
                    Some(self.expect_ident("exception binding name"))
                } else {
                    None
                };
                if seen_bare_except {
                    self.err_syntax(
                        t.span.clone(),
                        "default `except:` must be last",
                        "place bare `except:` after all typed `except` clauses",
                    );
                }
                (Some(t), n)
            } else {
                seen_bare_except = true;
                (None, None)
            };
            self.expect_colon("`except`");
            let h_body = self.parse_suite();
            let h_end = self.prev_span().end.max(h_start);
            handlers.push(ExceptHandler {
                typ,
                name,
                body: h_body,
                span: h_start..h_end,
            });
        }
        let orelse = if self.eat(&TokenKind::Else) {
            self.expect_colon("`else`");
            self.parse_suite()
        } else {
            Vec::new()
        };
        let finalbody = if self.eat(&TokenKind::Finally) {
            self.expect_colon("`finally`");
            self.parse_suite()
        } else {
            Vec::new()
        };
        if handlers.is_empty() && finalbody.is_empty() {
            self.err_syntax(
                start..self.prev_span().end.max(start),
                "`try` statement requires at least one `except` or `finally` clause",
                "add an `except` or `finally` block",
            );
        }
        let end = self.prev_span().end.max(start);
        Stmt {
            kind: StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            },
            span: start..end,
        }
    }

    fn parse_simple_stmt_line(&mut self, out: &mut Vec<Stmt>) {
        loop {
            if matches!(
                self.peek(),
                TokenKind::Newline | TokenKind::Eof | TokenKind::Dedent
            ) {
                break;
            }
            if self.eat(&TokenKind::Semi) {
                continue;
            }
            let stmt = self.parse_simple_stmt();
            out.push(stmt);
            if !self.eat(&TokenKind::Semi) {
                break;
            }
        }
        if !matches!(
            self.peek(),
            TokenKind::Newline | TokenKind::Eof | TokenKind::Dedent
        ) {
            let sp = self.cur_span();
            self.err_syntax(
                sp,
                "unexpected trailing tokens on statement line",
                "separate statements with `;` or a newline",
            );
            self.sync_to_stmt();
        } else {
            self.eat(&TokenKind::Newline);
        }
    }
}

// --- parse_list_or_comp ---
impl<'a> Parser<'a> {
    fn parse_list_or_comp(&mut self) -> Expr {
        let start = self.advance().span.start; // `[`
        if self.eat(&TokenKind::RBracket) {
            return Expr {
                kind: ExprKind::List(Vec::new()),
                span: start..self.prev_span().end,
            };
        }
        let first = self.parse_star_or_named_expr();
        if matches!(self.peek(), TokenKind::For) {
            let generators = self.parse_comprehensions();
            self.expect(&TokenKind::RBracket, "`]`");
            return Expr {
                kind: ExprKind::ListComp {
                    elt: Box::new(first),
                    generators,
                },
                span: start..self.prev_span().end,
            };
        }
        let mut elts = vec![first];
        while self.eat(&TokenKind::Comma) {
            if matches!(self.peek(), TokenKind::RBracket | TokenKind::Eof) {
                break;
            }
            elts.push(self.parse_star_or_named_expr());
        }
        self.expect(&TokenKind::RBracket, "`]`");
        Expr {
            kind: ExprKind::List(elts),
            span: start..self.prev_span().end,
        }
    }

    fn parse_dict_or_set(&mut self) -> Expr {
        let start = self.advance().span.start; // `{`
        if self.eat(&TokenKind::RBrace) {
            return Expr {
                kind: ExprKind::Dict {
                    keys: Vec::new(),
                    values: Vec::new(),
                },
                span: start..self.prev_span().end,
            };
        }

        // `**mapping` unpack means definitely a dict
        if self.eat(&TokenKind::DoubleStar) {
            let first_val = self.parse_bitor();
            return self.finish_dict_literal(start, vec![None], vec![first_val]);
        }

        let first = self.parse_star_or_named_expr();
        if self.eat(&TokenKind::Colon) {
            let first_val = self.parse_expr();
            if matches!(self.peek(), TokenKind::For) {
                let generators = self.parse_comprehensions();
                self.expect(&TokenKind::RBrace, "`}`");
                return Expr {
                    kind: ExprKind::DictComp {
                        key: Box::new(first),
                        value: Box::new(first_val),
                        generators,
                    },
                    span: start..self.prev_span().end,
                };
            }
            return self.finish_dict_literal(start, vec![Some(first)], vec![first_val]);
        }

        if matches!(self.peek(), TokenKind::For) {
            let generators = self.parse_comprehensions();
            self.expect(&TokenKind::RBrace, "`}`");
            return Expr {
                kind: ExprKind::SetComp {
                    elt: Box::new(first),
                    generators,
                },
                span: start..self.prev_span().end,
            };
        }

        let mut elts = vec![first];
        while self.eat(&TokenKind::Comma) {
            if matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
                break;
            }
            elts.push(self.parse_star_or_named_expr());
        }
        self.expect(&TokenKind::RBrace, "`}`");
        Expr {
            kind: ExprKind::Set(elts),
            span: start..self.prev_span().end,
        }
    }

    fn finish_dict_literal(
        &mut self,
        start: usize,
        mut keys: Vec<Option<Expr>>,
        mut values: Vec<Expr>,
    ) -> Expr {
        while self.eat(&TokenKind::Comma) {
            if matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
                break;
            }
            if self.eat(&TokenKind::DoubleStar) {
                keys.push(None);
                values.push(self.parse_bitor());
            } else {
                let k = self.parse_expr();
                self.expect(&TokenKind::Colon, "`:`");
                let v = self.parse_expr();
                keys.push(Some(k));
                values.push(v);
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        Expr {
            kind: ExprKind::Dict { keys, values },
            span: start..self.prev_span().end,
        }
    }

    fn parse_comprehensions(&mut self) -> Vec<Comprehension> {
        let mut gens = Vec::new();
        while self.eat(&TokenKind::For) {
            let target = self.parse_star_targets();
            self.expect(&TokenKind::In, "`in`");
            let iter = self.parse_or();
            let mut ifs = Vec::new();
            while self.eat(&TokenKind::If) {
                ifs.push(self.parse_or());
            }
            gens.push(Comprehension { target, iter, ifs });
        }
        gens
    }

    fn expect_ident(&mut self, label: &str) -> (String, Span) {
        match self.cur().clone() {
            Token {
                kind: TokenKind::Ident(name),
                span,
            } => {
                self.advance();
                (name, span)
            }
            other => {
                self.err_syntax(
                    other.span.clone(),
                    format!("expected {label}"),
                    format!("provide a valid Python identifier for {label}"),
                );
                (String::new(), other.span)
            }
        }
    }
}

// --- parse_mul ---
impl<'a> Parser<'a> {
    fn parse_mul(&mut self) -> Expr {
        let mut left = self.parse_unary();
        loop {
            let op = match self.peek() {
                TokenKind::Star => BinOp::Mult,
                TokenKind::At => BinOp::MatMult,
                TokenKind::Slash => BinOp::Div,
                TokenKind::DoubleSlash => BinOp::FloorDiv,
                TokenKind::Percent => BinOp::Mod,
                _ => break,
            };
            self.advance();
            let right = self.parse_unary();
            let span = left.span.start..right.span.end;
            left = Expr {
                kind: ExprKind::BinOp {
                    left: Box::new(left),
                    op,
                    right: Box::new(right),
                },
                span,
            };
        }
        left
    }

    fn parse_unary(&mut self) -> Expr {
        let op = match self.peek() {
            TokenKind::Plus => Some(UnaryOp::UAdd),
            TokenKind::Minus => Some(UnaryOp::USub),
            TokenKind::Tilde => Some(UnaryOp::Invert),
            _ => None,
        };
        if let Some(uop) = op {
            let start = self.advance().span.start;
            let operand = self.parse_unary();
            let end = operand.span.end;
            return Expr {
                kind: ExprKind::UnaryOp {
                    op: uop,
                    operand: Box::new(operand),
                },
                span: start..end,
            };
        }
        self.parse_power()
    }

    fn parse_power(&mut self) -> Expr {
        let base = self.parse_postfix();
        if self.eat(&TokenKind::DoubleStar) {
            let exp = self.parse_unary();
            let span = base.span.start..exp.span.end;
            return Expr {
                kind: ExprKind::BinOp {
                    left: Box::new(base),
                    op: BinOp::Pow,
                    right: Box::new(exp),
                },
                span,
            };
        }
        base
    }

    fn parse_postfix(&mut self) -> Expr {
        let mut expr = self.parse_atom();
        loop {
            match self.peek() {
                TokenKind::Dot => {
                    self.advance();
                    let (attr, attr_span) = self.expect_ident("attribute name");
                    let span = expr.span.start..attr_span.end;
                    expr = Expr {
                        kind: ExprKind::Attribute {
                            value: Box::new(expr),
                            attr,
                            attr_span,
                        },
                        span,
                    };
                }
                TokenKind::LParen => {
                    self.advance();
                    let (args, keywords) = self.parse_call_arg_list();
                    let end = self.prev_span().end;
                    let span = expr.span.start..end;
                    expr = Expr {
                        kind: ExprKind::Call {
                            func: Box::new(expr),
                            args,
                            keywords,
                        },
                        span,
                    };
                }
                TokenKind::LBracket => {
                    self.advance();
                    let slice = self.parse_subscript_list();
                    self.expect(&TokenKind::RBracket, "`]`");
                    let end = self.prev_span().end;
                    let span = expr.span.start..end;
                    expr = Expr {
                        kind: ExprKind::Subscript {
                            value: Box::new(expr),
                            slice: Box::new(slice),
                        },
                        span,
                    };
                }
                _ => break,
            }
        }
        expr
    }

    fn parse_call_arg_list(&mut self) -> (Vec<Expr>, Vec<Keyword>) {
        let mut args = Vec::new();
        let mut keywords = Vec::new();
        while !self.at_eof() && !matches!(self.peek(), TokenKind::RParen) {
            let before = self.pos;
            if self.eat(&TokenKind::DoubleStar) {
                let start = self.prev_span().start;
                let value = self.parse_expr();
                let end = value.span.end;
                keywords.push(Keyword {
                    name: None,
                    value,
                    span: start..end,
                });
            } else if self.eat(&TokenKind::Star) {
                let start = self.prev_span().start;
                let inner = self.parse_expr();
                let end = inner.span.end;
                args.push(Expr {
                    kind: ExprKind::Starred(Box::new(inner)),
                    span: start..end,
                });
            } else if matches!(self.peek(), TokenKind::Ident(_))
                && matches!(self.peek_at(1), TokenKind::Assign)
            {
                let tok = self.advance();
                let kname = match tok.kind {
                    TokenKind::Ident(s) => s,
                    _ => unreachable!(),
                };
                self.advance(); // `=`
                let value = self.parse_expr();
                let span = tok.span.start..value.span.end;
                keywords.push(Keyword {
                    name: Some(kname),
                    value,
                    span,
                });
            } else {
                let arg = self.parse_expr();
                // Sole generator expression argument: `func(x for x in xs)`
                if matches!(self.peek(), TokenKind::For) {
                    let start = arg.span.start;
                    let generators = self.parse_comprehensions();
                    let end = self.prev_span().end.max(start);
                    args.push(Expr {
                        kind: ExprKind::GeneratorExp {
                            elt: Box::new(arg),
                            generators,
                        },
                        span: start..end,
                    });
                } else {
                    args.push(arg);
                }
            }
            if !self.eat(&TokenKind::Comma) {
                if self.pos == before {
                    self.advance();
                }
                break;
            }
        }
        self.expect(&TokenKind::RParen, "`)`");
        (args, keywords)
    }

    fn parse_subscript_list(&mut self) -> Expr {
        let start = self.cur_span().start;
        let first = self.parse_slice_or_expr();
        if !self.eat(&TokenKind::Comma) {
            return first;
        }
        let mut elts = vec![first];
        while !self.at_eof() && !matches!(self.peek(), TokenKind::RBracket) {
            elts.push(self.parse_slice_or_expr());
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let end = self.prev_span().end.max(start);
        Expr {
            kind: ExprKind::Tuple(elts),
            span: start..end,
        }
    }

    fn parse_slice_or_expr(&mut self) -> Expr {
        let start = self.cur_span().start;
        if self.eat(&TokenKind::Star) {
            let inner = self.parse_expr();
            let end = inner.span.end;
            return Expr {
                kind: ExprKind::Starred(Box::new(inner)),
                span: start..end,
            };
        }
        let lower = if matches!(self.peek(), TokenKind::Colon) {
            None
        } else {
            Some(Box::new(self.parse_expr()))
        };
        if !self.eat(&TokenKind::Colon) {
            return *lower.expect("non-colon has expr");
        }
        let upper = if matches!(
            self.peek(),
            TokenKind::Colon | TokenKind::Comma | TokenKind::RBracket
        ) {
            None
        } else {
            Some(Box::new(self.parse_expr()))
        };
        let step = if self.eat(&TokenKind::Colon) {
            if matches!(self.peek(), TokenKind::Comma | TokenKind::RBracket) {
                None
            } else {
                Some(Box::new(self.parse_expr()))
            }
        } else {
            None
        };
        let end = self.prev_span().end.max(start);
        Expr {
            kind: ExprKind::Slice { lower, upper, step },
            span: start..end,
        }
    }
}

// --- parse_simple_stmt ---
impl<'a> Parser<'a> {
    fn parse_simple_stmt(&mut self) -> Stmt {
        let start = self.cur_span().start;
        match self.peek() {
            TokenKind::Pass => {
                let sp = self.advance().span;
                Stmt {
                    kind: StmtKind::Pass,
                    span: sp,
                }
            }
            TokenKind::Break => {
                let sp = self.advance().span;
                Stmt {
                    kind: StmtKind::Break,
                    span: sp,
                }
            }
            TokenKind::Continue => {
                let sp = self.advance().span;
                Stmt {
                    kind: StmtKind::Continue,
                    span: sp,
                }
            }
            TokenKind::Return => {
                self.advance();
                let val = if matches!(
                    self.peek(),
                    TokenKind::Newline | TokenKind::Semi | TokenKind::Eof | TokenKind::Dedent
                ) {
                    None
                } else {
                    Some(self.parse_star_expressions())
                };
                let end = self.prev_span().end.max(start);
                Stmt {
                    kind: StmtKind::Return(val),
                    span: start..end,
                }
            }
            TokenKind::Raise => {
                self.advance();
                let (exc, cause) = if matches!(
                    self.peek(),
                    TokenKind::Newline | TokenKind::Semi | TokenKind::Eof | TokenKind::Dedent
                ) {
                    (None, None)
                } else {
                    let e = self.parse_expr();
                    let c = if self.eat(&TokenKind::From) {
                        Some(self.parse_expr())
                    } else {
                        None
                    };
                    (Some(e), c)
                };
                let end = self.prev_span().end.max(start);
                Stmt {
                    kind: StmtKind::Raise { exc, cause },
                    span: start..end,
                }
            }
            TokenKind::Del => {
                self.advance();
                let mut targets = Vec::new();
                loop {
                    targets.push(self.parse_single_target());
                    if !self.eat(&TokenKind::Comma)
                        || matches!(
                            self.peek(),
                            TokenKind::Newline | TokenKind::Semi | TokenKind::Eof
                        )
                    {
                        break;
                    }
                }
                let end = self.prev_span().end.max(start);
                Stmt {
                    kind: StmtKind::Delete(targets),
                    span: start..end,
                }
            }
            TokenKind::Assert => {
                self.advance();
                let test = self.parse_expr();
                let msg = if self.eat(&TokenKind::Comma) {
                    Some(self.parse_expr())
                } else {
                    None
                };
                let end = self.prev_span().end.max(start);
                Stmt {
                    kind: StmtKind::Assert { test, msg },
                    span: start..end,
                }
            }
            TokenKind::Global => {
                self.advance();
                let mut names = Vec::new();
                loop {
                    names.push(self.expect_ident("global variable name"));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let end = self.prev_span().end.max(start);
                Stmt {
                    kind: StmtKind::Global(names),
                    span: start..end,
                }
            }
            TokenKind::Nonlocal => {
                self.advance();
                let mut names = Vec::new();
                loop {
                    names.push(self.expect_ident("nonlocal variable name"));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let end = self.prev_span().end.max(start);
                Stmt {
                    kind: StmtKind::Nonlocal(names),
                    span: start..end,
                }
            }
            TokenKind::Import => self.parse_import(),
            TokenKind::From => self.parse_import_from(),
            TokenKind::Ident(s) if s == "type" && self.looks_like_type_alias() => {
                self.advance(); // `type`
                let (name, name_span) = self.expect_ident("type alias name");
                let type_params = self.parse_type_params();
                self.expect(&TokenKind::Assign, "`=`");
                let value = self.parse_expr();
                let end = self.prev_span().end.max(start);
                Stmt {
                    kind: StmtKind::TypeAlias {
                        name,
                        name_span,
                        type_params,
                        value,
                    },
                    span: start..end,
                }
            }
            _ => self.parse_assign_or_expr_stmt(),
        }
    }

    fn looks_like_type_alias(&self) -> bool {
        if !matches!(self.peek_at(1), TokenKind::Ident(_)) {
            return false;
        }
        match self.peek_at(2) {
            TokenKind::Assign => true,
            TokenKind::LBracket => {
                let mut i = self.pos + 3;
                let mut depth = 1usize;
                while i < self.tokens.len() && depth > 0 {
                    match self.tokens[i].kind {
                        TokenKind::LBracket => depth += 1,
                        TokenKind::RBracket => depth -= 1,
                        TokenKind::Newline | TokenKind::Eof => return false,
                        _ => {}
                    }
                    i += 1;
                }
                matches!(self.tokens.get(i).map(|t| &t.kind), Some(TokenKind::Assign))
            }
            _ => false,
        }
    }

    fn parse_import(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.advance(); // `import`
        let mut names = Vec::new();
        loop {
            let a_start = self.cur_span().start;
            let mut mod_name = self.expect_ident("module name").0;
            while self.eat(&TokenKind::Dot) {
                mod_name.push('.');
                mod_name.push_str(&self.expect_ident("submodule name").0);
            }
            let asname = if self.eat(&TokenKind::As) {
                Some(self.expect_ident("import alias").0)
            } else {
                None
            };
            let a_end = self.prev_span().end.max(a_start);
            names.push(Alias {
                name: mod_name,
                asname,
                span: a_start..a_end,
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let end = self.prev_span().end.max(start);
        Stmt {
            kind: StmtKind::Import(names),
            span: start..end,
        }
    }

    fn parse_import_from(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.advance(); // `from`
        let mut level = 0usize;
        loop {
            if self.eat(&TokenKind::Dot) {
                level += 1;
            } else if self.eat(&TokenKind::Ellipsis) {
                level += 3;
            } else {
                break;
            }
        }
        let module = if matches!(self.peek(), TokenKind::Ident(_)) {
            let mut mod_name = self.expect_ident("module name").0;
            while self.eat(&TokenKind::Dot) {
                mod_name.push('.');
                mod_name.push_str(&self.expect_ident("submodule name").0);
            }
            Some(mod_name)
        } else {
            None
        };
        self.expect(&TokenKind::Import, "`import`");
        let mut names = Vec::new();
        if self.eat(&TokenKind::Star) {
            names.push(Alias {
                name: "*".to_owned(),
                asname: None,
                span: self.prev_span(),
            });
        } else {
            let paren = self.eat(&TokenKind::LParen);
            loop {
                if paren && matches!(self.peek(), TokenKind::RParen | TokenKind::Eof) {
                    break;
                }
                let a_start = self.cur_span().start;
                let (sym, _) = self.expect_ident("imported symbol name");
                let asname = if self.eat(&TokenKind::As) {
                    Some(self.expect_ident("import alias").0)
                } else {
                    None
                };
                let a_end = self.prev_span().end.max(a_start);
                if !sym.is_empty() {
                    names.push(Alias {
                        name: sym,
                        asname,
                        span: a_start..a_end,
                    });
                }
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                if !paren
                    && matches!(
                        self.peek(),
                        TokenKind::Newline | TokenKind::Semi | TokenKind::Eof
                    )
                {
                    break;
                }
            }
            if paren {
                self.expect(&TokenKind::RParen, "`)`");
            }
        }
        let end = self.prev_span().end.max(start);
        Stmt {
            kind: StmtKind::ImportFrom {
                level,
                module,
                names,
            },
            span: start..end,
        }
    }
}
