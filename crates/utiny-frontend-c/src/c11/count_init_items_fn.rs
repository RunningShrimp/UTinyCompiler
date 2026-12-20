//! Item counting for the brace initializer of an unsized array. Extracted
//! from restore_tokens_fn.rs (W9-J4, 2026-12-19) when the counter had to
//! learn the element type; designator-aware lengths since W9-J5.
use super::*;

/// W5-R (C11 6.4.5p4 + 6.7.9p15): a bare string-literal RUN (optionally
/// brace-wrapped, no non-string token inside) fills a `char` array of
/// merged decoded bytes + NUL. `Some(length)` for such a list, `None` for
/// every other initializer.
fn string_run_len(tokens: &[Token]) -> Option<usize> {
    let body = match (tokens.first(), tokens.last()) {
        (
            Some(Token {
                kind: TokenKind::Symbol(a),
                ..
            }),
            Some(Token {
                kind: TokenKind::Symbol(b),
                ..
            }),
        ) if a == "{" && b == "}" && tokens.len() >= 2 => &tokens[1..tokens.len() - 1],
        _ => tokens,
    };
    if body.is_empty()
        || !body
            .iter()
            .all(|t| matches!(t.kind, TokenKind::StringLit(_)))
    {
        return None;
    }
    let total: usize = body
        .iter()
        .map(|t| match &t.kind {
            TokenKind::StringLit(b) => b.len(),
            _ => 0,
        })
        .sum();
    Some(total + 1)
}

/// Length an unsized array with element type `elem` takes from its brace
/// initializer (C11 6.7.9p22): one past the highest position an item
/// touches, where a `[n] =` designator moves the position. clang 21.1.8
/// `-std=gnu11` x86_64 (probe 2026-12-19): `int a[] = { [5] = 1 }` has 6
/// elements, `{ [2] = 1, 2 }` has 4. A brace-wrapped run of string literals
/// is one `char` array only when the elements are `char` (`char t[] = {
/// "ab" }`: 3); when the elements are arrays themselves every literal is
/// one element (`char t[][10] = { "ab", "cd" }`: two).
pub(super) fn count_unsized_array_items(
    elem: &C11Type,
    tokens: &[Token],
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> usize {
    if let Some(len) = string_run_len(tokens) {
        if !matches!(elem, C11Type::Array(..)) {
            return len;
        }
    }
    let mut position = 0usize;
    let mut len = 0usize;
    for item in top_level_items(tokens) {
        if item.is_empty() {
            continue;
        }
        match designator_span(item, file, source_len, env) {
            Some(DesignatorSpan::Index(index)) => position = index,
            Some(DesignatorSpan::Range(high)) => position = high,
            None => {}
        }
        len = len.max(position + 1);
        position += 1;
    }
    len
}

enum DesignatorSpan {
    Index(usize),
    Range(usize),
}

/// The elements of the brace list `tokens` (`{` first), split at the commas
/// of its own level; empty for anything that is not a brace list.
fn top_level_items(tokens: &[Token]) -> Vec<&[Token]> {
    if !matches!(tokens.first(), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "{") {
        return Vec::new();
    }
    let mut items = Vec::new();
    let mut depth = 0usize;
    let mut bracket = 0usize;
    let mut start = 1usize;
    for (i, tok) in tokens.iter().enumerate().skip(1) {
        let sym = match &tok.kind {
            TokenKind::Symbol(s) => s.as_str(),
            _ => "",
        };
        match sym {
            "{" => depth += 1,
            "(" | "[" => bracket += 1,
            ")" | "]" => bracket = bracket.saturating_sub(1),
            "}" if depth > 0 => depth -= 1,
            "}" => {
                items.push(&tokens[start..i]);
                break;
            }
            "," if depth == 0 && bracket == 0 => {
                items.push(&tokens[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    items
}

/// The index or inclusive range of the array designator `[n] =` / `[lo ... hi] =`
/// that opens `item`, when the bounds are constant expressions the frontend can
/// evaluate. `None` leaves the running position untouched, so the initializer
/// lowering — which positions items itself — reports an out-of-bounds
/// designator instead of the array silently ending up short.
fn designator_span(
    item: &[Token],
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> Option<DesignatorSpan> {
    let mut depth = 0usize;
    let mut close = None;
    for (i, tok) in item.iter().enumerate().skip(1) {
        if let TokenKind::Symbol(s) = &tok.kind {
            match s.as_str() {
                "[" => depth += 1,
                "]" if depth == 0 => {
                    close = Some(i);
                    break;
                }
                "]" => depth -= 1,
                _ => {}
            }
        }
    }
    let close = close?;
    if !matches!(
        item.get(close + 1),
        Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "="
    ) {
        return None;
    }
    let inner = &item[1..close];
    let mut index = 0usize;
    let low = parse_const_i128(inner, &mut index, file, source_len, env).ok()?;
    if matches!(
        inner.get(index),
        Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "..."
    ) {
        index += 1;
        let high = parse_const_i128(inner, &mut index, file, source_len, env).ok()?;
        (index == inner.len() && low >= 0 && high >= low)
            .then_some(DesignatorSpan::Range(high as usize))
    } else {
        (index == inner.len() && low >= 0).then_some(DesignatorSpan::Index(low as usize))
    }
}
