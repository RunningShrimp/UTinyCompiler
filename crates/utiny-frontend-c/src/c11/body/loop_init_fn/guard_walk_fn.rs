//! r18-c61 structured statement walk for the loop guard pairing proof.
//! Collects body declarations and standalone guard/target assignments while
//! rejecting labels, nested loops, switch, goto, and malformed statements.

use super::super::loop_body_scan_fn::{collect_decl_names, looks_decl_start};
use super::super::loop_syntax_scan_fn::{
    matching_brace, skip_parens, skip_to_semi, tok_kw, tok_sym,
};
use super::super::*;
use super::guard_token_fn::{is_zero_tokens, parse_simple_assign};

pub(super) struct GuardWrite {
    pub(super) lhs_idx: usize,
    pub(super) op_idx: usize,
    pub(super) stmt_end: usize,
    pub(super) block: (usize, usize),
    pub(super) direct_block: bool,
    pub(super) rhs_null: bool,
}

pub(super) struct TargetAssign {
    pub(super) op_idx: usize,
}

pub(super) struct Collector<'a> {
    toks: &'a [Token],
    guard: String,
    target: String,
    pub(super) reject: bool,
    pub(super) declared: BTreeSet<String>,
    pub(super) guard_writes: Vec<GuardWrite>,
    pub(super) target_assigns: Vec<TargetAssign>,
}

impl<'a> Collector<'a> {
    pub(super) fn new(toks: &'a [Token], guard: &str, target: &str) -> Self {
        Self {
            toks,
            guard: guard.to_owned(),
            target: target.to_owned(),
            reject: false,
            declared: BTreeSet::new(),
            guard_writes: Vec::new(),
            target_assigns: Vec::new(),
        }
    }

    pub(super) fn walk_seq(&mut self, mut i: usize, end: usize, block: (usize, usize)) {
        while i < end && !self.reject {
            let next = self.walk_stmt(i, end, block, true);
            if next <= i {
                self.reject = true;
                return;
            }
            i = next;
        }
    }

    fn walk_stmt(&mut self, i: usize, end: usize, block: (usize, usize), direct: bool) -> usize {
        if i >= end {
            return end;
        }
        let tok = &self.toks[i];
        if tok_sym(tok, ";") {
            return i + 1;
        }
        if tok_sym(tok, "{") {
            let Some(close) = matching_brace(self.toks, i, end) else {
                self.reject = true;
                return end;
            };
            self.walk_seq(i + 1, close, (i, close));
            return close + 1;
        }
        if tok_kw(tok, "if") {
            let Some(after_cond) = skip_parens(self.toks, i + 1, end) else {
                self.reject = true;
                return end;
            };
            let after_then = self.walk_stmt(after_cond, end, block, false);
            if self.reject {
                return end;
            }
            if after_then < end && tok_kw(&self.toks[after_then], "else") {
                return self.walk_stmt(after_then + 1, end, block, false);
            }
            return after_then;
        }
        if tok_kw(tok, "return") || tok_kw(tok, "break") || tok_kw(tok, "continue") {
            return skip_to_semi(self.toks, i, end).unwrap_or_else(|| {
                self.reject = true;
                end
            });
        }
        if is_control_kw(tok) {
            self.reject = true;
            return end;
        }
        if matches!(&tok.kind, TokenKind::Ident(_))
            && self.toks.get(i + 1).is_some_and(|t| tok_sym(t, ":"))
        {
            self.reject = true;
            return end;
        }
        if looks_decl_start(self.toks, i, end) {
            let Some(ni) = skip_to_semi(self.toks, i, end) else {
                self.reject = true;
                return end;
            };
            collect_decl_names(self.toks, i, ni, &mut self.declared);
            return ni;
        }
        let Some(ni) = skip_to_semi(self.toks, i, end) else {
            self.reject = true;
            return end;
        };
        if let Some((lhs_idx, op_idx, name)) = parse_simple_assign(self.toks, i, ni) {
            if name == self.guard {
                let rhs_null = is_zero_tokens(&self.toks[op_idx + 1..ni - 1]);
                self.guard_writes.push(GuardWrite {
                    lhs_idx,
                    op_idx,
                    stmt_end: ni,
                    block,
                    direct_block: direct,
                    rhs_null,
                });
            } else if name == self.target {
                self.target_assigns.push(TargetAssign { op_idx });
            }
        }
        ni
    }
}

fn is_control_kw(tok: &Token) -> bool {
    let name = match &tok.kind {
        TokenKind::Keyword(k) | TokenKind::Ident(k) => k.as_str(),
        _ => return false,
    };
    matches!(
        name,
        "for"
            | "while"
            | "do"
            | "switch"
            | "else"
            | "goto"
            | "case"
            | "default"
            | "asm"
            | "__asm"
            | "__asm__"
    )
}

/// Control statement keywords that reject a straight-line pairing interval.
pub(super) fn is_barrier(tok: &Token) -> bool {
    let name = match &tok.kind {
        TokenKind::Keyword(k) | TokenKind::Ident(k) => k.as_str(),
        _ => return false,
    };
    matches!(
        name,
        "if" | "else"
            | "for"
            | "while"
            | "do"
            | "switch"
            | "case"
            | "default"
            | "return"
            | "break"
            | "continue"
            | "goto"
            | "asm"
            | "__asm"
            | "__asm__"
    )
}
