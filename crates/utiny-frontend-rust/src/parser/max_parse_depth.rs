use super::*;

use utiny_frontends_common::DepthGuard;

pub(super) const MAX_PARSE_DEPTH: usize = 96;

pub fn parse_file(
    file: &str,
    tokens: Vec<Token>,
    limits: DiagnosticLimits,
    bag: &mut DiagnosticBag,
) -> CrateFile {
    let mut p = Parser {
        file: file.to_owned(),
        tokens,
        pos: 0,
        pending_gt: false,
        depth: DepthGuard::new(MAX_PARSE_DEPTH),
        recovery_steps: 0,
        max_recovery_steps: limits.max_recovery_steps,
        bag,
    };
    p.parse_crate_file()
}

pub(super) struct Parser<'a> {
    pub(super) file: String,
    pub(super) tokens: Vec<Token>,
    pub(super) pos: usize,
    pub(super) pending_gt: bool,
    pub(super) depth: DepthGuard,
    pub(super) recovery_steps: usize,
    pub(super) max_recovery_steps: usize,
    pub(super) bag: &'a mut DiagnosticBag,
}

impl<'a> Parser<'a> {
    pub(super) fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("tokens has Eof"))
    }

    pub(super) fn peek_n(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().expect("tokens has Eof"))
    }

    pub(super) fn cur_span(&self) -> SourceSpan {
        self.peek().span.clone()
    }

    pub(super) fn cur_origin(&self) -> Option<Arc<MacroOrigin>> {
        self.peek().origin.clone()
    }

    pub(super) fn at_eof(&self) -> bool {
        !self.pending_gt && matches!(self.peek().kind, TokenKind::Eof)
    }

    pub(super) fn at(&self, kind: &TokenKind) -> bool {
        if self.pending_gt {
            return matches!(kind, TokenKind::Gt);
        }
        &self.peek().kind == kind
    }

    pub(super) fn at_kw(&self, kw: &str) -> bool {
        !self.pending_gt && self.peek().is_kw(kw)
    }

    pub(super) fn advance(&mut self) -> Token {
        if self.pending_gt {
            self.pending_gt = false;
            let sp = self.cur_span();
            return Token {
                kind: TokenKind::Gt,
                span: sp,
                origin: self.cur_origin(),
            };
        }
        let tok = self.peek().clone();
        if !matches!(tok.kind, TokenKind::Eof) {
            self.pos += 1;
        }
        tok
    }

    pub(super) fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.at(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    pub(super) fn eat_kw(&mut self, kw: &str) -> bool {
        if self.at_kw(kw) {
            self.advance();
            true
        } else {
            false
        }
    }

    pub(super) fn eat_gt_in_generics(&mut self) -> bool {
        if self.pending_gt {
            self.pending_gt = false;
            return true;
        }
        match self.peek().kind {
            TokenKind::Gt => {
                self.advance();
                true
            }
            TokenKind::Shr => {
                self.pos += 1;
                self.pending_gt = true;
                true
            }
            _ => false,
        }
    }

    pub(super) fn expect(&mut self, kind: &TokenKind, expected_desc: &str) -> bool {
        if self.eat(kind) {
            true
        } else {
            self.syntax_error(
                format!(
                    "expected {expected_desc}, found `{}`",
                    self.peek().display_text()
                ),
                self.cur_span(),
                format!("insert {expected_desc} here"),
            );
            false
        }
    }

    pub(super) fn expect_ident(&mut self, desc: &str) -> Option<(String, SourceSpan)> {
        if !self.pending_gt {
            if let TokenKind::Ident(ref name) = self.peek().kind {
                let n = name.clone();
                let sp = self.cur_span();
                self.advance();
                return Some((n, sp));
            }
        }
        self.syntax_error(
            format!("expected {desc}, found `{}`", self.peek().display_text()),
            self.cur_span(),
            format!("provide a valid identifier for {desc}"),
        );
        None
    }

    pub(super) fn syntax_error(
        &mut self,
        msg: impl Into<String>,
        span: SourceSpan,
        help: impl Into<String>,
    ) {
        let origin = self.cur_origin();
        let mut d = Diagnostic::user_source_with_span("E-RUST-SYNTAX", "parse", msg, span, help);
        if let Some(orig) = origin {
            d.related.push(
                RelatedSpan::new(
                    orig.def_span.file.clone(),
                    orig.def_span.start,
                    orig.def_span.end,
                    format!("in expansion of macro `{}`", orig.macro_name),
                )
                .with_kind("macro_expansion"),
            );
        }
        self.bag.push_boxed(d);
    }

    pub(super) fn recover_to_item_boundary(&mut self) {
        self.pending_gt = false;
        let mut steps = 0;
        while !self.at_eof() && self.recovery_steps < self.max_recovery_steps && steps < 64 {
            if matches!(
                self.peek().kind,
                TokenKind::Semi | TokenKind::RBrace | TokenKind::Pound
            ) || self.is_item_start()
            {
                if matches!(self.peek().kind, TokenKind::Semi | TokenKind::RBrace) {
                    self.advance();
                }
                break;
            }
            self.advance();
            steps += 1;
            self.recovery_steps += 1;
        }
    }

    pub(super) fn recover_to_stmt_boundary(&mut self) {
        self.pending_gt = false;
        let mut steps = 0;
        while !self.at_eof() && self.recovery_steps < self.max_recovery_steps && steps < 64 {
            if matches!(self.peek().kind, TokenKind::Semi | TokenKind::RBrace) {
                if self.peek().kind == TokenKind::Semi {
                    self.advance();
                }
                break;
            }
            self.advance();
            steps += 1;
            self.recovery_steps += 1;
        }
    }

    pub(super) fn depth_enter_or_error(&mut self) -> bool {
        if !self.depth.enter() {
            self.syntax_error(
                "nesting depth exceeds parser recursion limit",
                self.cur_span(),
                "simplify deeply nested expressions, types, or blocks",
            );
            return false;
        }
        true
    }

    fn is_item_start(&self) -> bool {
        if self.pending_gt {
            return false;
        }
        match &self.peek().kind {
            TokenKind::Ident(s) => matches!(
                s.as_str(),
                "pub"
                    | "fn"
                    | "struct"
                    | "enum"
                    | "trait"
                    | "impl"
                    | "type"
                    | "const"
                    | "static"
                    | "mod"
                    | "use"
                    | "extern"
                    | "unsafe"
                    | "async"
                    | "union"
            ),
            _ => false,
        }
    }

    fn parse_crate_file(&mut self) -> CrateFile {
        let mut inner_attrs = Vec::new();
        while self.at(&TokenKind::Pound) && self.peek_n(1).kind == TokenKind::Bang {
            if let Some(a) = self.parse_attr(true) {
                inner_attrs.push(a);
            } else {
                break;
            }
        }
        let mut items = Vec::new();
        while !self.at_eof() {
            let before = self.pos;
            if let Some(item) = self.parse_item() {
                if !is_cfg_test_disabled(&item.attrs) {
                    items.push(item);
                }
            }
            if self.pos == before && !self.at_eof() {
                self.advance();
            }
        }
        CrateFile {
            file: self.file.clone(),
            inner_attrs,
            items,
        }
    }
}
