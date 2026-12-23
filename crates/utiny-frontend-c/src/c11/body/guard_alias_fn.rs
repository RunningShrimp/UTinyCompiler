//! Alias-aware condition-guard normalization and read-only alias detection.

use super::guard_scan_fn::{
    ident, is_void_use, matching_paren, parse_path, simple_alias_lhs, skip_brackets, sym,
};
use super::*;

pub(super) struct AliasInfo {
    pub(super) by_name: BTreeMap<String, BTreeSet<String>>,
    pub(super) safe_amps: BTreeSet<usize>,
}

/// Collects `q = &root:field` local aliases. An alias whose every use is a
/// deref/subscript read keeps its target path out of the write set; any other
/// use (write, call argument, pointer reassignment) marks the target writable.
pub(super) fn collect_aliases(tokens: &[Token]) -> AliasInfo {
    let pointer_used = pointer_used_names(tokens);
    let mut decls: Vec<(String, String, Option<usize>, usize)> = Vec::new();
    let mut lhs_indices = BTreeSet::new();
    for i in 0..tokens.len() {
        if !sym(tokens.get(i), "=") {
            continue;
        }
        let Some(q_idx) = i.checked_sub(1) else {
            continue;
        };
        let Some(name) = ident(tokens.get(q_idx)) else {
            continue;
        };
        if !simple_alias_lhs(tokens, q_idx) {
            continue;
        }
        if sym(tokens.get(i + 1), "&") {
            let Some((path, end)) = parse_path(tokens, i + 2) else {
                continue;
            };
            if !alias_terminates(tokens, end) {
                continue;
            }
            decls.push((name.to_owned(), path, Some(i + 1), q_idx));
            lhs_indices.insert(q_idx);
        } else {
            let Some((path, end)) = parse_path(tokens, i + 1) else {
                continue;
            };
            let root = path.split(':').next().unwrap_or("");
            if !alias_terminates(tokens, end)
                || !(pointer_used.contains(name) || pointer_used.contains(root))
            {
                continue;
            }
            decls.push((name.to_owned(), path, None, q_idx));
            lhs_indices.insert(q_idx);
        }
    }
    let names: BTreeSet<&str> = decls.iter().map(|d| d.0.as_str()).collect();
    let mut mutated = BTreeSet::new();
    for (i, tok) in tokens.iter().enumerate() {
        let Some(name) = ident(Some(tok)) else {
            continue;
        };
        if !names.contains(name) || lhs_indices.contains(&i) || is_void_use(tokens, i) {
            continue;
        }
        if i > 1 && sym(tokens.get(i - 1), "=") && simple_alias_lhs(tokens, i - 2) {
            continue;
        }
        if !read_only_use(tokens, i) {
            mutated.insert(name.to_owned());
        }
    }
    let mut by_name: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut safe_amps = BTreeSet::new();
    for (name, path, amp, _) in decls {
        by_name.entry(name.clone()).or_default().insert(path);
        if let Some(amp) = amp
            && !mutated.contains(&name)
        {
            safe_amps.insert(amp);
        }
    }
    AliasInfo { by_name, safe_amps }
}

fn alias_terminates(tokens: &[Token], end: usize) -> bool {
    sym(tokens.get(end), ";") || sym(tokens.get(end), ",") || sym(tokens.get(end), ")")
}

fn pointer_used_names(tokens: &[Token]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (i, tok) in tokens.iter().enumerate() {
        let Some(name) = ident(Some(tok)) else {
            continue;
        };
        if i > 0 && (sym(tokens.get(i - 1), ".") || sym(tokens.get(i - 1), "->")) {
            continue;
        }
        if sym(tokens.get(i + 1), "->")
            || sym(tokens.get(i + 1), "[")
            || (i > 0 && sym(tokens.get(i - 1), "*"))
        {
            out.insert(name.to_owned());
        }
    }
    out
}

fn read_only_use(tokens: &[Token], i: usize) -> bool {
    if let Some(start) = deref_start(tokens, i) {
        let mut end = if sym(tokens.get(start + 1), "(") {
            let Some(close) = matching_paren(tokens, start + 1) else {
                return false;
            };
            close + 1
        } else {
            i + 1
        };
        while sym(tokens.get(end), ")") {
            end += 1;
        }
        if member_follows(tokens, end) {
            return false;
        }
        return !write_or_escape(tokens, start, end);
    }
    if sym(tokens.get(i + 1), "[") {
        let Some(mut end) = skip_brackets(tokens, i + 1) else {
            return false;
        };
        while sym(tokens.get(end), ")") {
            end += 1;
        }
        if member_follows(tokens, end) {
            return false;
        }
        return !write_or_escape(tokens, i, end);
    }
    false
}

fn member_follows(tokens: &[Token], idx: usize) -> bool {
    sym(tokens.get(idx), ".") || sym(tokens.get(idx), "->")
}

fn deref_start(tokens: &[Token], i: usize) -> Option<usize> {
    if i > 0 && sym(tokens.get(i - 1), "*") {
        return Some(i - 1);
    }
    let mut k = i;
    while k > 0 && sym(tokens.get(k - 1), "(") {
        k -= 1;
    }
    (k < i && k > 0 && sym(tokens.get(k - 1), "*")).then_some(k - 1)
}

