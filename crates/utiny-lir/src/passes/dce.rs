//! DCE, dead code elimination (ADR-018): removes instructions whose results
//! nobody reads and that cannot fault.

use std::collections::{BTreeMap, BTreeSet};

use utiny_core::diagnostic::DiagnosticResult;

use super::{LirPass, cfg};
use crate::{LirFunction, LirInst, LirTerminator, LirType, Reg};

/// A constant definition DCE can look through when it decides whether an
/// unused alloca's element count can make the allocation fault.
#[derive(Debug, Clone, Copy)]
enum ConstVal {
    Int { ty: LirType, bits: u64 },
    Bool(bool),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Dce;

impl Dce {
    pub fn new() -> Self {
        Self
    }

    /// Rewrites `f` in place; returns whether anything changed.
    pub fn run_on_function(f: &mut LirFunction) -> bool {
        let mut changed = false;
        // Removing an instruction removes its uses as well, so its operands
        // can become dead; sweep again until a round removes nothing.
        loop {
            if sweep(f) == 0 {
                return changed;
            }
            changed = true;
        }
    }
}

impl LirPass for Dce {
    fn name(&self) -> &'static str {
        "dce"
    }

    fn run(&mut self, module: &mut Vec<LirFunction>) -> DiagnosticResult<bool> {
        Ok(module
            .iter_mut()
            .map(Self::run_on_function)
            .fold(false, |a, b| a | b))
    }
}

/// One mark-and-sweep round; returns how many instructions were removed.
fn sweep(f: &mut LirFunction) -> usize {
    let live = mark_live(f);
    let mut removed = 0;
    for (bi, block) in f.blocks.iter_mut().enumerate() {
        let insts = std::mem::take(&mut block.insts);
        for (ii, inst) in insts.into_iter().enumerate() {
            if live.contains(&(bi, ii)) {
                block.insts.push(inst);
            } else {
                removed += 1;
            }
        }
    }
    removed
}

/// Marks every instruction reachable from the roots through uses. Roots:
/// stores, calls, loads, trap-capable instructions, allocas that stay live or
/// can fault, and terminator operands. An instruction is live when it is a
/// root or when something live reads its result; marking one adds everything
/// it reads, and phi inputs keep a phi alive like any other use.
fn mark_live(f: &LirFunction) -> BTreeSet<(usize, usize)> {
    let used = use_counts(f);
    let consts = const_defs(f);
    let mut marked = BTreeSet::new();
    // Registers that live code reads; terminator operands seed the fixpoint.
    let mut live: BTreeSet<Reg> = BTreeSet::new();
    for block in &f.blocks {
        match &block.terminator {
            LirTerminator::Branch { cond, .. } => {
                live.insert(*cond);
            }
            LirTerminator::Return(regs) => live.extend(regs.iter().copied()),
            _ => {}
        }
    }
    loop {
        let mut grew = false;
        for (bi, block) in f.blocks.iter().enumerate() {
            for (ii, inst) in block.insts.iter().enumerate() {
                let feeds_live = inst.def().is_some_and(|d| live.contains(&d));
                if (is_root(inst, &used, &consts) || feeds_live) && marked.insert((bi, ii)) {
                    grew = true;
                    live.extend(inst.uses());
                }
            }
        }
        if !grew {
            return marked;
        }
    }
}

fn is_root(inst: &LirInst, used: &BTreeMap<Reg, usize>, consts: &BTreeMap<Reg, ConstVal>) -> bool {
    match inst {
        // A store writes, a call may have side effects, a load can fault:
        // all three are observable whatever happens to their results.
        LirInst::Store { .. } | LirInst::Load { .. } | LirInst::Call { .. } => true,
        // An alloca stays when its slot is read; an unused one goes only when
        // its count is a provably positive constant, because a zero or
        // negative VLA length faults at runtime.
        LirInst::Alloca { dst, count, .. } => {
            used.get(dst).copied().unwrap_or(0) > 0 || !is_positive_const(*count, consts)
        }
        other => cfg::may_trap(other),
    }
}

fn is_positive_const(count: Reg, consts: &BTreeMap<Reg, ConstVal>) -> bool {
    match consts.get(&count) {
        Some(ConstVal::Bool(value)) => *value,
        Some(ConstVal::Int { ty, bits }) => int_bits_positive(*ty, *bits),
        None => false,
    }
}

/// Reads stored constant bits the way the VM reads the alloca count:
/// sign-extended for signed types, masked for unsigned ones.
fn int_bits_positive(ty: LirType, bits: u64) -> bool {
    let width = match ty {
        LirType::I8 | LirType::U8 => 8,
        LirType::I16 | LirType::U16 => 16,
        LirType::I32 | LirType::U32 => 32,
        LirType::I64 | LirType::U64 => 64,
        _ => return false,
    };
    if cfg::is_signed_int(ty) {
        let sext = if width == 64 {
            bits as i64
        } else {
            ((bits << (64 - width)) as i64) >> (64 - width)
        };
        sext > 0
    } else {
        let masked = if width == 64 {
            bits
        } else {
            bits & ((1u64 << width) - 1)
        };
        masked > 0
    }
}

fn use_counts(f: &LirFunction) -> BTreeMap<Reg, usize> {
    let mut counts: BTreeMap<Reg, usize> = BTreeMap::new();
    for block in &f.blocks {
        for inst in &block.insts {
            for r in inst.uses() {
                *counts.entry(r).or_default() += 1;
            }
        }
        match &block.terminator {
            LirTerminator::Branch { cond, .. } => {
                *counts.entry(*cond).or_default() += 1;
            }
            LirTerminator::Return(regs) => {
                for r in regs {
                    *counts.entry(*r).or_default() += 1;
                }
            }
            _ => {}
        }
    }
    counts
}

fn const_defs(f: &LirFunction) -> BTreeMap<Reg, ConstVal> {
    let mut defs: BTreeMap<Reg, ConstVal> = BTreeMap::new();
    for block in &f.blocks {
        for inst in &block.insts {
            match inst {
                LirInst::ConstInt { dst, ty, bits } => {
                    defs.insert(
                        *dst,
                        ConstVal::Int {
                            ty: *ty,
                            bits: *bits,
                        },
                    );
                }
                LirInst::ConstBool { dst, value } => {
                    defs.insert(*dst, ConstVal::Bool(*value));
                }
                _ => {}
            }
        }
    }
    defs
}
