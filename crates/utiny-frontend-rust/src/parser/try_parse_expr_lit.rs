use super::max_parse_depth::MAX_PARSE_DEPTH;
use super::*;

use utiny_frontends_common::DepthGuard;

impl<'a> Parser<'a> {
    pub(super) fn try_parse_expr_lit(&mut self) -> Option<LitExpr> {
        match &self.peek().kind {
            TokenKind::IntLit { value, suffix, .. } => {
                let v = *value as i128;
                let suf = suffix.clone();
                self.advance();
                Some(LitExpr::Int {
                    value: v,
                    suffix: suf,
                })
            }
            TokenKind::FloatLit {
                value_bits, suffix, ..
            } => {
                let b = *value_bits;
                let suf = suffix.clone();
                self.advance();
                Some(LitExpr::Float {
                    bits: b,
                    suffix: suf,
                })
            }
            TokenKind::CharLit(c) => {
                let ch = *c;
                self.advance();
                Some(LitExpr::Char(ch))
            }
            TokenKind::ByteLit(b) => {
                let byte = *b;
                self.advance();
                Some(LitExpr::Byte(byte))
            }
            TokenKind::StrLit(s) => {
                let st = s.clone();
                self.advance();
                Some(LitExpr::Str(st))
            }
            TokenKind::ByteStrLit(bs) => {
                let v = bs.clone();
                self.advance();
                Some(LitExpr::ByteStr(v))
            }
            TokenKind::Ident(s) if s == "true" => {
                self.advance();
                Some(LitExpr::Bool(true))
            }
            TokenKind::Ident(s) if s == "false" => {
                self.advance();
                Some(LitExpr::Bool(false))
            }
            _ => None,
        }
    }

    pub(super) fn collect_delimited_tokens(&mut self) -> Vec<Token> {
        let open = self.peek().kind.clone();
        let close = match open {
            TokenKind::LParen => TokenKind::RParen,
            TokenKind::LBracket => TokenKind::RBracket,
            TokenKind::LBrace => TokenKind::RBrace,
            _ => {
                self.syntax_error(
                    "expected `(`, `[`, or `{` after `!` in macro invocation",
                    self.cur_span(),
                    "delimit macro arguments with `(...)`, `[...]`, or `{...}`",
                );
                return Vec::new();
            }
        };
        self.advance();
        let mut out = Vec::new();
        let mut depth = 1_usize;
        while !self.at_eof() && depth > 0 {
            let tok = self.advance();
            if tok.kind == open {
                depth += 1;
                out.push(tok);
            } else if tok.kind == close {
                depth -= 1;
                if depth > 0 {
                    out.push(tok);
                }
            } else {
                out.push(tok);
            }
        }
        out
    }

    pub(super) fn skip_balanced_group(&mut self) {
        let _ = self.collect_delimited_tokens();
    }

    pub(super) fn prev_end(&self, fallback: usize) -> usize {
        if self.pos > 0 {
            self.tokens
                .get(self.pos - 1)
                .map_or(fallback, |t| t.span.end.max(fallback))
        } else {
            fallback
        }
    }

    pub(super) fn span_from(&self, start: usize, end: usize) -> SourceSpan {
        SourceSpan {
            file: self.file.clone(),
            start,
            end: end.max(start),
        }
    }
}

pub(super) fn expr_is_block_like(kind: &ExprKind) -> bool {
    matches!(
        kind,
        ExprKind::Block { .. }
            | ExprKind::UnsafeBlock(_)
            | ExprKind::AsyncBlock(_)
            | ExprKind::If { .. }
            | ExprKind::IfLet { .. }
            | ExprKind::Match { .. }
            | ExprKind::Loop { .. }
            | ExprKind::While { .. }
            | ExprKind::WhileLet { .. }
            | ExprKind::For { .. }
    )
}

/// Evaluates `#[cfg(...)]` attributes for non-test compilation (`test = false`, `feature = "std"` = true).
pub fn is_cfg_test_disabled(attrs: &[Attr]) -> bool {
    for attr in attrs {
        if attr.name == "cfg" {
            // Simple check: `#[cfg(test)]` -> disabled; `#[cfg(any(test, feature = "std"))]` -> enabled
            if attr.args.len() == 1 && attr.args[0] == "test" {
                return true;
            }
            // `#[cfg(all(test, ...))]` -> disabled
            if attr.args.first().map(String::as_str) == Some("all")
                && attr.args.iter().any(|a| a == "test")
            {
                return true;
            }
        }
    }
    false
}

/// Helper to parse a slice of macro argument tokens as comma-separated expressions.
pub fn parse_macro_arg_exprs(
    file: &str,
    tokens: &[Token],
    limits: DiagnosticLimits,
    bag: &mut DiagnosticBag,
) -> Vec<Expr> {
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut toks = tokens.to_vec();
    let end_span = toks.last().unwrap().span.clone();
    toks.push(Token {
        kind: TokenKind::Eof,
        span: SourceSpan {
            file: end_span.file,
            start: end_span.end,
            end: end_span.end,
        },
        origin: None,
    });
    let mut p = Parser {
        file: file.to_owned(),
        tokens: toks,
        pos: 0,
        pending_gt: false,
        depth: DepthGuard::new(MAX_PARSE_DEPTH),
        recovery_steps: 0,
        max_recovery_steps: limits.max_recovery_steps,
        bag,
    };
    let mut out = Vec::new();
    while !p.at_eof() {
        let before = p.pos;
        out.push(p.parse_expr(true));
        if !p.eat(&TokenKind::Comma) {
            break;
        }
        if p.pos == before {
            break;
        }
    }
    out
}

/// Helper to parse `vec![elem; count]` vs `vec![a, b, c]`.
#[allow(clippy::large_enum_variant)]
pub enum VecMacroArgs {
    Elements(Vec<Expr>),
    Repeat { elem: Expr, count: Expr },
}

pub fn parse_vec_macro_args(
    file: &str,
    tokens: &[Token],
    limits: DiagnosticLimits,
    bag: &mut DiagnosticBag,
) -> VecMacroArgs {
    if tokens.is_empty() {
        return VecMacroArgs::Elements(Vec::new());
    }
    let mut toks = tokens.to_vec();
    let end_span = toks.last().unwrap().span.clone();
    toks.push(Token {
        kind: TokenKind::Eof,
        span: SourceSpan {
            file: end_span.file,
            start: end_span.end,
            end: end_span.end,
        },
        origin: None,
    });
    let mut p = Parser {
        file: file.to_owned(),
        tokens: toks,
        pos: 0,
        pending_gt: false,
        depth: DepthGuard::new(MAX_PARSE_DEPTH),
        recovery_steps: 0,
        max_recovery_steps: limits.max_recovery_steps,
        bag,
    };
    let first = p.parse_expr(true);
    if p.eat(&TokenKind::Semi) {
        let count = p.parse_expr(true);
        return VecMacroArgs::Repeat { elem: first, count };
    }
    let mut elems = vec![first];
    while p.eat(&TokenKind::Comma) && !p.at_eof() {
        let before = p.pos;
        elems.push(p.parse_expr(true));
        if p.pos == before {
            break;
        }
    }
    VecMacroArgs::Elements(elems)
}
