//! r18-c86: syntactic real-loop gate for the loop-free predicate features.
//!
//! A function is "loop-free" only when it contains no `for`, no standalone
//! `while`, and no `do` other than a macro-expanded `do { ... } while (0);`
//! idiom (for example Linux `INIT_WORK` / `printk_once`).  The zero-condition
//! do-while executes its body once and never repeats; source-written loops
//! and every non-zero/macro-expanded `for`/`while` stay on the c80 path.

use super::guard_scan_fn::matching_paren;
use super::*;

pub(super) fn function_loop_free(tokens: &[Token], macro_ranges: &[Range<usize>]) -> bool {
    !scan_real_loop(tokens, macro_ranges)
}

fn scan_real_loop(tokens: &[Token], macro_ranges: &[Range<usize>]) -> bool {
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i].kind {
            TokenKind::Keyword(k) if k == "for" || k == "while" => return true,
            TokenKind::Keyword(k) if k == "do" => {
                if let Some((body_start, body_end, next)) =
                    macro_zero_do_while(tokens, i, macro_ranges)
                {
                    if scan_real_loop(&tokens[body_start..body_end], macro_ranges) {
                        return true;
                    }
                    i = next;
                    continue;
                }
                return true;
            }
            _ => {}
        }
        i += 1;
    }
    false
}

/// Matches `do { ... } while (0);` whose `do` and closing `while` tokens
/// both lie inside one recorded macro expansion range.  Returns the body
/// token range and the index after the semicolon.
fn macro_zero_do_while(
    tokens: &[Token],
    start: usize,
    macro_ranges: &[Range<usize>],
) -> Option<(usize, usize, usize)> {
    if !tokens.get(start + 1).is_some_and(|t| is_sym(t, "{")) {
        return None;
    }
    let close = matching_brace(tokens, start + 1)?;
    let while_idx = close + 1;
    if !tokens.get(while_idx).is_some_and(|t| is_kw(t, "while"))
        || !tokens.get(while_idx + 1).is_some_and(|t| is_sym(t, "("))
    {
        return None;
    }
    let close_paren = matching_paren(tokens, while_idx + 1)?;
    if !zero_condition(&tokens[while_idx + 2..close_paren])
        || !tokens.get(close_paren + 1).is_some_and(|t| is_sym(t, ";"))
    {
        return None;
    }
    let lo = tokens[start].span.start;
    let hi = tokens[close_paren].span.end;
    if !macro_ranges
        .iter()
        .any(|range| range.start <= lo && hi <= range.end)
    {
        return None;
    }
    Some((start + 2, close, close_paren + 2))
}

fn matching_brace(tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, tok) in tokens.iter().enumerate().skip(open) {
        if is_sym(tok, "{") {
            depth += 1;
        } else if is_sym(tok, "}") {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(idx);
            }
        }
    }
    None
}

fn zero_condition(mut tokens: &[Token]) -> bool {
    while tokens.len() >= 2
        && is_sym(&tokens[0], "(")
        && matching_paren(tokens, 0) == Some(tokens.len() - 1)
    {
        tokens = &tokens[1..tokens.len() - 1];
    }
    match tokens {
        [
            Token {
                kind: TokenKind::IntLit(text),
                ..
            },
        ] => is_zero_int_literal(text),
        _ => false,
    }
}

fn is_zero_int_literal(text: &str) -> bool {
    let trimmed = text.trim_end_matches(['u', 'U', 'l', 'L']);
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        !hex.is_empty() && hex.chars().all(|c| c == '0')
    } else if let Some(bin) = trimmed
        .strip_prefix("0b")
        .or_else(|| trimmed.strip_prefix("0B"))
    {
        !bin.is_empty() && bin.chars().all(|c| c == '0')
    } else {
        !trimmed.is_empty() && trimmed.chars().all(|c| c == '0')
    }
}

fn is_sym(tok: &Token, want: &str) -> bool {
    matches!(&tok.kind, TokenKind::Symbol(s) if s == want)
}

fn is_kw(tok: &Token, want: &str) -> bool {
    matches!(&tok.kind, TokenKind::Keyword(k) if k == want)
}
