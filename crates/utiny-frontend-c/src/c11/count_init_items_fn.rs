//! Item counting for the brace initializer of an unsized array. Extracted
//! from restore_tokens_fn.rs (W9-J4, 2026-12-19) when the counter had to
//! learn the element type.
use super::*;

/// Counts the top-level brace-initializer items. Commas inside parentheses
/// or brackets (`offsetof(struct S1, b)`, subscripts, compound literals)
/// are not item separators (clang 21.1.8 `-std=gnu11` x86_64 2026-12-18:
/// `unsigned long v[] = { offsetof(struct S1, b) }` folds sizeof(v) == 8,
/// one item).
pub(super) fn count_brace_init_items(tokens: &[Token]) -> usize {
    // W5-R (C11 6.4.5p4 + 6.7.9p15): a bare string-literal RUN (optionally
    // brace-wrapped, no non-string token inside) fills a `char` array of
    // merged decoded bytes + NUL; r6 took the first literal only (3, or 1
    // at file scope).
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
    let run_only = !body.is_empty()
        && body
            .iter()
            .all(|t| matches!(t.kind, TokenKind::StringLit(_)));
    if run_only {
        let total: usize = body
            .iter()
            .map(|t| match &t.kind {
                TokenKind::StringLit(b) => b.len(),
                _ => 0,
            })
            .sum();
        return total + 1;
    }
    count_brace_top_level_items(tokens)
}

/// One item per top-level element of a brace list; nested braces, brackets
/// and parentheses belong to the element they sit in.
fn count_brace_top_level_items(tokens: &[Token]) -> usize {
    if !matches!(tokens.first(), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "{") {
        return 1;
    }
    let mut depth = 0usize;
    let mut paren_depth = 0usize;
    let mut items = 0usize;
    let mut saw_token = false;
    for tok in tokens {
        match &tok.kind {
            TokenKind::Symbol(s) if s == "{" => {
                depth += 1;
                if depth > 1 {
                    saw_token = true;
                }
            }
            TokenKind::Symbol(s) if s == "(" || s == "[" => paren_depth += 1,
            TokenKind::Symbol(s) if s == ")" || s == "]" => {
                paren_depth = paren_depth.saturating_sub(1);
            }
            TokenKind::Symbol(s) if s == "}" => {
                if depth == 1 && saw_token {
                    items += 1;
                    saw_token = false;
                }
                depth = depth.saturating_sub(1);
            }
            TokenKind::Symbol(s) if s == "," && depth == 1 && paren_depth == 0 => {
                if saw_token {
                    items += 1;
                    saw_token = false;
                }
            }
            _ => {
                if depth >= 1 {
                    saw_token = true;
                }
            }
        }
    }
    items
}

/// Length an unsized array with element type `elem` takes from its brace
/// initializer. A brace-wrapped run of string literals is one `char` array
/// only when the elements are `char` (`char t[] = { "ab" }`: 3); when the
/// elements are arrays themselves every literal is one element
/// (`char t[][10] = { "ab", "cd" }`: two).
pub(super) fn count_unsized_array_items(elem: &C11Type, tokens: &[Token]) -> usize {
    if matches!(elem, C11Type::Array(..)) {
        count_brace_top_level_items(tokens)
    } else {
        count_brace_init_items(tokens)
    }
}
