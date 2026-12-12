use super::*;
use utiny_frontends_common::DepthGuard;

pub(super) const MAX_PARSE_DEPTH: usize = 96;
pub fn parse_unit(
    file: &str,
    tokens: Vec<Token>,
    source_len: usize,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> TranslationUnit {
    let mut parser = Parser::new(file, tokens, source_len, bag, recovery_steps);
    let items = parser.parse_items_until(None);
    TranslationUnit { items }
}

pub(super) struct Parser<'a> {
    file: &'a str,
    pub(super) tokens: Vec<Token>,
    pub(super) pos: usize,
    source_len: usize,
    pub(super) bag: &'a mut DiagnosticBag,
    recovery_steps: &'a mut usize,
    depth: DepthGuard,
    pub(super) known_types: BTreeSet<String>,
    pub(super) in_extern_c: bool,
}

#[derive(Default)]
pub(super) struct DeclSpecs {
    pub(super) is_static: bool,
    pub(super) is_inline: bool,
    pub(super) is_constexpr: bool,
    pub(super) is_virtual: bool,
    pub(super) is_explicit: bool,
    pub(super) is_extern: bool,
    pub(super) is_mutable: bool,
    pub(super) is_maybe_unused: bool,
    #[allow(dead_code)]
    is_const: bool,
    #[allow(dead_code)]
    is_volatile: bool,
    pub(super) is_friend: bool,
    pub(super) is_typedef: bool,
}

impl<'a> Parser<'a> {
    fn new(
        file: &'a str,
        tokens: Vec<Token>,
        source_len: usize,
        bag: &'a mut DiagnosticBag,
        recovery_steps: &'a mut usize,
    ) -> Self {
        let mut known_types = BTreeSet::new();
        for t in [
            "size_t",
            "ptrdiff_t",
            "nullptr_t",
            "int8_t",
            "uint8_t",
            "int16_t",
            "uint16_t",
            "int32_t",
            "uint32_t",
            "int64_t",
            "uint64_t",
            "intptr_t",
            "uintptr_t",
            "string",
            "string_view",
            "vector",
            "array",
            "map",
            "unordered_map",
            "set",
            "unordered_set",
            "pair",
            "tuple",
            "optional",
            "unique_ptr",
            "shared_ptr",
            "initializer_list",
            "ostream",
            "ostringstream",
            "exception",
            "runtime_error",
            "logic_error",
            "invalid_argument",
            "out_of_range",
            "length_error",
            "function",
            "numeric_limits",
            "nullopt_t",
        ] {
            known_types.insert(t.to_owned());
        }
        Self {
            file,
            tokens,
            pos: 0,
            source_len,
            bag,
            recovery_steps,
            depth: DepthGuard::new(MAX_PARSE_DEPTH),
            known_types,
            in_extern_c: false,
        }
    }

    pub(super) fn at_end(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    pub(super) fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    pub(super) fn peek_at(&self, offset: usize) -> Option<&Token> {
        self.tokens.get(self.pos + offset)
    }

    pub(super) fn cur_span(&self) -> Span {
        self.peek()
            .map(|t| t.span.clone())
            .unwrap_or(self.source_len..self.source_len)
    }

    pub(super) fn prev_span(&self) -> Span {
        if self.pos > 0 {
            self.tokens[self.pos - 1].span.clone()
        } else {
            0..0
        }
    }

    pub(super) fn peek_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Some(Token { kind: TokenKind::Kw(k), .. }) if *k == kw)
    }

    pub(super) fn peek_sym(&self, sym: &str) -> bool {
        matches!(self.peek(), Some(Token { kind: TokenKind::Sym(s), .. }) if *s == sym)
    }

    pub(super) fn peek_ident(&self, name: &str) -> bool {
        matches!(self.peek(), Some(Token { kind: TokenKind::Ident(n), .. }) if n == name)
    }

    pub(super) fn consume_kw(&mut self, kw: &str) -> bool {
        if self.peek_kw(kw) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn consume_sym(&mut self, sym: &str) -> bool {
        if self.peek_sym(sym) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn consume_ident_eq(&mut self, name: &str) -> bool {
        if self.peek_ident(name) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn consume_any_ident(&mut self) -> Option<(String, Span)> {
        if let Some(Token {
            kind: TokenKind::Ident(s),
            span,
        }) = self.peek().cloned()
        {
            self.pos += 1;
            Some((s, span))
        } else {
            None
        }
    }

    pub(super) fn expect_sym(&mut self, sym: &str) -> Result<Span, ()> {
        if self.peek_sym(sym) {
            let sp = self.cur_span();
            self.pos += 1;
            Ok(sp)
        } else {
            self.err_here(format!("expected `{sym}`"));
            Err(())
        }
    }

    pub(super) fn expect_ident(&mut self) -> Result<(String, Span), ()> {
        if let Some(pair) = self.consume_any_ident() {
            Ok(pair)
        } else {
            self.err_here("expected identifier");
            Err(())
        }
    }

    pub(super) fn consume_template_gt(&mut self) -> bool {
        if self.peek_sym(">") {
            self.pos += 1;
            return true;
        }
        if self.peek_sym(">>") {
            let sp = self.tokens[self.pos].span.clone();
            let mid = (sp.start + 1).min(sp.end);
            self.tokens[self.pos] = Token {
                kind: TokenKind::Sym(">"),
                span: mid..sp.end,
            };
            return true;
        }
        if self.peek_sym(">>=") {
            let sp = self.tokens[self.pos].span.clone();
            let mid = (sp.start + 1).min(sp.end);
            self.tokens[self.pos] = Token {
                kind: TokenKind::Sym(">="),
                span: mid..sp.end,
            };
            return true;
        }
        false
    }

    pub(super) fn err_at(&mut self, span: Span, msg: impl Into<String>) {
        self.bag.push(*Diagnostic::user_source_with_span(
            "E-CPP-SYNTAX",
            "parse",
            msg,
            SourceSpan {
                file: self.file.to_owned(),
                start: span.start,
                end: span.end,
            },
            "check C++20 syntax near this token",
        ));
    }

    pub(super) fn err_here(&mut self, msg: impl Into<String>) {
        let sp = self.cur_span();
        self.err_at(sp, msg);
    }

    /// Speculative-probe diagnostics sink: swaps the diagnostic bag for an
    /// empty scratch bag so a rejected probe cannot leak noise into the real
    /// diagnostic stream. Pair every `enter_probe` with `leave_probe`.
    pub(super) fn enter_probe(&mut self) -> DiagnosticBag {
        let limits = self.bag.limits();
        std::mem::replace(self.bag, DiagnosticBag::new(limits))
    }

    /// Restores the caller's diagnostic bag, discarding probe emissions.
    pub(super) fn leave_probe(&mut self, saved: DiagnosticBag) {
        *self.bag = saved;
    }

    pub(super) fn enter_depth(&mut self) -> Result<(), ()> {
        if self.depth.enter() {
            Ok(())
        } else {
            self.err_here("nesting depth limit exceeded while parsing C++");
            Err(())
        }
    }

    pub(super) fn leave_depth(&mut self) {
        self.depth.leave();
    }

    pub(super) fn sync_to_stmt_or_item(&mut self, prev_pos: usize) -> bool {
        if *self.recovery_steps == 0 {
            self.pos = self.tokens.len();
            return false;
        }
        *self.recovery_steps -= 1;
        if self.pos == prev_pos && !self.at_end() {
            self.pos += 1;
        }
        while !self.at_end() {
            if self.consume_sym(";") {
                return true;
            }
            if self.peek_sym("}") {
                return true;
            }
            self.pos += 1;
        }
        false
    }
}
