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
        //
        // `&ptr->field` only takes the address of a member of the pointed-to
        // object; it does not expose the pointer variable's own storage, so
        // `ptr` itself does not escape and `ptr->field` guards stay valid
        // (dmaengine.h:1125). Keep every other form conservative: `&x`,
        // `&(x)`, `&x[...]`, `&obj.field`, casts and `return &x` all still
        // mark the named local as escaped.
        let mut j = i + 1;
        while matches!(tokens.get(j), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "(") {
            j += 1;
        }
        let followed_by_arrow = matches!(
            tokens.get(j + 1),
            Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "->"
        );
        if !followed_by_arrow
            && let Some(Token {
                kind: TokenKind::Ident(name),
                ..
            }) = tokens.get(j)
        {
            set.insert(name.clone());
        }
    }
    set
}

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn collect_truthy_when(&self, expr: &Expr, when_true: bool, out: &mut Vec<String>) {
        match expr {
            Expr::Unary(UnaryOp::Not, inner, _) => {
                self.collect_truthy_when(inner, !when_true, out);
            }
            Expr::Binary(BinOp::And, l, r, _) if when_true => {
                self.collect_truthy_when(l, true, out);
                self.collect_truthy_when(r, true, out);
            }
            Expr::Binary(BinOp::Or, l, r, _) if !when_true => {
                self.collect_truthy_when(l, false, out);
                self.collect_truthy_when(r, false, out);
            }
            _ => {
                if let Expr::Var(name, _) = expr
                    && when_true
                    && self.find_local(name).is_some()
                    && !out.contains(name)
                {
                    out.push(name.clone());
                }
                if let Some(tag) = self.condition_tag(expr, when_true)
                    && !out.contains(&tag)
                {
                    out.push(tag);
                }
            }
        }
    }

    /// Canonical tag for a condition's value: repeated member conditions guard
    /// locals initialized on one side of an earlier `if` (dmaengine.h:1125).
    pub(super) fn condition_tag(&self, expr: &Expr, mut when_true: bool) -> Option<String> {
        let mut cur = expr;
        while let Expr::Unary(UnaryOp::Not, inner, _) = cur {
            when_true = !when_true;
            cur = inner;
        }
        condition_key(cur).map(|k| format!("$cond:{k}:{}", if when_true { 'T' } else { 'F' }))
    }
}

fn condition_key(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Var(name, _) => Some(format!("v:{name}")),
        Expr::Field(base, field, _) => Some(format!("f:{}:{field}", condition_key(base)?)),
        Expr::Arrow(base, field, _) => Some(format!("a:{}:{field}", condition_key(base)?)),
        Expr::Deref(base, _) => Some(format!("d:{}", condition_key(base)?)),
        Expr::Cast(_, base, _) => condition_key(base),
        _ => None,
    }
}
