//! Declaration-initializer detection for the unresolved-lvalue fallback:
//! initializers such as `int x = 0;` or `SP *p = ...;` are not expression
//! writes through the declared object, so they must not conservatively
//! invalidate field guards on the declared name.

use super::super::guard_scan_fn::{ident, matching_paren, skip_brackets, sym};
use super::super::*;
use super::guard_lvalue_fn::{is_decl_kw, is_qual_kw, is_stmt_kw};

fn stmt_start(tokens: &[Token], from: usize) -> usize {
    let (mut paren, mut bracket) = (0usize, 0usize);
    let mut j = from;
    while j > 0 {
        let tok = &tokens[j - 1];
        match &tok.kind {
            TokenKind::Symbol(s) if s == ")" => {
                paren += 1;
                j -= 1;
            }
            TokenKind::Symbol(s) if s == "(" => {
                if paren == 0 {
                    break;
                }
                paren -= 1;
                j -= 1;
            }
            TokenKind::Symbol(s) if s == "]" => {
                bracket += 1;
                j -= 1;
            }
            TokenKind::Symbol(s) if s == "[" => {
                if bracket == 0 {
                    break;
                }
                bracket -= 1;
                j -= 1;
            }
            TokenKind::Symbol(s)
                if paren == 0
                    && bracket == 0
                    && matches!(s.as_str(), ";" | "{" | "}" | ":" | "?") =>
            {
                break;
            }
            TokenKind::Keyword(kw) if paren == 0 && bracket == 0 && is_stmt_kw(kw) => break,
            _ => j -= 1,
        }
    }
    j
}

fn skip_initializer(tokens: &[Token], mut j: usize, eq: usize) -> Option<usize> {
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    while j < tokens.len() {
        if j == eq {
            return None;
        }
        match &tokens[j].kind {
            TokenKind::Symbol(s) if s == "(" => paren += 1,
            TokenKind::Symbol(s) if s == ")" => paren = paren.checked_sub(1)?,
            TokenKind::Symbol(s) if s == "[" => bracket += 1,
            TokenKind::Symbol(s) if s == "]" => bracket = bracket.checked_sub(1)?,
            TokenKind::Symbol(s) if s == "{" => brace += 1,
            TokenKind::Symbol(s) if s == "}" => {
                if brace == 0 {
                    return None;
                }
                brace -= 1;
            }
            TokenKind::Symbol(s) if s == "," && paren == 0 && bracket == 0 && brace == 0 => {
                return Some(j);
            }
            TokenKind::Symbol(s) if s == ";" && paren == 0 && bracket == 0 && brace == 0 => {
                return None;
            }
            _ => {}
        }
        j += 1;
    }
    None
}

fn declarator_end(tokens: &[Token], mut j: usize, eq: usize) -> Option<usize> {
    while j < eq {
        match &tokens[j].kind {
            TokenKind::Symbol(s) if s == "*" => j += 1,
            TokenKind::Keyword(kw) if is_qual_kw(kw) => j += 1,
            TokenKind::Ident(name) if name == "__attribute__" => {
                if !sym(tokens.get(j + 1), "(") {
                    return None;
                }
                let close = matching_paren(tokens, j + 1)?;
                if close >= eq {
                    return None;
                }
                j = close + 1;
            }
            _ => break,
        }
    }
    if j >= eq {
        return None;
    }
    match &tokens[j].kind {
        TokenKind::Ident(_) => j += 1,
        TokenKind::Symbol(s) if s == "(" => {
            let close = matching_paren(tokens, j)?;
            if close >= eq || declarator_end(tokens, j + 1, close)? != close {
                return None;
            }
            j = close + 1;
        }
        _ => return None,
    }
    loop {
        if j >= eq {
            break;
        }
        let next = tokens.get(j)?;
        if sym(Some(next), "[") {
            j = skip_brackets(tokens, j)?;
        } else if sym(Some(next), "(") {
            let close = matching_paren(tokens, j)?;
            if close >= eq {
                return None;
            }
            j = close + 1;
        } else if ident(Some(next)) == Some("__attribute__") && sym(tokens.get(j + 1), "(") {
            let close = matching_paren(tokens, j + 1)?;
            if close >= eq {
                return None;
            }
            j = close + 1;
        } else {
            break;
        }
    }
    (j <= eq).then_some(j)
}

fn is_typed_decl(tokens: &[Token], start: usize, eq: usize) -> bool {
    if !matches!(
        tokens.get(start).map(|t| &t.kind),
        Some(TokenKind::Ident(_))
    ) {
        return false;
    }
    let mut j = start + 1;
    loop {
        if j > eq {
            return false;
        }
        let Some(end) = declarator_end(tokens, j, eq) else {
            return false;
        };
        if end == eq {
            return true;
        }
        match tokens.get(end).map(|t| &t.kind) {
            Some(TokenKind::Symbol(s)) if s == "=" => {
                let Some(comma) = skip_initializer(tokens, end + 1, eq) else {
                    return false;
                };
                j = comma + 1;
            }
            Some(TokenKind::Symbol(s)) if s == "," => j = end + 1,
            _ => return false,
        }
    }
}

pub(super) fn is_declaration_init(tokens: &[Token], lhs_start: usize, eq: usize) -> bool {
    let mut s = stmt_start(tokens, lhs_start);
    while ident(tokens.get(s)) == Some("__attribute__") && sym(tokens.get(s + 1), "(") {
        let Some(close) = matching_paren(tokens, s + 1) else {
            break;
        };
        if close >= eq {
            break;
        }
        s = close + 1;
    }
    match tokens.get(s).map(|t| &t.kind) {
        Some(TokenKind::Keyword(kw)) => is_decl_kw(kw),
        Some(TokenKind::Ident(_)) => is_typed_decl(tokens, s, eq),
        _ => false,
    }
}
