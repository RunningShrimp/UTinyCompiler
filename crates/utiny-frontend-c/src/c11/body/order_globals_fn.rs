//! File-scope global materialization order.
//!
//! A function body references file-scope globals directly (`table[0]`) and
//! indirectly through other globals' initializers (`static const T *const
//! t[] = { &a, &b };` needs `a`/`b` materialized before `t`). This module
//! computes the transitive reference closure and orders it
//! dependencies-first; initializer cycles fall back to declaration order.

use super::*;

pub(super) fn order_globals<'a>(
    globals: &'a [GlobalVarDecl],
    body_tokens: &[Token],
) -> Vec<&'a GlobalVarDecl> {
    let by_name: BTreeMap<&str, &GlobalVarDecl> =
        globals.iter().map(|gv| (gv.name.as_str(), gv)).collect();
    let mut needed: BTreeSet<&str> = BTreeSet::new();
    for tok in body_tokens {
        if let TokenKind::Ident(n) = &tok.kind {
            if let Some(gv) = by_name.get(n.as_str()) {
                needed.insert(gv.name.as_str());
            }
        }
    }
    let mut worklist: Vec<&str> = needed.iter().copied().collect();
    while let Some(name) = worklist.pop() {
        let Some(gv) = by_name.get(name).copied() else {
            continue;
        };
        let Some(init_toks) = gv.init_tokens.as_ref() else {
            continue;
        };
        for tok in init_toks {
            if let TokenKind::Ident(n) = &tok.kind {
                if let Some(dep) = by_name.get(n.as_str()) {
                    if needed.insert(dep.name.as_str()) {
                        worklist.push(dep.name.as_str());
                    }
                }
            }
        }
    }
    let mut ordered: Vec<&GlobalVarDecl> = Vec::new();
    let mut done: BTreeSet<&str> = BTreeSet::new();
    let mut visiting: BTreeSet<&str> = BTreeSet::new();
    for name in needed.iter() {
        visit_global(
            name,
            &by_name,
            &needed,
            &mut visiting,
            &mut done,
            &mut ordered,
        );
    }
    ordered
}

/// Orders EVERY file-scope global (declaration-order fallback) with its
/// transitive initializer dependencies resolved first. Used by the synthetic
/// module init function (`global_init_fn`), which must bind and initialize
/// all globals of the module — not only the ones a single function body
/// references.
pub(super) fn order_all_globals(globals: &[GlobalVarDecl]) -> Vec<&GlobalVarDecl> {
    let by_name: BTreeMap<&str, &GlobalVarDecl> =
        globals.iter().map(|gv| (gv.name.as_str(), gv)).collect();
    let mut needed: BTreeSet<&str> = by_name.keys().copied().collect();
    let mut worklist: Vec<&str> = needed.iter().copied().collect();
    while let Some(name) = worklist.pop() {
        let Some(gv) = by_name.get(name).copied() else {
            continue;
        };
        let Some(init_toks) = gv.init_tokens.as_ref() else {
            continue;
        };
        for tok in init_toks {
            if let TokenKind::Ident(n) = &tok.kind {
                if let Some(dep) = by_name.get(n.as_str()) {
                    if needed.insert(dep.name.as_str()) {
                        worklist.push(dep.name.as_str());
                    }
                }
            }
        }
    }
    let mut ordered: Vec<&GlobalVarDecl> = Vec::new();
    let mut done: BTreeSet<&str> = BTreeSet::new();
    let mut visiting: BTreeSet<&str> = BTreeSet::new();
    for name in needed.iter() {
        visit_global(
            name,
            &by_name,
            &needed,
            &mut visiting,
            &mut done,
            &mut ordered,
        );
    }
    ordered
}

#[allow(clippy::too_many_arguments)]
fn visit_global<'a>(
    name: &'a str,
    by_name: &BTreeMap<&'a str, &'a GlobalVarDecl>,
    needed: &BTreeSet<&'a str>,
    visiting: &mut BTreeSet<&'a str>,
    done: &mut BTreeSet<&'a str>,
    ordered: &mut Vec<&'a GlobalVarDecl>,
) {
    if done.contains(name) || visiting.contains(name) || !needed.contains(name) {
        return;
    }
    visiting.insert(name);
    if let Some(gv) = by_name.get(name).copied() {
        if let Some(init_toks) = gv.init_tokens.as_ref() {
            for tok in init_toks {
                if let TokenKind::Ident(n) = &tok.kind {
                    visit_global(n.as_str(), by_name, needed, visiting, done, ordered);
                }
            }
        }
        visiting.remove(name);
        done.insert(name);
        ordered.push(gv);
    } else {
        visiting.remove(name);
        done.insert(name);
    }
}
