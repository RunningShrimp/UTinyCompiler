//! r18-c62 token scans for control flow that invalidates the loop-entry
//! guard pairing proof: control tokens hidden inside parenthesized GNU
//! statement expressions, and function-level `goto`/`asm goto` edges that
//! can re-enter a loop past its lexical entry-zero facts.

use super::super::loop_syntax_scan_fn::tok_sym;
use super::super::*;

fn word(tok: &Token) -> Option<&str> {
    match &tok.kind {
        TokenKind::Keyword(k) | TokenKind::Ident(k) => Some(k.as_str()),
        _ => None,
    }
}

/// Conservative rejection of loop control tokens (and labels) nested at any
/// parenthesis depth > 0 inside the loop body.  Statement-level `continue;`
/// at depth 0 stays supported for the pairing walk.
pub(super) fn has_paren_control(toks: &[Token], lo: usize, hi: usize) -> bool {
    let mut depth = 0usize;
    for i in lo..hi.min(toks.len()) {
        if let TokenKind::Symbol(s) = &toks[i].kind {
            if s == "(" {
                depth += 1;
                continue;
            }
            if s == ")" {
                depth = depth.saturating_sub(1);
                continue;
            }
        }
        if depth == 0 {
            continue;
        }
        if let Some(kw) = word(&toks[i])
            && matches!(kw, "continue" | "break" | "return" | "goto")
        {
            return true;
        }
        if matches!(&toks[i].kind, TokenKind::Ident(_))
            && toks.get(i + 1).is_some_and(|t| tok_sym(t, ":"))
            && i > lo
            && is_label_prefix(&toks[i - 1])
        {
            return true;
        }
    }
    false
}

fn is_label_prefix(tok: &Token) -> bool {
    match &tok.kind {
        TokenKind::Symbol(s) => matches!(s.as_str(), "{" | ";" | "}"),
        _ => false,
    }
}

/// True when the whole function token slice contains a `goto` (or computed
/// `goto`, or `asm goto`) that may jump back to a label defined before the
/// loop body at `body_lo`, re-entering the loop with stale entry facts.
/// Forward gotos (the `goto` token precedes its target label) do not re-enter.
pub(in crate::c11::body) fn backward_reentry(toks: &[Token], body_lo: usize) -> bool {
    let limit = body_lo.min(toks.len());
    let pre_labels = collect_label_positions(&toks[..limit]);
    let all_labels = collect_label_positions(toks);
    let mut i = 0;
    while i < toks.len() {
        let Some(w) = word(&toks[i]) else {
            i += 1;
            continue;
        };
        if w == "goto" {
            let Some(next) = toks.get(i + 1) else {
                return true;
            };
            if tok_sym(next, "*") {
                return true;
            }
            let Some(target) = word(next) else {
                return true;
            };
            if pre_labels
                .get(target)
                .is_some_and(|positions| positions.iter().any(|&label_idx| label_idx < i))
            {
                return true;
            }
        } else if matches!(w, "asm" | "__asm" | "__asm__" | "asm_inline")
            && asm_has_goto(toks, i + 1)
            && !all_labels.is_empty()
        {
            return true;
        }
        i += 1;
    }
    false
}

fn collect_label_positions(toks: &[Token]) -> BTreeMap<String, Vec<usize>> {
    let mut labels: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, tok) in toks.iter().enumerate() {
        let TokenKind::Ident(name) = &tok.kind else {
            continue;
        };
        if !toks.get(i + 1).is_some_and(|t| tok_sym(t, ":")) {
            continue;
        }
        let prev = i.checked_sub(1).and_then(|j| toks.get(j));
        let excluded =
            prev.is_some_and(|t| tok_sym(t, "?") || tok_sym(t, ".") || word(t) == Some("case"));
        if !excluded {
            labels.entry(name.clone()).or_default().push(i);
        }
    }
    labels
}

fn asm_has_goto(toks: &[Token], mut j: usize) -> bool {
    for _ in 0..8 {
        let Some(tok) = toks.get(j) else {
            return false;
        };
        if tok_sym(tok, "(") {
            return false;
        }
        let Some(w) = word(tok) else {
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
