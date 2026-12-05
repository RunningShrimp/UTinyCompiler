//! Minimal orthogonal SSA register IR (`utiny-lir`) + `verify_lir_ssa`
//! (`ADR-018` Phase 2 pillar 1).
//!
//! A pure-`std` SSA intermediate representation for the middle-end optimization
//! pipeline (`PassManager`). Design goals:
//! - **Orthogonal**: a tiny closed set of scalar/aggregate ops + calls + phi,
//!   with no language-specific constructs;
//! - **SSA**: every [`Reg`] has exactly one definition; uses are dominated by
//!   their definitions (enforced by [`verify_lir_ssa`]);
//! - **Verifiable**: every `PassManager` pass must preserve [`verify_lir_ssa`]
//!   (the `VM(Oracle) == Native(-O0) == Native(-O2)` differential invariant).

use serde::{Deserialize, Serialize};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};

pub mod lower;
pub mod passes;

/// An SSA virtual register (unique value name). Parameters occupy `Reg(0..n)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Reg(pub u32);

/// Minimal scalar type for the SSA pipeline (widened in later phases).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LirType {
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    Ptr,
}

/// Binary operator kinds (subset; extended as the pipeline grows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinOpKind {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
}

/// Unary operator kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnOpKind {
    Neg,
    Not,
}

/// Comparison operator kinds (result is a `Bool`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CmpOpKind {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// Explicit value conversions between scalar LIR types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CastKind {
    Trunc,
    Sext,
    Zext,
    Bitcast,
    IntToFloat,
    FloatToInt,
    FloatToFloat,
}

/// A single SSA instruction (each `dst` is a fresh SSA definition).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "inst", rename_all = "snake_case")]
pub enum LirInst {
    ConstInt {
        dst: Reg,
        ty: LirType,
        bits: u64,
    },
    ConstBool {
        dst: Reg,
        value: bool,
    },
    ConstFloat {
        dst: Reg,
        ty: LirType,
        bits: u64,
    },
    /// A stack slot of `size * count` bytes; `dst` is a `Ptr`.
    Alloca {
        dst: Reg,
        size: u64,
        count: Reg,
    },
    BinOp {
        dst: Reg,
        op: BinOpKind,
        ty: LirType,
        lhs: Reg,
        rhs: Reg,
        /// Trap when the result does not fit `ty` (checked overflow).
        checked: bool,
    },
    UnOp {
        dst: Reg,
        op: UnOpKind,
        ty: LirType,
        src: Reg,
        /// Trap when the result does not fit `ty` (checked overflow).
        checked: bool,
    },
    /// Comparison of two `ty` operands producing a `Bool` in `dst`.
    Cmp {
        dst: Reg,
        op: CmpOpKind,
        ty: LirType,
        lhs: Reg,
        rhs: Reg,
    },
    /// Explicit conversion of `src` from `from` to `to`.
    Cast {
        dst: Reg,
        kind: CastKind,
        from: LirType,
        to: LirType,
        src: Reg,
    },
    /// `dst = base + index * scale` byte address arithmetic; `dst` is a `Ptr`.
    Gep {
        dst: Reg,
        base: Reg,
        index: Reg,
        scale: u64,
    },
    /// `dst = (lhs - rhs) / scale` as an integer.
    PtrDiff {
        dst: Reg,
        ty: LirType,
        lhs: Reg,
        rhs: Reg,
        scale: u64,
    },
    Load {
        dst: Reg,
        ty: LirType,
        addr: Reg,
    },
    Store {
        ty: LirType,
        addr: Reg,
        src: Reg,
    },
    Call {
        dst: Option<Reg>,
        ty: Option<LirType>,
        callee: String,
        args: Vec<Reg>,
    },
    Phi {
        dst: Reg,
        ty: LirType,
        /// `(predecessor_block_id, incoming_reg)` pairs.
        incomings: Vec<(usize, Reg)>,
    },
}

/// Block terminator (exactly one per block).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LirTerminator {
    Jump(usize),
    Branch {
        cond: Reg,
        if_true: usize,
        if_false: usize,
    },
    Return(Vec<Reg>),
    /// Runtime fault: the backend decides how to abort, `code` names the reason.
    Trap {
        code: String,
    },
    Unreachable,
}

