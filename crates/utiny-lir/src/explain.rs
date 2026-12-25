use super::*;

pub(crate) fn ptr_int_compatible(a: LirType, b: LirType) -> bool {
    matches!(a, LirType::Ptr) && matches!(b, LirType::Ptr)
}

pub(crate) fn terminator_targets(t: &LirTerminator) -> Vec<usize> {
    match t {
        LirTerminator::Jump(t) => vec![*t],
        LirTerminator::Branch {
            if_true, if_false, ..
        } => vec![*if_true, *if_false],
        LirTerminator::AsmGoto {
            targets,
            fallthrough,
            ..
        } => {
            let mut out = targets.clone();
            out.push(*fallthrough);
            out
        }
        LirTerminator::Return(_) | LirTerminator::Trap { .. } | LirTerminator::Unreachable => {
            Vec::new()
        }
    }
}

/// Iterative dominator-set computation: `dom(b)` = {b} ∪ ⋂_{p ∈ preds(b)} dom(p).
/// Returns a map from block id to the set of blocks that dominate it.
pub(crate) fn compute_dominators(
    f: &LirFunction,
    preds: &std::collections::BTreeMap<usize, Vec<usize>>,
) -> std::collections::BTreeMap<usize, std::collections::BTreeSet<usize>> {
    let all: std::collections::BTreeSet<usize> = f.blocks.iter().map(|b| b.id).collect();
    let mut dom: std::collections::BTreeMap<usize, std::collections::BTreeSet<usize>> =
        std::collections::BTreeMap::new();
    for b in &f.blocks {
        dom.insert(b.id, all.clone());
    }
    dom.insert(f.entry, std::collections::BTreeSet::from([f.entry]));

    let mut changed = true;
    while changed {
        changed = false;
        for b in &f.blocks {
            if b.id == f.entry {
                continue;
            }
            let bpreds = preds.get(&b.id).cloned().unwrap_or_default();
            let mut new_dom = all.clone();
            for p in &bpreds {
                if let Some(pd) = dom.get(p) {
                    new_dom = new_dom.intersection(pd).copied().collect();
                }
            }
            new_dom.insert(b.id);
            if new_dom != *dom.get(&b.id).unwrap_or(&all) {
                dom.insert(b.id, new_dom);
                changed = true;
            }
        }
    }
    dom
}

pub(crate) fn err(code: &str, message: impl Into<String>) -> Box<Diagnostic> {
    Diagnostic::ir_invalid(
        code,
        "lower",
        message,
        "fix the SSA IR structure to satisfy verify_lir_ssa",
    )
}

/// All `E-LIR-*` diagnostic explanation rules for `utiny --explain CODE`.
/// Every rule carries the midend lowering stage (`lower` / `ir_invalid`):
/// these are IR-structure violations, not project-input errors.
pub fn explain_rules() -> Vec<ExplainRule> {
    let mk = |code: &str, summary: &str, rule: &str, bad: &str, good: &str| ExplainRule {
        explain_id: code.to_owned(),
        code: code.to_owned(),
        category: "ir_invalid".to_owned(),
        stage: "lower".to_owned(),
        summary: summary.to_owned(),
        rule: rule.to_owned(),
        applicable_profiles: vec!["*".to_owned()],
        examples: vec![ExplainExample {
            bad: bad.to_owned(),
            good: good.to_owned(),
            note: None,
        }],
    };
    vec![
        mk(
            "E-LIR-ENTRY",
            "LIR function entry block or terminator target is missing",
            "every LirFunction must reference an existing entry block, and every terminator edge must target a block present in the function",
            "LirFunction { entry: 7, blocks: [block 0] }  // entry 7 missing",
            "LirFunction { entry: 0, blocks: [block 0] }  // entry 0 present",
        ),
        mk(
            "E-LIR-SSA-REDEF",
            "an SSA register is defined more than once",
            "in SSA form every register has exactly one definition (parameters plus at most one instruction)",
            "r2 = add r0, r1 ; r2 = sub r0, r1  // r2 defined twice",
            "r2 = add r0, r1 ; r3 = sub r0, r1  // each register defined once",
        ),
        mk(
            "E-LIR-SSA-UNDEF",
            "an SSA register is used before its definition (no dominance)",
            "every use of a register must be dominated by its definition: defined earlier in the same block, or in a block that dominates the use (for phi inputs, available at the predecessor block)",
            "r3 = add r9, r1  // r9 never defined",
            "r2 = add r0, r1 ; r3 = add r2, r0  // r2 defined before use",
        ),
        mk(
            "E-LIR-SSA-PHI-PRED",
            "a phi incoming block is not an actual predecessor",
            "every phi incoming block must be a control-flow predecessor (via a terminator edge) of the phi's block",
            "phi [ (bb1, r1), (bb99, r2) ]  // bb99 is not a predecessor",
            "phi [ (bb1, r1), (bb2, r2) ]  // bb1 and bb2 both branch here",
        ),
        mk(
            "E-LIR-TYPE",
            "an instruction's declared type does not match its operand types",
            "binop/unop/phi declared result types must match the types of their operand registers",
            "r3 = add.i64 r2, r2  // r2 is i32 but declared i64",
            "r3 = add.i32 r2, r2  // operand and declared types agree",
        ),
        mk(
            "E-LIR-STACK-UNDERFLOW",
            "the HIR→LIR operand stack underflowed during lowering",
            "the verified IR v2 operand stack must be balanced; every consuming instruction pops exactly the operands its producers pushed",
            "add  // with an empty operand stack",
            "const 1 ; const 2 ; add  // two operands pushed before add",
        ),
        mk(
            "E-LIR-UNSUPPORTED-TYPE",
            "an IR v2 type is not yet lowerable to LIR",
            "the HIR→LIR lowering covers bool, integers, floats, complex, strings, slices, maps, channels, interfaces, pointers, functions, arrays, structs, unions, tagged enums and dynamic values; enum, Rc and RefCell values do not lower yet",
            "lower(a function using an enum, Rc or RefCell typed value)",
            "lower(a C-family function with scalar, pointer and aggregate values)",
        ),
        mk(
            "E-LIR-UNSUPPORTED-INST",
            "an IR v2 instruction is not yet lowerable to LIR",
            "the HIR→LIR lowering covers constants, dyn boxes, locals, aggregates, tagged enums, slices, strings, maps, fields, wrappers, allocation, pointer memory, int/float/complex ops, comparisons, casts, calls, closures, interfaces, channels, spawn, select, defer and exceptions; instructions without a lowering rule (today the Rc/RefCell family and a few special forms) fail here",
            "lower(a function containing RcNewAt / RefCellNewAt / PanicAt)",
            "lower(a C-family function with scalars, pointers, aggregates and calls)",
        ),
        mk(
            "E-LIR-PASS-VERIFY",
            "a PassManager pass read or produced SSA that fails verify_lir_ssa",
            "every pass must be given and must leave functions that satisfy verify_lir_ssa; the pipeline stops at the first pass that breaks this instead of handing invalid SSA to the next pass",
            "a pass that rewrites a use to a register its block does not dominate",
            "a pass that rewrites uses only to registers available at every use, then reruns verify_lir_ssa",
        ),
    ]
}
