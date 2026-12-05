//! Call-graph recursion check for inlining: only a function that cannot reach
//! itself through direct call edges may be copied.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::{LirFunction, LirInst};

/// Direct-call edges between module functions.
fn call_graph(module: &[LirFunction]) -> BTreeMap<&str, Vec<&str>> {
    let defined: BTreeSet<&str> = module.iter().map(|f| f.name.as_str()).collect();
    let mut graph = BTreeMap::new();
    for f in module {
        let mut callees: Vec<&str> = f
            .blocks
            .iter()
            .flat_map(|b| b.insts.iter())
            .filter_map(|inst| match inst {
                LirInst::Call { callee, .. } => Some(callee.as_str()),
                _ => None,
            })
            .collect();
        callees.sort_unstable();
        callees.dedup();
        callees.retain(|c| defined.contains(c));
        graph.insert(f.name.as_str(), callees);
    }
    graph
}

/// The module function names that may be copied: a function is recursive -
/// directly or through a mutual-recursion cycle - exactly when it can reach
/// itself via at least one call edge.
pub(super) fn inlinable_names(module: &[LirFunction]) -> BTreeSet<String> {
    let graph = call_graph(module);
    let mut ok = BTreeSet::new();
    for (name, callees) in &graph {
        if !reaches_self(name, callees, &graph) {
            ok.insert((*name).to_owned());
        }
    }
    ok
}

/// Whether `name` can reach itself from its own callees.
fn reaches_self(name: &str, callees: &[&str], graph: &BTreeMap<&str, Vec<&str>>) -> bool {
    let mut seen = BTreeSet::new();
    let mut queue: VecDeque<&str> = callees.iter().copied().collect();
    while let Some(next) = queue.pop_front() {
        if next == name {
            return true;
        }
        if seen.insert(next) {
            if let Some(more) = graph.get(next) {
                queue.extend(more.iter().copied());
            }
        }
    }
    false
}