/// A basic block: a straight-line instruction sequence + one terminator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LirBlock {
    pub id: usize,
    pub insts: Vec<LirInst>,
    pub terminator: LirTerminator,
}

/// An SSA function: parameters `Reg(0..n)`, basic blocks, and an entry block id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LirFunction {
    pub name: String,
    pub params: Vec<LirType>,
    pub results: Vec<LirType>,
    pub entry: usize,
    pub blocks: Vec<LirBlock>,
}

impl LirFunction {
    /// The entry block (must exist).
    pub fn entry_block(&self) -> Option<&LirBlock> {
        self.blocks.iter().find(|b| b.id == self.entry)
    }

    fn block(&self, id: usize) -> Option<&LirBlock> {
        self.blocks.iter().find(|b| b.id == id)
    }
}

// ============================================================================
// verify_lir_ssa
// ============================================================================

impl LirInst {
    /// The SSA register this instruction defines (if any).
    fn def(&self) -> Option<Reg> {
        match self {
            LirInst::ConstInt { dst, .. }
            | LirInst::ConstBool { dst, .. }
            | LirInst::ConstFloat { dst, .. }
            | LirInst::Alloca { dst, .. }
            | LirInst::BinOp { dst, .. }
            | LirInst::UnOp { dst, .. }
            | LirInst::Cmp { dst, .. }
            | LirInst::Cast { dst, .. }
            | LirInst::Gep { dst, .. }
            | LirInst::PtrDiff { dst, .. }
            | LirInst::Load { dst, .. }
            | LirInst::Phi { dst, .. } => Some(*dst),
            LirInst::Call { dst, .. } => *dst,
            LirInst::Store { .. } => None,
        }
    }

    /// The SSA registers this instruction reads.
    fn uses(&self) -> Vec<Reg> {
        match self {
            LirInst::ConstInt { .. } | LirInst::ConstBool { .. } | LirInst::ConstFloat { .. } => {
                Vec::new()
            }
            LirInst::Alloca { count, .. } => vec![*count],
            LirInst::BinOp { lhs, rhs, .. } => vec![*lhs, *rhs],
            LirInst::UnOp { src, .. } => vec![*src],
            LirInst::Cmp { lhs, rhs, .. } => vec![*lhs, *rhs],
            LirInst::Cast { src, .. } => vec![*src],
            LirInst::Gep { base, index, .. } => vec![*base, *index],
            LirInst::PtrDiff { lhs, rhs, .. } => vec![*lhs, *rhs],
            LirInst::Load { addr, .. } => vec![*addr],
            LirInst::Store { addr, src, .. } => vec![*addr, *src],
            LirInst::Call { args, .. } => args.clone(),
            LirInst::Phi { incomings, .. } => incomings.iter().map(|(_, r)| *r).collect(),
        }
    }

    /// The declared result type of the defined register (if typed).
    fn result_ty(&self) -> Option<LirType> {
        match self {
            LirInst::ConstInt { ty, .. } | LirInst::ConstFloat { ty, .. } => Some(*ty),
            LirInst::ConstBool { .. } => Some(LirType::Bool),
            LirInst::Alloca { .. } | LirInst::Gep { .. } => Some(LirType::Ptr),
            LirInst::BinOp { ty, .. }
            | LirInst::UnOp { ty, .. }
            | LirInst::Load { ty, .. }
            | LirInst::PtrDiff { ty, .. } => Some(*ty),
            LirInst::Cast { to, .. } => Some(*to),
            LirInst::Cmp { .. } => Some(LirType::Bool),
            LirInst::Call { ty, .. } => *ty,
            LirInst::Phi { ty, .. } => Some(*ty),
            LirInst::Store { .. } => None,
        }
    }
}

