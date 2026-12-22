//! r18-c73: detect a function-level `goto` (or `asm goto`, or computed
//! `goto *`) that can enter a label defined inside a `for` loop body.
//!
//! When such a detour exists, a `post` expression unreachable from the loop
//! head can still run at runtime after the detour falls through the labeled
//! statement, so it must not be lowered as a dead zone. The scan is
//! conservative: any function token that names a body label counts, and
//! `asm goto`/computed goto with any body label counts.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// True when the loop body token range `body` defines a label that a
    /// function-scoped `goto` in the current function can reach.
    pub(super) fn loop_body_has_external_label_entry(&self, body: Range<usize>) -> bool {
        let toks = self.tokens;
        let lo = body.start.min(toks.len());
        let hi = body.end.min(toks.len());
        if lo >= hi {
            return false;
        }
        let labels = body_label_names(&toks[lo..hi]);
        if labels.is_empty() {
            return false;
        }
        let mut i = 0usize;
        while i < toks.len() {
            let Some(word) = token_word(&toks[i]) else {
                i += 1;
                continue;
            };
            if word == "goto" {
                match toks.get(i + 1).map(|t| &t.kind) {
                    Some(TokenKind::Symbol(s)) if s == "*" => return true,
                    Some(TokenKind::Ident(name)) if labels.contains(name) => return true,
                    _ => {}
                }
            } else if matches!(word, "asm" | "__asm" | "__asm__" | "asm_inline")
                && asm_has_goto(toks, i + 1)
            {
                return true;
            }
            i += 1;
        }
        false
    }
}

fn token_word(tok: &Token) -> Option<&str> {
    match &tok.kind {
        TokenKind::Keyword(k) | TokenKind::Ident(k) => Some(k.as_str()),
        _ => None,
    }
}

fn is_sym(tok: &Token, sym: &str) -> bool {
    matches!(&tok.kind, TokenKind::Symbol(s) if s == sym)
}

/// Labels defined in the body token slice: `Ident :` excluding `case`
/// labels, ternary `? x :` and member `.x` false positives.
fn body_label_names(toks: &[Token]) -> BTreeSet<String> {
    let mut labels = BTreeSet::new();
    for (i, tok) in toks.iter().enumerate() {
        let TokenKind::Ident(name) = &tok.kind else {
            continue;
        };
        if !toks.get(i + 1).is_some_and(|t| is_sym(t, ":")) {
            continue;
        }
        let excluded = i
            .checked_sub(1)
            .and_then(|j| toks.get(j))
            .is_some_and(|t| is_sym(t, "?") || is_sym(t, ".") || token_word(t) == Some("case"));
        if !excluded {
            labels.insert(name.clone());
        }
    }
    labels
}

/// True when the `asm` statement starting before `j` is an `asm goto`.
fn asm_has_goto(toks: &[Token], mut j: usize) -> bool {
    for _ in 0..8 {
        let Some(tok) = toks.get(j) else {
            return false;
        };
        if is_sym(tok, "(") {
            return false;
        }
        let Some(w) = token_word(tok) else {
            return false;
        };
        if w == "goto" {
            return true;
        }
        if matches!(
            w,
            "volatile"
                | "__volatile__"
                | "__volatile"
                | "inline"
                | "__inline__"
                | "__inline"
                | "const"
        ) {
            j += 1;
            continue;
        }
        return false;
    }
    false
}
