//! Cross-module dead code elimination (ADR-018): removes the functions that
//! neither `main` nor anything `main` calls can reach.

use std::collections::BTreeSet;

use utiny_core::diagnostic::DiagnosticResult;

use super::LirPass;
use crate::{LirFunction, LirInst};

/// The only entry point a whole-program module is known to have.
const ENTRY_NAME: &str = "main";

#[derive(Debug, Clone, Copy, Default)]
pub struct CrossModuleDce;

impl CrossModuleDce {
    pub fn new() -> Self {
        Self
    }

    /// Rewrites `module` in place; returns whether anything was removed.
    pub fn run_on_module(module: &mut Vec<LirFunction>) -> bool {
        if !module.iter().any(|f| f.name == ENTRY_NAME) {
            // Without `main` the entry points of a library are not knowable,
            // so no function is provably dead.
            return false;
        }
        let live = reachable_closure(module);
        let before = module.len();
        module.retain(|f| live.contains(&f.name));
        module.len() != before
    }
}

/// The names reachable from [`ENTRY_NAME`] through direct call edges, the root
/// included.
fn reachable_closure(module: &[LirFunction]) -> BTreeSet<String> {
    let mut live = BTreeSet::new();
    let mut work = vec![ENTRY_NAME.to_owned()];
    while let Some(name) = work.pop() {
        if !live.insert(name.clone()) {
            continue;
        }
        for callee in callees_of(module, &name) {
            work.push(callee);
        }
    }
    live
}

/// Every callee a direct call inside the named function mentions.
fn callees_of(module: &[LirFunction], name: &str) -> Vec<String> {
    let Some(f) = module.iter().find(|f| f.name == name) else {
        return Vec::new();
    };
    f.blocks
        .iter()
        .flat_map(|b| b.insts.iter())
        .filter_map(|inst| match inst {
            LirInst::Call { callee, .. } => Some(callee.clone()),
            _ => None,
        })
        .collect()
}

impl LirPass for CrossModuleDce {
    fn name(&self) -> &'static str {
        "cross-module-dce"
    }

    fn run(&mut self, module: &mut Vec<LirFunction>) -> DiagnosticResult<bool> {
        Ok(Self::run_on_module(module))
    }
}