/// Verifies the SSA invariants of a [`LirFunction`]:
///
/// - `E-LIR-SSA-REDEF`: every `Reg` has exactly one definition (params + insts);
/// - `E-LIR-SSA-UNDEF`: every used `Reg` is defined and dominated by its def
///   (same block before use, or defined in a block that dominates the use);
/// - `E-LIR-SSA-PHI-PRED`: every phi incoming block is an actual predecessor
///   (via terminator edges) of the phi's block;
/// - `E-LIR-TYPE`: instruction declared types match their operand types.
pub fn verify_lir_ssa(f: &LirFunction) -> DiagnosticResult<()> {
    // 0. Entry block must exist and every terminator target must be a real block.
    if f.entry_block().is_none() {
        return Err(err("E-LIR-ENTRY", "entry block id not present in function"));
    }
    for b in &f.blocks {
        for t in terminator_targets(&b.terminator) {
            if f.block(t).is_none() {
                return Err(err(
                    "E-LIR-ENTRY",
                    format!("terminator targets missing block {t}"),
                ));
            }
        }
    }

    // 1. Single-definition: params then per-block instructions.
    let mut def_block: std::collections::BTreeMap<Reg, usize> = std::collections::BTreeMap::new();
    let mut def_ty: std::collections::BTreeMap<Reg, LirType> = std::collections::BTreeMap::new();
    // Params define Reg(0..n) in the entry block.
    for (i, &pty) in f.params.iter().enumerate() {
        let reg = Reg(i as u32);
        def_block.insert(reg, f.entry);
        def_ty.insert(reg, pty);
    }
    for b in &f.blocks {
        for inst in &b.insts {
            if let Some(d) = inst.def() {
                if def_block.contains_key(&d) {
                    return Err(err(
                        "E-LIR-SSA-REDEF",
                        format!("register %{0} defined more than once", d.0)
                            .replace("%{0}", &format!("%{}", d.0)),
                    ));
                }
                def_block.insert(d, b.id);
                if let Some(t) = inst.result_ty() {
                    def_ty.insert(d, t);
                }
            }
        }
    }

    // 2. Dominance: compute predecessor edges and a simple dominator tree via
    //    iterative dataflow (entry dominates all reachable blocks).
    let mut preds: std::collections::BTreeMap<usize, Vec<usize>> =
        std::collections::BTreeMap::new();
    for b in &f.blocks {
        for t in terminator_targets(&b.terminator) {
            preds.entry(t).or_default().push(b.id);
        }
    }
    let doms = compute_dominators(f, &preds);

    // 3a. Phi incoming blocks must be actual predecessors (checked BEFORE the
    // use-availability pass so a non-predecessor phi reports E-LIR-SSA-PHI-PRED
    // rather than a spurious use-before-def).
    for b in &f.blocks {
        for inst in &b.insts {
            if let LirInst::Phi { incomings, .. } = inst {
                let block_preds: std::collections::BTreeSet<usize> = preds
                    .get(&b.id)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                for (pb, _) in incomings {
                    if !block_preds.contains(pb) {
                        return Err(err(
                            "E-LIR-SSA-PHI-PRED",
                            format!(
                                "phi incoming block {pb} is not a predecessor of block {}",
                                b.id
                            ),
                        ));
                    }
                }
            }
        }
    }

    // 3b. Use-after-def: every used reg is defined and (block-level) dominated.
    for b in &f.blocks {
        // Same-block sequential check: track defs seen so far in this block.
        let mut seen: std::collections::BTreeMap<Reg, bool> = std::collections::BTreeMap::new();
        if b.id == f.entry {
            for (i, _) in f.params.iter().enumerate() {
                seen.insert(Reg(i as u32), true);
            }
        }
        for inst in &b.insts {
            // Phi incoming registers are read at the END of the corresponding
            // PREDECESSOR block, not at the phi site — so the incoming reg's def
            // block must dominate that predecessor (or be the predecessor itself),
            // not dominate the phi's block.
            if let LirInst::Phi { incomings, .. } = inst {
                for (pb, u) in incomings {
                    let Some(&def_b) = def_block.get(u) else {
                        return Err(err(
                            "E-LIR-SSA-UNDEF",
                            format!("register %{} used before definition", u.0),
                        ));
                    };
                    let ok = def_b == *pb || doms.get(pb).is_some_and(|d| d.contains(&def_b));
                    if !ok {
                        return Err(err(
                            "E-LIR-SSA-UNDEF",
                            format!(
                                "phi incoming register %{} is not available at predecessor block {pb}",
                                u.0
                            ),
                        ));
                    }
                }
                if let Some(d) = inst.def() {
                    seen.insert(d, true);
                }
                continue;
            }
            for u in inst.uses() {
                let Some(&def_b) = def_block.get(&u) else {
                    return Err(err(
                        "E-LIR-SSA-UNDEF",
                        format!("register %{} used before definition", u.0),
                    ));
                };
                let dominated = if def_b == b.id {
                    // same block: must be defined earlier in the sequence
                    seen.get(&u).copied().unwrap_or(false)
                } else {
                    // different block: def block must dominate this block
                    doms.get(&b.id).is_some_and(|d| d.contains(&def_b))
                };
                if !dominated {
                    return Err(err(
                        "E-LIR-SSA-UNDEF",
                        format!("register %{} used before definition (no dominance)", u.0),
                    ));
                }
            }
            // Record this instruction's definition for subsequent same-block uses.
            if let Some(d) = inst.def() {
                seen.insert(d, true);
            }
        }
    }

    // 4. Type consistency: binop/unop operand types match the declared type.
    for b in &f.blocks {
        for inst in &b.insts {
            match inst {
                LirInst::BinOp { ty, lhs, rhs, .. } => {
                    for op in [lhs, rhs] {
                        if let Some(&ot) = def_ty.get(op) {
                            if ot != *ty && !ptr_int_compatible(ot, *ty) {
                                return Err(err(
                                    "E-LIR-TYPE",
                                    format!(
                                        "binop operand %{} type {ot:?} != declared {ty:?}",
                                        op.0
                                    ),
                                ));
                            }
                        }
                    }
                }
                LirInst::UnOp { ty, src, .. } => {
                    if let Some(&ot) = def_ty.get(src) {
                        if ot != *ty && !ptr_int_compatible(ot, *ty) {
                            return Err(err(
                                "E-LIR-TYPE",
                                format!("unop operand %{} type {ot:?} != declared {ty:?}", src.0),
                            ));
                        }
                    }
                }
                LirInst::Phi { ty, incomings, .. } => {
                    for (_, r) in incomings {
                        if let Some(&ot) = def_ty.get(r) {
                            if ot != *ty && !ptr_int_compatible(ot, *ty) {
                                return Err(err(
                                    "E-LIR-TYPE",
                                    format!("phi operand %{} type {ot:?} != declared {ty:?}", r.0),
                                ));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // 4b. Remaining instruction shapes and terminators: operand/result types
    // must line up and returns must match the declared signature.
    let is_int = |t: LirType| {
        matches!(
            t,
            LirType::I8
                | LirType::I16
                | LirType::I32
                | LirType::I64
                | LirType::U8
                | LirType::U16
                | LirType::U32
                | LirType::U64
        )
    };
    let want = |r: &Reg, expected: LirType, what: &str| -> DiagnosticResult<()> {
        match def_ty.get(r) {
            Some(&t) if t == expected || ptr_int_compatible(t, expected) => Ok(()),
            Some(&t) => Err(err(
                "E-LIR-TYPE",
                format!(
                    "{what} operand %{} has type {t:?}, expected {expected:?}",
                    r.0
                ),
            )),
            None => Ok(()),
        }
    };
    let want_int = |r: &Reg, what: &str| -> DiagnosticResult<()> {
        match def_ty.get(r) {
            Some(&t) if is_int(t) => Ok(()),
            Some(&t) => Err(err(
                "E-LIR-TYPE",
                format!("{what} operand %{} must be an integer, got {t:?}", r.0),
            )),
            None => Ok(()),
        }
    };
    for b in &f.blocks {
        for inst in &b.insts {
            match inst {
                LirInst::Cmp { ty, lhs, rhs, .. } => {
                    want(lhs, *ty, "cmp")?;
                    want(rhs, *ty, "cmp")?;
                }
                LirInst::Alloca { count, .. } => want_int(count, "alloca count")?,
                LirInst::Cast { from, src, .. } => want(src, *from, "cast")?,
                LirInst::Gep { base, index, .. } => {
                    want(base, LirType::Ptr, "gep base")?;
                    want_int(index, "gep index")?;
                }
                LirInst::PtrDiff { ty, lhs, rhs, .. } => {
                    want(lhs, LirType::Ptr, "ptrdiff")?;
                    want(rhs, LirType::Ptr, "ptrdiff")?;
                    if !is_int(*ty) {
                        return Err(err(
                            "E-LIR-TYPE",
                            format!("ptrdiff result must be an integer, got {ty:?}"),
                        ));
                    }
                }
                LirInst::Load { addr, .. } => want(addr, LirType::Ptr, "load address")?,
                LirInst::Store { ty, addr, src } => {
                    want(addr, LirType::Ptr, "store address")?;
                    want(src, *ty, "store value")?;
                }
                _ => {}
            }
        }
        match &b.terminator {
            LirTerminator::Branch { cond, .. } => want(cond, LirType::Bool, "branch condition")?,
            LirTerminator::Return(regs) => {
                if regs.len() != f.results.len() {
                    return Err(err(
                        "E-LIR-TYPE",
                        format!(
                            "return has {} values but the function declares {} results",
                            regs.len(),
                            f.results.len()
                        ),
                    ));
                }
                for (i, r) in regs.iter().enumerate() {
                    want(r, f.results[i], "return value")?;
                }
            }
            _ => {}
        }
    }

    Ok(())
}

fn ptr_int_compatible(a: LirType, b: LirType) -> bool {
    matches!(a, LirType::Ptr) && matches!(b, LirType::Ptr)
}

fn terminator_targets(t: &LirTerminator) -> Vec<usize> {
    match t {
        LirTerminator::Jump(t) => vec![*t],
        LirTerminator::Branch {
            if_true, if_false, ..
        } => vec![*if_true, *if_false],
        LirTerminator::Return(_) | LirTerminator::Trap { .. } | LirTerminator::Unreachable => {
            Vec::new()
        }
    }
}

/// Iterative dominator-set computation: `dom(b)` = {b} ∪ ⋂_{p ∈ preds(b)} dom(p).
/// Returns a map from block id to the set of blocks that dominate it.
fn compute_dominators(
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

fn err(code: &str, message: impl Into<String>) -> Box<Diagnostic> {
    Diagnostic::project_config(
        code,
        message,
        "fix the SSA IR structure to satisfy verify_lir_ssa",
    )
}

// ============================================================================
// --explain rules (AC-NATIVE-10 parity: every E-LIR-* code is 100% explainable)
// ============================================================================

use utiny_core::diagnostic_explain::{ExplainExample, ExplainRule};

/// All `E-LIR-*` diagnostic explanation rules for `utiny --explain CODE`.
pub fn explain_rules() -> Vec<ExplainRule> {
    let mk = |code: &str, summary: &str, rule: &str, bad: &str, good: &str| ExplainRule {
        explain_id: code.to_owned(),
        code: code.to_owned(),
        category: "project_config".to_owned(),
        stage: "project_input".to_owned(),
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
            "the C-family core lowering covers bool, integers, floats, pointers, functions and array/struct/union values in memory; string, slice, map, interface, channel, closure, dynamic, Rc/RefCell, tagged-enum and complex types land with the Go and polyglot lowering",
            "lower(a function using a String or Map typed value)",
            "lower(a C-family function with scalar, pointer and aggregate values)",
        ),
        mk(
            "E-LIR-UNSUPPORTED-INST",
            "an IR v2 instruction is not yet lowerable to LIR",
            "the C-family core lowering covers constants, int/float ops, comparisons, casts, locals, aggregates, pointer memory, direct and extern calls and the scalar stdlib builtins; slices, strings, maps, closures, interfaces, channels, goroutines, defer/panic, exceptions and dynamic values land later",
            "lower(a function containing SliceMakeAt / MapMake / DynContainerAt)",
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
