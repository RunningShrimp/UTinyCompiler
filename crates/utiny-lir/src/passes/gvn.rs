//! GVN, value numbering (ADR-018): merges a pure expression with an identical
//! one computed earlier in the same block or in a block that dominates it.

use utiny_core::diagnostic::DiagnosticResult;

use super::{LirPass, cfg, cfg::Cfg};
use crate::{BinOpKind, CastKind, CmpOpKind, LirFunction, LirInst, LirType, Reg, UnOpKind};

/// The value of one mergeable instruction: everything but its destination.
/// The `checked` flags are part of the key - merging a checked signed add
/// into an unchecked twin would delete the overflow trap. A linear table is
/// enough because functions are small; the IR op enums carry neither `Ord`
/// nor `Hash`. The fields follow those of the instruction.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Key {
    ConstBool(bool),
    ConstInt(LirType, u64),
    ConstFloat(LirType, u64),
    BinOp(BinOpKind, LirType, Reg, Reg, bool),
    UnOp(UnOpKind, LirType, Reg, bool),
    Cmp(CmpOpKind, LirType, Reg, Reg),
    Cast(CastKind, LirType, LirType, Reg),
    Gep(Reg, Reg, u64),
    PtrDiff(LirType, Reg, Reg, u64),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Gvn;

impl Gvn {
    pub fn new() -> Self {
        Self
    }

    /// Rewrites `f` in place; returns whether anything changed.
    pub fn run_on_function(f: &mut LirFunction) -> bool {
        let cfg = Cfg::build(f);
        let mut table: Vec<(Key, Reg)> = Vec::new();
        let mut changed = false;
        walk(f, &cfg, cfg.entry, &mut table, &mut changed);
        changed
    }
}

impl LirPass for Gvn {
    fn name(&self) -> &'static str {
        "gvn"
    }

    fn run(&mut self, module: &mut Vec<LirFunction>) -> DiagnosticResult<bool> {
        Ok(module
            .iter_mut()
            .map(Self::run_on_function)
            .fold(false, |a, b| a | b))
    }
}

/// Walks the dominator tree with one scoped table: each block sees its
/// dominators' entries and truncates back to its own scope when the recursion
/// returns. An entry in the table was defined in a dominating block, so
/// rewiring a duplicate to it keeps SSA dominance intact.
fn walk(
    f: &mut LirFunction,
    cfg: &Cfg,
    block: usize,
    table: &mut Vec<(Key, Reg)>,
    changed: &mut bool,
) {
    let Some(bi) = cfg::block_index(f, block) else {
        return;
    };
    let scope = table.len();
    let mut merged: Vec<usize> = Vec::new();
    let count = f.blocks[bi].insts.len();
    for i in 0..count {
        let inst = f.blocks[bi].insts[i].clone();
        let (Some(def), Some(key)) = (inst.def(), value_key(&inst)) else {
            continue;
        };
        if let Some(&(_, earlier)) = table.iter().find(|(k, _)| *k == key) {
            cfg::replace_uses(f, def, earlier);
            merged.push(i);
            *changed = true;
        } else {
            table.push((key, def));
        }
    }
    for i in merged.into_iter().rev() {
        f.blocks[bi].insts.remove(i);
    }
    for child in cfg.children.get(&block).cloned().unwrap_or_default() {
        walk(f, cfg, child, table, changed);
    }
    // Children pop their own entries before returning, so this scope is back
    // on top of the table.
    table.truncate(scope);
}

/// The mergeable value of `inst`, or `None` for instructions that are never
/// merged: allocas, loads, stores, calls, phis, and everything `may_trap`
/// flags as potentially faulting.
fn value_key(inst: &LirInst) -> Option<Key> {
    let key = match inst {
        LirInst::ConstBool { value, .. } => Key::ConstBool(*value),
        LirInst::ConstInt { ty, bits, .. } => Key::ConstInt(*ty, *bits),
        LirInst::ConstFloat { ty, bits, .. } => Key::ConstFloat(*ty, *bits),
        LirInst::BinOp {
            op,
            ty,
            lhs,
            rhs,
            checked,
            ..
        } => Key::BinOp(*op, *ty, *lhs, *rhs, *checked),
        LirInst::UnOp {
            op,
            ty,
            src,
            checked,
            ..
        } => Key::UnOp(*op, *ty, *src, *checked),
        LirInst::Cmp {
            op, ty, lhs, rhs, ..
        } => Key::Cmp(*op, *ty, *lhs, *rhs),
        LirInst::Cast {
            kind,
            from,
            to,
            src,
            ..
        } => Key::Cast(*kind, *from, *to, *src),
        LirInst::Gep {
            base, index, scale, ..
        } => Key::Gep(*base, *index, *scale),
        LirInst::PtrDiff {
            ty,
            lhs,
            rhs,
            scale,
            ..
        } => Key::PtrDiff(*ty, *lhs, *rhs, *scale),
        LirInst::CellAddr { .. }
        | LirInst::Alloca { .. }
        // Inline assembly touches opaque hardware state; never CSE it.
        | LirInst::Asm { .. }
        | LirInst::Load { .. }
        | LirInst::Store { .. }
        | LirInst::Call { .. }
        | LirInst::CallIndirect { .. }
        | LirInst::MakeClosure { .. }
        | LirInst::Phi { .. }
        // No structural key: dynamic literals and dynamic operations are not
        // CSE'd.
        | LirInst::ConstDyn { .. }
        | LirInst::ConstFunc { .. }
        | LirInst::DynBox { .. }
        | LirInst::DynUnbox { .. }
        | LirInst::DynUnary { .. }
        | LirInst::DynBinary { .. }
        | LirInst::DynContainer { .. }
        // Slice operations mutate their backing storage and can trap.
        | LirInst::Slice { .. }
        // String operations can trap on bounds checks.
        | LirInst::Str { .. }
        // Map operations expose opaque runtime state; never CSE them.
        | LirInst::Map { .. }
        // Interface handles carry runtime state; never CSE them.
        | LirInst::Interface { .. }
        // Channel operations mutate runtime state and can trap.
        | LirInst::Chan { .. }
        // A spawn schedules another goroutine; it is never a pure computation.
        | LirInst::Spawn { .. }
        // A select mutates frame locals and channel state; never CSE it, and a
        // defer or exception operation is an observable runtime effect.
        | LirInst::Select { .. }
        | LirInst::DeferPush { .. }
        | LirInst::DeferRun
        | LirInst::MarkVariadic
        | LirInst::VaStart { .. }
        | LirInst::VaEnd { .. }
        | LirInst::VaCopy { .. }
        | LirInst::VaArg { .. }
        | LirInst::FrameAddr { .. }
        | LirInst::ReturnAddr { .. }
        | LirInst::Exception { .. } => return None,
    };
    if cfg::may_trap(inst) { None } else { Some(key) }
}