fn write_or_escape(tokens: &[Token], start: usize, end: usize) -> bool {
    let mut k = start;
    while k > 0 && sym(tokens.get(k - 1), "(") {
        k -= 1;
    }
    let prefix = k > 0
        && (sym(tokens.get(k - 1), "++")
            || sym(tokens.get(k - 1), "--")
            || sym(tokens.get(k - 1), "&"));
    let suffix = match tokens.get(end).map(|t| &t.kind) {
        Some(TokenKind::Symbol(s)) => matches!(
            s.as_str(),
            "=" | "+="
                | "-="
                | "*="
                | "/="
                | "%="
                | "<<="
                | ">>="
                | "&="
                | "^="
                | "|="
                | "++"
                | "--"
                | "."
                | "->"
        ),
        _ => false,
    };
    prefix || suffix
}

pub(super) enum GuardTarget {
    Bare,
    Path(String),
    Unresolved,
}

/// Normalizes a `$cond:` guard token to a field path, resolving local pointer
/// aliases (`q = &p->flag`, so `*q` guards map to `p:flag`) and appending
/// member suffixes. Derefs with no resolvable alias are conservatively kept
/// untrustworthy rather than allowed to promote an initialized local.
pub(super) fn resolve_guard_target(
    guard: &str,
    aliases: &BTreeMap<String, BTreeSet<String>>,
) -> GuardTarget {
    let Some(rest) = guard.strip_prefix("$cond:") else {
        return GuardTarget::Bare;
    };
    let mut toks: Vec<&str> = rest.split(':').collect();
    if toks.pop().is_none() {
        return GuardTarget::Unresolved;
    }
    let Some(key) = parse_cond_key(&toks) else {
        return GuardTarget::Unresolved;
    };
    match eval_key(&key, aliases) {
        Eval::Var(_) => GuardTarget::Bare,
        Eval::Path(path) => GuardTarget::Path(path),
        Eval::Unresolved => GuardTarget::Unresolved,
    }
}

enum CondKey {
    Var(String),
    Deref(Box<CondKey>),
    Field(Box<CondKey>, String),
    BitMask(Box<CondKey>),
    Compare(Box<CondKey>),
    Pred(Box<CondKey>),
}

fn parse_cond_key(toks: &[&str]) -> Option<CondKey> {
    match *toks.first()? {
        "v" if toks.len() == 2 => Some(CondKey::Var(toks[1].to_owned())),
        "p" if toks.len() == 4 && toks[2] == "v" && !toks[1].is_empty() && !toks[3].is_empty() => {
            Some(CondKey::Pred(Box::new(CondKey::Var(toks[3].to_owned()))))
        }
        "d" if toks.len() >= 3 => Some(CondKey::Deref(Box::new(parse_cond_key(&toks[1..])?))),
        "f" | "a" if toks.len() >= 4 => {
            let field = toks[toks.len() - 1].to_owned();
            let base = parse_cond_key(&toks[1..toks.len() - 1])?;
            Some(CondKey::Field(Box::new(base), field))
        }
        "m" if toks.len() >= 4 => {
            let (&mask, rest) = toks.split_last()?;
            mask.parse::<i128>().ok()?;
            let base = parse_cond_key(&rest[1..])?;
            Some(CondKey::BitMask(Box::new(base)))
        }
        "c" if toks.len() >= 5 => {
            let (&value, rest) = toks.split_last()?;
            let (&op, rest) = rest.split_last()?;
            if !matches!(op, "eq" | "ne" | "lt" | "le" | "gt" | "ge")
                || value.parse::<i128>().is_err()
            {
                return None;
            }
            let base = parse_cond_key(&rest[1..])?;
            Some(CondKey::Compare(Box::new(base)))
        }
        _ => None,
    }
}

enum Eval {
    Var(String),
    Path(String),
    Unresolved,
}

fn eval_key(key: &CondKey, aliases: &BTreeMap<String, BTreeSet<String>>) -> Eval {
    match key {
        CondKey::Var(name) => Eval::Var(name.clone()),
        CondKey::Deref(inner) => match eval_key(inner, aliases) {
            Eval::Var(name) => alias_single(aliases, &name).map_or(Eval::Unresolved, Eval::Path),
            Eval::Path(_) | Eval::Unresolved => Eval::Unresolved,
        },
        CondKey::Field(base, field) => match eval_key(base, aliases) {
            Eval::Var(name) => match alias_single(aliases, &name) {
                Some(path) => Eval::Path(format!("{path}:{field}")),
                None if !aliases.contains_key(&name) => Eval::Path(format!("{name}:{field}")),
                None => Eval::Unresolved,
            },
            Eval::Path(path) => Eval::Path(format!("{path}:{field}")),
            Eval::Unresolved => Eval::Unresolved,
        },
        CondKey::BitMask(inner) | CondKey::Compare(inner) | CondKey::Pred(inner) => {
            eval_key(inner, aliases)
        }
    }
}

fn alias_single(aliases: &BTreeMap<String, BTreeSet<String>>, name: &str) -> Option<String> {
    let paths = aliases.get(name)?;
    if paths.len() != 1 {
        return None;
    }
    paths.iter().next().cloned()
}
