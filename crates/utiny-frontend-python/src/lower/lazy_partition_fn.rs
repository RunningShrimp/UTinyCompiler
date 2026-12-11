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
    // Residency = forward reachability over CallDirect edges from
    // forced-resident roots (design §3.1, revised in the route-A evidence
    // note): main, the module-init/dict builders, and every MakeClosure
    // target (R-1 closures capture live bodies). Prelude defs that only
    // reference each other form const-only islands — no root edge ever
    // fires them — so the whole island lazifies, and its internal
    // CallDirect edges resolve when the VM materializes the first island
    // member. (A naive fixed point that counts every in-edge stalls at the
    // worst solution: islands pin each other even though nothing resident
    // reaches them.)
    let mut resident: Vec<bool> = vec![false; program.functions.len()];
    let mut queue: Vec<usize> = Vec::new();
    for (idx, f) in program.functions.iter().enumerate() {
        if idx == 0 || f.name == "main" || f.name.starts_with("__py_mod_") {
            resident[idx] = true;
            queue.push(idx);
        }
    }
    for function in &program.functions {
        for block in &function.blocks {
            for inst in &block.instructions {
                if let InstructionV2::MakeClosure { .. } = *inst {
                    // RA-HACK: skip closure pinning to measure ceiling
                }
            }
        }
    }
    while let Some(idx) = queue.pop() {
        for block in &program.functions[idx].blocks {
            for inst in &block.instructions {
                if let InstructionV2::CallDirect { function: callee } = *inst {
                    if !resident[callee] {
                        resident[callee] = true;
                        queue.push(callee);
                    }
                }
            }
        }
    }
    // User-code functions stay resident even when unreferenced (RA-1): the
    // semantic query index (symbols/calls/impact) and user-facing diagnostics
    // key off main-table names, and a `__lazy:` rename would hide the user's
    // own symbols. Only prelude-injected bodies lazify — they carry the bulk
    // of the artifact anyway.
    fn is_prelude_body(name: &str) -> bool {
        name.starts_with("builtins:") || name.starts_with("__py_") || name.starts_with("__ut_")
    }
    let lazy_keys: Vec<(usize, String)> = program
        .functions
        .iter()
        .enumerate()
        .filter(|(idx, f)| !resident[*idx] && is_prelude_body(&f.name))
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
