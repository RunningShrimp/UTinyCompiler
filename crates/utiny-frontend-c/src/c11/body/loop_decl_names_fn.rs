//! r18-c85: strict declaration-start and declarator-name extraction for the
//! scope-aware loop-write resolver.
//!
//! `loop_decl_scan_fn::looks_decl_start` conservatively treats any
//! statement-leading identifier as a possible typedef declaration so the
//! first-iteration proof can bail out.  The shadow resolver needs the
//! opposite balance: an expression statement such as `a * b;` or a call such
//! as `f(*p);` must not inject a fake inner declaration that hides an outer
//! write.  Identifier-led declarations therefore require a visible typedef,
//! and declarator names are extracted per top-level declarator instead of
//! collecting every identifier of the statement.

use super::loop_decl_scan_fn::{looks_decl_start, skip_prefix_group};
use super::loop_syntax_scan_fn::{matching_brace, skip_parens, tok_sym};
use super::*;

pub(super) fn is_loop_decl_start(
    tokens: &[Token],
    start: usize,
    end: usize,
    env: &C11TypeEnv,
) -> bool {
    let mut j = start;
    while j < end {
        if let Some(next) = skip_prefix_group(tokens, j, end) {
            if next <= j {
                break;
            }
            j = next;
            continue;
        }
        break;
    }
    if let Some(Token {
        kind: TokenKind::Ident(name),
        ..
    }) = tokens.get(j).filter(|_| j < end)
    {
        return visible_typedef(name, env) && looks_decl_start(tokens, start, end, env);
    }
    looks_decl_start(tokens, start, end, env)
}

fn visible_typedef(name: &str, env: &C11TypeEnv) -> bool {
    let declared = env.typedefs.contains_key(name)
        || env
            .local_typedef_scopes
            .iter()
            .rev()
            .any(|scope| scope.contains_key(name));
    declared
        && !env
            .local_type_scopes
            .iter()
            .any(|scope| scope.contains_key(name))
}

/// Object declarator names of a declaration statement.  Typedefs, static
/// assertions, struct/union/enum tags and fields, and function parameters are
/// not object bindings and are skipped.
pub(super) fn collect_shadow_decl_names(
    tokens: &[Token],
    start: usize,
    end: usize,
    out: &mut BTreeSet<String>,
) {
    let limit = end.min(tokens.len());
    let mut j = start;
    while j < limit {
        if let Some(next) = skip_prefix_group(tokens, j, limit) {
            if next <= j {
                break;
            }
            j = next;
            continue;
        }
        break;
    }
    if let Some(Token {
        kind: TokenKind::Keyword(k),
        ..
    }) = tokens.get(j).filter(|_| j < limit)
        && matches!(k.as_str(), "typedef" | "_Static_assert" | "static_assert")
    {
        return;
    }
    let mut par = 0usize;
    let mut brk = 0usize;
    let mut brc = 0usize;
    let mut seg_lo = j;
    let mut first = true;
    for (offset, tok) in tokens[j..limit].iter().enumerate() {
        let i = j + offset;
        let top = par == 0 && brk == 0 && brc == 0;
        if top && (tok_sym(tok, ",") || tok_sym(tok, ";")) {
            collect_segment_name(tokens, seg_lo, i, first, out);
            first = false;
            seg_lo = i + 1;
            continue;
        }
        match &tok.kind {
            TokenKind::Symbol(s) if s == "(" => par += 1,
            TokenKind::Symbol(s) if s == ")" => par = par.saturating_sub(1),
            TokenKind::Symbol(s) if s == "[" => brk += 1,
            TokenKind::Symbol(s) if s == "]" => brk = brk.saturating_sub(1),
            TokenKind::Symbol(s) if s == "{" => brc += 1,
            TokenKind::Symbol(s) if s == "}" => brc = brc.saturating_sub(1),
            _ => {}
        }
    }
    if seg_lo < limit {
        collect_segment_name(tokens, seg_lo, limit, first, out);
    }
}

fn collect_segment_name(
    tokens: &[Token],
    lo: usize,
    hi: usize,
    first: bool,
    out: &mut BTreeSet<String>,
) {
    let decl_end = top_level_eq(tokens, lo, hi).unwrap_or(hi);
    let name_start = if first {
        skip_specifiers(tokens, lo, decl_end)
    } else {
        lo
    };
    if let Some(name) = declarator_name(tokens, name_start, decl_end) {
        out.insert(name);
    }
}

