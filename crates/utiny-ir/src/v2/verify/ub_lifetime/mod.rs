//! Temporal heap-lifecycle checks for module IR v2 (check --miri surface).
//!
//! ADR-018 Phase 5: utiny check --miri traces heap allocations through their
//! whole lifecycle. The analysis is deliberately definite-only: a site joins
//! the freed set when every path to a block has released it, and joins the
//! initialized set only when every path stored through it (or it came from a
//! zero-filling allocator). Findings are raised in a second pass against the
//! converged per-block states, so later merges can retract a fact before it
//! is ever reported. Unknown provenance never produces a finding, so real
//! frontend programs cannot trigger false positives. Unlike the ownership
//! pass, every function in the module is inspected: temporal safety is not
//! tied to the export surface.
//!
//! Callees are summarized before callers: a per-function free summary (which
//! parameter indexes are definitely released on every path) lets a CallDirect
//! release the caller's allocation when its argument flows through. Summary
//! iteration is bounded by the function count, so the pass stays definite
//! only and always terminates.

use utiny_core::diagnostic::DiagnosticResult;

mod call_transport;
mod errors;
mod heap_flow;
mod origins;
mod ptr_arith;
mod replay_fallback;
mod report;
mod sites;
mod state;
mod summary;
mod trace;

use report::report_function;
use summary::{FuncSummary, fixpoint, prepare, summarize};

use crate::v2::module::VerifiedModuleIrV2;
use crate::v2::types::*;

pub fn check_module_undefined_behavior(module: &VerifiedModuleIrV2) -> DiagnosticResult<()> {
    let module = module.module();
    let import_sigs: Vec<(Vec<TypeId>, Vec<TypeId>)> = module
        .imports
        .iter()
        .map(|i| (i.params.clone(), i.results.clone()))
        .collect();
    let mut prepared = Vec::with_capacity(module.functions.len());
    for func in &module.functions {
        prepared.push(prepare(module, &import_sigs, func)?);
    }
    let mut summaries: Vec<FuncSummary> = vec![FuncSummary::default(); module.functions.len()];
    for _ in 0..=module.functions.len() + 2 {
        let mut changed = false;
        for (idx, func) in module.functions.iter().enumerate() {
            let states = fixpoint(module, &import_sigs, &summaries, func, &prepared[idx])?;
            let frees = summarize(
                module,
                &import_sigs,
                &summaries,
                func,
                &prepared[idx],
                &states,
            )?;
            if frees != summaries[idx] {
                summaries[idx] = frees;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for (idx, func) in module.functions.iter().enumerate() {
        report_function(module, &import_sigs, &summaries, func, &prepared[idx])?;
    }
    Ok(())
}
