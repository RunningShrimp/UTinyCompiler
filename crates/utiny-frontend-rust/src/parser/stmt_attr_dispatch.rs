//! FIX-09 statement-attribute lookahead helpers, split out of
//! `try_parse_pattern_lit.rs` to keep that dispatcher within the layout
//! budget.

use super::*;

/// FIX-09: statement-level outer attributes must be handled by the block
/// statement machinery, not routed to `parse_item`. This lookahead decides
/// whether the `#[...]` list at the cursor heads a *local item* (`use`,
/// `struct`, `enum`, `trait`, `impl`, `type`, `const`, `static`, `mod`,
/// `union`, `macro_rules`, `pub ...`, `fn`, or an item-header prefix such as
/// `unsafe`/`async`/`extern "..."` directly followed by `fn`). Plain
/// statements (`x += 1;`, `let ...`, macro calls) return false so they stay
/// on the statement path.
pub(super) fn stmt_attrs_followed_by_item(p: &Parser<'_>) -> bool {
    if !(p.at(&TokenKind::Pound) && p.peek_n(1).kind == TokenKind::LBracket) {
        return false;
    }
    let mut i = 2usize;
    loop {
        // `i` sits just past the opening `[` of an attribute list; skip to
        // its matching `]` with bracket-depth balancing (peek_n is
        // OOB-safe and clamps to the trailing Eof token).
        let mut depth = 1usize;
        while depth > 0 && !matches!(p.peek_n(i).kind, TokenKind::Eof) {
            match p.peek_n(i).kind {
                TokenKind::LBracket => depth += 1,
                TokenKind::RBracket => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        if p.peek_n(i).kind == TokenKind::Pound && p.peek_n(i + 1).kind == TokenKind::LBracket {
            i += 2;
            continue;
        }
        break;
    }
    item_start_at_offset(p, i)
}

/// Item-head detection at absolute token offset `i`; mirrors
/// `is_local_item_start`, offset-based so it can look past attribute lists.
pub(super) fn item_start_at_offset(p: &Parser<'_>, i: usize) -> bool {
    let kw_at = |o: usize, kw: &str| p.peek_n(o).is_kw(kw);
    let str_at = |o: usize| matches!(p.peek_n(o).kind, TokenKind::StrLit(_));
    if kw_at(i, "use")
        || kw_at(i, "struct")
        || kw_at(i, "enum")
        || kw_at(i, "trait")
        || kw_at(i, "impl")
        || kw_at(i, "type")
        || kw_at(i, "const")
        || kw_at(i, "static")
        || kw_at(i, "mod")
        || kw_at(i, "union")
        || kw_at(i, "macro_rules")
        || kw_at(i, "pub")
        || kw_at(i, "fn")
    {
        return true;
    }
    for prefix in ["unsafe", "async", "extern"] {
        if kw_at(i, prefix) {
            let mut j = i + 1;
            if prefix == "extern" && str_at(j) {
                j += 1;
            }
            if kw_at(j, "fn") {
                return true;
            }
        }
    }
    false
}
