//! Route C lazy partition (`TEST-PY3-LAZY`, design
//! `docs/design/py3-route-c-lazy-materialization-design-2026-12-11.md` §3.1).
//!
//! After `prune_unreachable_functions`, a `py3/0.1` program still carries the
//! whole prelude because every prelude def is referenced by a `ConstFunc`
//! registration constant inside the `<builtins>` module dict. Functions whose
//! **only** inbound edges are those `ConstFunc` constants can be moved to
//! `lazy_functions` with a `__lazy:<key>` stub left at their slot: the main
//! table keeps every index stable, and the VM swaps in the real body the first
//! time the stub is called. Edges from `CallDirect`/`MakeClosure` in any
//! retained function force residency (closures must capture a live body,
//! R-1); edges from inside lazy bodies resolve after materialization and may
//! cascade into further stubs.
//!
//! `PY3_NO_LAZY=1` disables the partition entirely (byte-identical to the
//! pre-route-C build) so tests can compare eager vs lazy runs.

use std::collections::BTreeMap;

use utiny_ir::v2::{FunctionIrV2, InstructionV2, ProgramIrV2, TerminatorV2};

pub(super) const LAZY_PREFIX: &str = "__lazy:";

pub(super) fn partition_lazy_functions(program: &mut ProgramIrV2) {
    if std::env::var("PY3_NO_LAZY").is_ok_and(|v| v == "1") {
        return;
    }
    // Fixed-point iteration (design §3.1): a lazifiable function's body may
    // still `CallDirect` other prelude defs, but those edges live in the side
    // table after partitioning and only fire when the VM materializes the
    // caller — the callee stub is swapped then. So lazifiability cascades:
    // each round recomputes call edges over *resident* functions only and
    // grows the lazy set until stable. Closure bodies (MakeClosure) stay
    // resident regardless (R-1: closures must capture a live body).
    let mut lazy: Vec<bool> = vec![false; program.functions.len()];
    loop {
        let mut call_targets: Vec<bool> = vec![false; program.functions.len()];
        let mut const_targets: Vec<bool> = vec![false; program.functions.len()];
        for (idx, function) in program.functions.iter().enumerate() {
            if lazy[idx] {
                continue;
            }
            for block in &function.blocks {
                for inst in &block.instructions {
                    match *inst {
                        InstructionV2::CallDirect { function: callee } => {
                            call_targets[callee] = true;
                        }
                        InstructionV2::MakeClosure {
                            function: callee, ..
                        } => {
                            call_targets[callee] = true;
                            const_targets[callee] = true;
                        }
                        InstructionV2::ConstFunc {
                            function: callee, ..
                        } => {
                            const_targets[callee] = true;
                        }
                        _ => {}
                    }
                }
            }
        }
        let mut grew = false;
        for idx in 0..program.functions.len() {
            if !lazy[idx]
                && const_targets[idx]
                && !call_targets[idx]
                && idx != 0
                && program.functions[idx].name != "main"
            {
                lazy[idx] = true;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    let lazy_keys: Vec<(usize, String)> = program
        .functions
        .iter()
        .enumerate()
        .filter(|(idx, _)| lazy[*idx])
        .map(|(idx, f)| (idx, f.name.clone()))
        .collect();
    if lazy_keys.is_empty() {
        return;
    }
    let mut lazy_functions = BTreeMap::new();
    for (idx, name) in lazy_keys {
        let body = &program.functions[idx];
        lazy_functions.insert(name.clone(), body.clone());
        let params = body.params.clone();
        let results = body.results.clone();
        program.functions[idx] = FunctionIrV2 {
            name: format!("{LAZY_PREFIX}{name}"),
            params,
            results,
            entry: 0,
            blocks: vec![utiny_ir::v2::BlockIrV2 {
                instructions: Vec::new(),
                terminator: TerminatorV2::Return { count: 0 },
            }],
        };
    }
    program.lazy_functions = lazy_functions;
}
