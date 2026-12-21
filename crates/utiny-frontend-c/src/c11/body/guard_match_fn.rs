//! Guard-token dependency matching and address-escape detection shared by
//! branch-merge and flag-implication analysis.

use super::*;

/// A guard token is either a bare local name (label merges) or a
/// `$cond:<key>:<T|F>` condition tag whose key nests `v:<name>` for each
/// referenced local. Invalidating `name` drops every token that depends on it.
pub(super) fn guard_mentions(guard: &str, name: &str) -> bool {
    if guard == name {
        return true;
    }
    let Some(rest) = guard.strip_prefix("$cond:") else {
        return false;
    };
    let toks: Vec<&str> = rest.split(':').collect();
    toks.windows(2)
        .any(|pair| pair[0] == "v" && pair[1] == name)
}

pub(super) fn guard_mentions_any(guard: &str, names: &BTreeSet<String>) -> bool {
    if names.contains(guard) {
        return true;
    }
    let Some(rest) = guard.strip_prefix("$cond:") else {
        return false;
    };
    rest.split(':')
        .collect::<Vec<_>>()
        .windows(2)
        .any(|pair| pair[0] == "v" && names.contains(pair[1]))
}

/// Locals whose address escapes (unary `&` or asm operand storage) may be
/// rewritten through an alias, so guard tokens naming them are untrustworthy.
pub(super) fn addr_escaped_names(tokens: &[Token]) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for i in 0..tokens.len() {
        if i > 0
            && matches!(tokens[i].kind, TokenKind::Symbol(ref s) if s == "(")
            && matches!(tokens[i - 1].kind, TokenKind::StringLit(_))
            && let Some(Token {
                kind: TokenKind::Ident(name),
                ..
            }) = tokens.get(i + 1)
        {
            set.insert(name.clone());
        }
        if !matches!(tokens[i].kind, TokenKind::Symbol(ref s) if s == "&") {
            continue;
        }
        // Conservatively treat every `&` followed by optional `(` and an
        // identifier as address-of, matching `collect_addressed_names`. A
        // previous-token filter misclassifies casts (`(int *)&x`,
        // `(int *)(void *)&x`) and `return &x`-style forms because the token
        // before `&` ends with `)` or another expression-ending token; a
        // binary `&` right operand is only over-approximated, which drops
        // guards (conservative for uninitialized-read reporting).
        let mut j = i + 1;
        while matches!(tokens.get(j), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "(") {
            j += 1;
        }
        if let Some(Token {
            kind: TokenKind::Ident(name),
            ..
        }) = tokens.get(j)
        {
            set.insert(name.clone());
        }
    }
    set
}
