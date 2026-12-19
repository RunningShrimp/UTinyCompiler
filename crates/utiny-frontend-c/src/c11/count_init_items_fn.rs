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
        if let Some(index) = designator_index(item, file, source_len, env) {
            position = index;
        }
        len = len.max(position + 1);
        position += 1;
    }
    len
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

/// The index of the array designator `[n] =` that opens `item`, when `n` is
/// a constant expression the frontend can evaluate. `None` leaves the
/// running position untouched, so the initializer lowering — which positions
/// items itself — reports an out-of-bounds designator instead of the array
/// silently ending up short.
fn designator_index(
    item: &[Token],
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> Option<usize> {
    let close =
        (1..item.len()).find(|&i| matches!(&item[i].kind, TokenKind::Symbol(s) if s == "]"))?;
    if !matches!(
        item.get(close + 1),
        Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "="
    ) {
        return None;
    }
    let mut index = 0usize;
    let value = parse_const_i128(&item[1..close], &mut index, file, source_len, env).ok()?;
    (index == close - 1 && value >= 0).then_some(value as usize)
}
