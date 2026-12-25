//! r18-c86: loop-free gate, predicate condition-key helpers, path-fact
//! capture and predicate call discovery for label guards.
//!
//! Everything here is enabled only for functions whose body tokens contain
//! no real `for`/`while`/`do` keyword.  Loop-containing functions keep the
//! pre-existing c80 behavior unchanged.

use super::guard_scan_fn::matching_paren;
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

/// Splits `$cond:p:<fn>:v:<name>:<T|F>` into `(<fn>, <name>)`.
pub(super) fn predicate_fact_parts(fact: &str) -> Option<(&str, &str)> {
    let body = fact.strip_prefix("$cond:p:")?;
    let body = body
        .strip_suffix(":T")
        .or_else(|| body.strip_suffix(":F"))?;
    let (fname, arg) = body.split_once(':')?;
    let name = arg.strip_prefix("v:")?;
    if is_ident(fname) && is_ident(name) {
        Some((fname, name))
    } else {
        None
    }
}

pub(super) fn predicate_fact_name(fact: &str) -> Option<&str> {
    predicate_fact_parts(fact).map(|(_, name)| name)
}

fn is_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// True when a predicate fact may be generated/active in this function.
    pub(super) fn predicate_fact_allowed(&self, fact: &str) -> bool {
        if !fact.starts_with("$cond:p:") {
            return true;
        }
        let Some((fname, name)) = predicate_fact_parts(fact) else {
            return false;
        };
        self.predicate_paths_enabled
            && self.env.predicate_summaries.contains_key(fname)
            && self.predicate_arg_local_allowed(name)
    }

    /// Strict predicate argument eligibility: a visible simple local object
    /// pointer that is not static/global, volatile/atomic, address-taken,
    /// escaped, or a spilled stack cell.
    pub(super) fn predicate_arg_local_allowed(&self, name: &str) -> bool {
        if self.enum_const_resolves(name).is_some() || !self.var_resolves_to_local(name) {
            return false;
        }
        let Some(loc) = self.find_local(name) else {
            return false;
        };
        !loc.is_static_or_global
            && !loc.is_stack_cell
            && !loc.quals.is_volatile
            && !loc.quals.is_atomic
            && !loc.ty.is_poisoned()
            && matches!(loc.ty.strip_aligned(), C11Type::Pointer { .. })
            && !self.addressed.contains(name)
            && !self.escaped_names().contains_name(name)
    }

    pub(super) fn snapshot_path_facts(&self) -> PathFacts {
        if !self.predicate_paths_enabled {
            return PathFacts::default();
        }
        let facts: Vec<String> = self
            .flow_truthy
            .iter()
            .filter(|fact| self.flow_fact_allowed(fact))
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
/// called with a simple local variable argument anywhere in this function.
/// The candidate set is only a filter: the guard is still derived from the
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

/// Accepts only `name` or a parenthesized `name`; casts and every complex
/// argument expression are rejected so they can never share a `v:name` key.
fn simple_arg_var(mut tokens: &[Token]) -> Option<String> {
    loop {
        if let [
            Token {
                kind: TokenKind::Ident(name),
                ..
            },
        ] = tokens
        {
            return Some(name.clone());
        }
        if tokens.len() < 3
            || !is_sym(tokens.first(), "(")
            || matching_paren(tokens, 0) != Some(tokens.len() - 1)
        {
            return None;
        }
        tokens = &tokens[1..tokens.len() - 1];
    }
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