fn top_level_eq(tokens: &[Token], lo: usize, hi: usize) -> Option<usize> {
    let mut par = 0usize;
    let mut brk = 0usize;
    let mut brc = 0usize;
    for (offset, tok) in tokens[lo..hi].iter().enumerate() {
        let i = lo + offset;
        match &tok.kind {
            TokenKind::Symbol(s) if s == "(" => par += 1,
            TokenKind::Symbol(s) if s == ")" => par = par.saturating_sub(1),
            TokenKind::Symbol(s) if s == "[" => brk += 1,
            TokenKind::Symbol(s) if s == "]" => brk = brk.saturating_sub(1),
            TokenKind::Symbol(s) if s == "{" => brc += 1,
            TokenKind::Symbol(s) if s == "}" => brc = brc.saturating_sub(1),
            TokenKind::Symbol(s) if s == "=" && par == 0 && brk == 0 && brc == 0 => {
                return Some(i);
            }
            _ => {}
        }
    }
    None
}

fn skip_specifiers(tokens: &[Token], lo: usize, hi: usize) -> usize {
    let mut i = lo;
    let mut saw_type = false;
    while i < hi {
        if let Some(next) = skip_prefix_group(tokens, i, hi) {
            if next > i {
                i = next;
                continue;
            }
        }
        let tok = &tokens[i];
        match &tok.kind {
            TokenKind::Keyword(k) => {
                let word = k.as_str();
                if matches!(word, "struct" | "union" | "enum") {
                    saw_type = true;
                    i += 1;
                    if matches!(tokens.get(i).map(|t| &t.kind), Some(TokenKind::Ident(_))) {
                        i += 1;
                    }
                    if tokens.get(i).is_some_and(|t| tok_sym(t, "{")) {
                        i = matching_brace(tokens, i, hi).map_or(hi, |close| close + 1);
                    }
                    continue;
                }
                if matches!(
                    word,
                    "typeof" | "typeof_unqual" | "__typeof" | "__typeof__" | "_Atomic"
                ) && tokens.get(i + 1).is_some_and(|t| tok_sym(t, "("))
                {
                    i = skip_parens(tokens, i + 1, hi).unwrap_or(hi);
                    saw_type = true;
                    continue;
                }
                if is_qualifier_or_storage(word) && word != "auto" && word != "__auto_type" {
                    i += 1;
                    continue;
                }
                saw_type = true;
                i += 1;
            }
            TokenKind::Ident(_) => {
                if saw_type {
                    break;
                }
                saw_type = true;
                i += 1;
            }
            _ => break,
        }
    }
    i
}

fn is_qualifier_or_storage(word: &str) -> bool {
    matches!(
        word,
        "const"
            | "volatile"
            | "restrict"
            | "_Atomic"
            | "inline"
            | "_Noreturn"
            | "register"
            | "static"
            | "extern"
            | "auto"
            | "typedef"
            | "_Thread_local"
            | "__inline"
            | "__inline__"
            | "__restrict"
            | "__restrict__"
            | "__const"
            | "__volatile"
            | "__volatile__"
            | "__extension__"
            | "__auto_type"
    )
}

fn declarator_name(tokens: &[Token], lo: usize, hi: usize) -> Option<String> {
    let mut i = lo;
    while i < hi {
        if let Some(next) = skip_prefix_group(tokens, i, hi) {
            if next > i {
                i = next;
                continue;
            }
        }
        let tok = &tokens[i];
        if tok_sym(tok, "*") {
            i += 1;
            continue;
        }
        if let TokenKind::Keyword(k) = &tok.kind
            && is_qualifier_or_storage(k.as_str())
            && !matches!(k.as_str(), "auto" | "__auto_type")
        {
            i += 1;
            continue;
        }
        break;
    }
    match tokens.get(i).filter(|_| i < hi).map(|t| &t.kind) {
        Some(TokenKind::Ident(name)) => Some(name.clone()),
        Some(TokenKind::Symbol(s)) if s == "(" => {
            let close = skip_parens(tokens, i, hi)?.checked_sub(1)?;
            tokens[i + 1..close].iter().find_map(|t| match &t.kind {
                TokenKind::Ident(name) => Some(name.clone()),
                _ => None,
            })
        }
        _ => None,
    }
}
