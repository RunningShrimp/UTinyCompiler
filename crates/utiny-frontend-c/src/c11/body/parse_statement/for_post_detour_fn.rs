//! r18-c74: detect a function-level `goto` (or `asm goto`, or computed
//! `goto *`) that can enter a real label defined inside a `for` loop body.
//!
//! When such a detour exists, a `post` expression unreachable from the loop
//! head can still run at runtime after the detour falls through the labeled
//! statement, so it must not be lowered as a dead zone. Body labels come from
//! the parser's recorded label definitions (`label_positions`), so ternary
//! `? x :`, bitfield `x :` and `case x:` tokens never count; `asm goto` only
//! detours when its fourth colon section names a body label.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// True when the loop body token range `body` defines a real label that a
    /// function-scoped `goto`/`asm goto`/computed `goto` can reach.
    pub(super) fn loop_body_has_external_label_entry(&self, body: Range<usize>) -> bool {
        let toks = self.tokens;
        if body.start >= body.end || body.start >= toks.len() {
            return false;
        }
        let labels: BTreeSet<&str> = self
            .label_positions
            .iter()
            .filter(|(_, pos)| *pos >= body.start && *pos < body.end)
            .map(|(name, _)| name.as_str())
            .collect();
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
                    Some(TokenKind::Ident(name)) if labels.contains(name.as_str()) => {
                        return true;
                    }
                    _ => {}
                }
            } else if matches!(word, "asm" | "__asm" | "__asm__" | "asm_inline")
                && asm_goto_hits_body(toks, i + 1, &labels)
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

/// True when the `asm` statement whose keyword precedes `j` is an `asm goto`
/// whose goto-label table names a body label. Malformed statements fall back
/// to a conservative scan of the parenthesized tokens for a body label name.
fn asm_goto_hits_body(toks: &[Token], mut j: usize, body_labels: &BTreeSet<&str>) -> bool {
    let mut is_goto = false;
    while let Some(w) = toks.get(j).and_then(token_word) {
        match w {
            "volatile" | "__volatile__" | "__volatile" | "inline" | "__inline__" | "__inline"
            | "const" => j += 1,
            "goto" => {
                is_goto = true;
                j += 1;
            }
            _ => break,
        }
    }
    if !is_goto || !toks.get(j).is_some_and(|t| is_sym(t, "(")) {
        return false;
    }
    match asm_goto_labels(toks, j + 1) {
        Some(labels) => labels.iter().any(|name| body_labels.contains(*name)),
        None => asm_has_body_label_ident(toks, j + 1, body_labels),
    }
}

/// Conservative fallback for an unparseable `asm goto`: scan balanced tokens
/// after the opening `(` until its matching `)` for a body label name.
fn asm_has_body_label_ident(toks: &[Token], mut j: usize, body_labels: &BTreeSet<&str>) -> bool {
    let mut depth = 1usize;
    while j < toks.len() && depth > 0 {
        match &toks[j].kind {
            TokenKind::Symbol(s) if s == "(" => depth += 1,
            TokenKind::Symbol(s) if s == ")" => depth -= 1,
            TokenKind::Ident(name) if body_labels.contains(name.as_str()) => return true,
            _ => {}
        }
        j += 1;
    }
    false
}

/// Extracts the goto-label table (fourth colon section) of an `asm goto`
/// starting just inside its opening `(`. Returns `None` when the statement
/// shape does not parse.
fn asm_goto_labels(toks: &[Token], mut j: usize) -> Option<Vec<&str>> {
    let mut parens = 0usize;
    while toks.get(j).is_some_and(|t| is_sym(t, "(")) {
        parens += 1;
        j += 1;
    }
    if !matches!(toks.get(j).map(|t| &t.kind), Some(TokenKind::StringLit(_))) {
        return None;
    }
    while matches!(toks.get(j).map(|t| &t.kind), Some(TokenKind::StringLit(_))) {
        j += 1;
    }
    for _ in 0..parens {
        if !toks.get(j).is_some_and(|t| is_sym(t, ")")) {
            return None;
        }
        j += 1;
    }
    let mut section = 0usize;
    let mut want_label = false;
    let mut labels = Vec::new();
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    while let Some(tok) = toks.get(j) {
        if paren == 0 && bracket == 0 && brace == 0 {
            match &tok.kind {
                TokenKind::Symbol(s) if s == ")" => {
                    return (section >= 4).then_some(labels);
                }
                TokenKind::Symbol(s) if s == ":" => {
                    section += 1;
                    want_label = section == 4;
                    j += 1;
                    continue;
                }
                TokenKind::Symbol(s) if s == "," && section == 4 => {
                    want_label = true;
                    j += 1;
                    continue;
                }
                TokenKind::Ident(name) if section == 4 && want_label => {
                    labels.push(name.as_str());
                    want_label = false;
                    j += 1;
                    continue;
                }
                _ => {}
            }
        }
        match &tok.kind {
            TokenKind::Symbol(s) if s == "(" => paren += 1,
            TokenKind::Symbol(s) if s == ")" => paren = paren.checked_sub(1)?,
            TokenKind::Symbol(s) if s == "[" => bracket += 1,
            TokenKind::Symbol(s) if s == "]" => bracket = bracket.checked_sub(1)?,
            TokenKind::Symbol(s) if s == "{" => brace += 1,
            TokenKind::Symbol(s) if s == "}" => brace = brace.checked_sub(1)?,
            _ => {}
        }
        j += 1;
    }
    None
}
