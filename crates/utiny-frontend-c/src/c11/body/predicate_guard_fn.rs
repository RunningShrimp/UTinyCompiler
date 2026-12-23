//! r18-c81: path-fact capture and predicate call discovery for label guards.
//!
//! Goto edges and fallthrough paths carry their active truthiness/condition
//! facts into label merges.  Only references to the same local declaration
//! are usable after shadowing, so each fact snapshot records the bindings it
//! was captured under.

use super::guard_snapshot_fn::guard_referenced_locals;
use super::*;
use crate::c11::predicate_summary::PredicateSummary;

#[derive(Clone, Default)]
pub(super) struct PathFacts {
    pub(super) facts: Vec<String>,
    pub(super) bindings: BTreeMap<String, Range<usize>>,
}

#[derive(Clone)]
pub(super) struct CandidateMeta {
    pub(super) decl: Range<usize>,
    pub(super) pointer: bool,
}

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn snapshot_path_facts(&self) -> PathFacts {
        let facts: Vec<String> = self
            .flow_truthy
            .iter()
            .filter(|fact| self.path_fact_stable(fact))
            .cloned()
            .collect();
        let mut bindings = BTreeMap::new();
        for fact in &facts {
            for name in guard_referenced_locals(fact) {
                if bindings.contains_key(name) {
                    continue;
                }
                if let Some(loc) = self.find_local(name) {
                    bindings.insert(name.to_owned(), loc.declaration.clone());
                }
            }
        }
        PathFacts { facts, bindings }
    }
}

/// Records, per local variable name, the summarized predicate functions
/// called with a simple variable argument anywhere in this function.  The
/// candidate set is only a filter: the guard is still derived from the
/// actual path facts and the predicate's body-derived summary.
pub(super) fn collect_predicate_arg_vars(
    tokens: &[Token],
    summaries: &BTreeMap<String, PredicateSummary>,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut i = 0;
    while i < tokens.len() {
        let TokenKind::Ident(fname) = &tokens[i].kind else {
            i += 1;
            continue;
        };
        if !summaries.contains_key(fname.as_str())
            || !is_sym(tokens.get(i + 1), "(")
            || (i > 0 && (is_sym(tokens.get(i - 1), ".") || is_sym(tokens.get(i - 1), "->")))
        {
            i += 1;
            continue;
        }
        let start = i + 2;
        let mut depth = 0usize;
        let mut end = start;
        while end < tokens.len() {
            match &tokens[end].kind {
                TokenKind::Symbol(s) if matches!(s.as_str(), "(" | "[" | "{") => depth += 1,
                TokenKind::Symbol(s) if matches!(s.as_str(), ")" | "]" | "}") => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                TokenKind::Symbol(s) if s == "," && depth == 0 => break,
                _ => {}
            }
            end += 1;
        }
        if let Some(var) = simple_arg_var(&tokens[start..end])
            && is_ident(&var)
        {
            out.entry(var).or_default().insert(fname.clone());
        }
        i += 1;
    }
    out
}

fn simple_arg_var(mut tokens: &[Token]) -> Option<String> {
    loop {
        if tokens.len() < 2 || !is_sym(tokens.first(), "(") {
            break;
        }
        let mut depth = 0usize;
        let mut close = None;
        for (idx, tok) in tokens.iter().enumerate() {
            match &tok.kind {
                TokenKind::Symbol(s) if s == "(" => depth += 1,
                TokenKind::Symbol(s) if s == ")" => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        close = Some(idx);
                        break;
                    }
                }
                _ => {}
            }
        }
        let close = close?;
        if close == tokens.len() - 1 {
            // Whole argument is parenthesized: unwrap and retry (`(p)`).
            tokens = &tokens[1..close];
            continue;
        }
        if !looks_like_type(&tokens[1..close]) {
            return None;
        }
        // Leading cast group: `(void *)p`.
        tokens = &tokens[close + 1..];
    }
    match tokens {
        [
            Token {
                kind: TokenKind::Ident(name),
                ..
            },
        ] => Some(name.clone()),
        _ => None,
    }
}

fn looks_like_type(tokens: &[Token]) -> bool {
    !tokens.is_empty()
        && tokens.iter().all(|tok| match &tok.kind {
            TokenKind::Keyword(_) | TokenKind::Ident(_) => true,
            TokenKind::Symbol(s) => s == "*",
            _ => false,
        })
}

pub(super) fn negate_guard_fact(guard: &str) -> Option<String> {
    let guard = guard.trim();
    if guard.is_empty() || guard.contains('&') {
        return None;
    }
    if let Some(rest) = guard.strip_prefix("$cond:") {
        if let Some(body) = rest.strip_suffix(":T") {
            return Some(format!("$cond:{body}:F"));
        }
        if let Some(body) = rest.strip_suffix(":F") {
            return Some(format!("$cond:{body}:T"));
        }
        return None;
    }
    if is_ident(guard) {
        return Some(format!("$cond:v:{guard}:F"));
    }
    None
}

pub(super) fn build_scope_meta(
    scopes: &[BTreeMap<String, Local>],
) -> (
    Vec<BTreeMap<String, CandidateMeta>>,
    BTreeMap<String, usize>,
) {
    let mut metas = Vec::with_capacity(scopes.len());
    for scope in scopes {
        let mut map = BTreeMap::new();
        for (name, loc) in scope {
            map.insert(
                name.clone(),
                CandidateMeta {
                    decl: loc.declaration.clone(),
                    pointer: matches!(loc.ty.strip_aligned(), C11Type::Pointer { .. }),
                },
            );
        }
        metas.push(map);
    }
    let mut innermost = BTreeMap::new();
    for (idx, scope) in scopes.iter().enumerate() {
        for name in scope.keys() {
            innermost.insert(name.clone(), idx);
        }
    }
    (metas, innermost)
}

fn is_sym(tok: Option<&Token>, want: &str) -> bool {
    matches!(tok.map(|t| &t.kind), Some(TokenKind::Symbol(s)) if s == want)
}

fn is_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}
