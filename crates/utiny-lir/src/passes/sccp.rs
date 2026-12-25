//! SCCP, sparse conditional constant propagation (ADR-018): folds code the
//! control flow proves constant and removes the branches that die with it.

mod eval;
mod numeric;
mod rewrite;

use std::collections::{BTreeMap, BTreeSet};

use utiny_core::diagnostic::DiagnosticResult;

use super::LirPass;
use super::cfg::{self, Cfg};
use crate::{LirFunction, LirInst, LirTerminator, LirType, Reg};

/// A lattice constant with its type; the shape mirrors the constant
/// instructions the rewrite can put in its place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Const {
    /// Integer and `Ptr` constants (a null pointer is a zero `ConstInt`).
    Int(LirType, u64),
    Bool(bool),
    Float(LirType, u64),
}

impl Const {
    /// The bit pattern if this constant has exactly the wanted type.
    pub(super) fn typed_bits(self, want: LirType) -> Option<u64> {
        match self {
            Const::Int(ty, bits) if ty == want => Some(bits),
            Const::Bool(value) if want == LirType::Bool => Some(u64::from(value)),
            Const::Float(ty, bits) if ty == want => Some(bits),
            _ => None,
        }
    }
}

/// Lattice value of one register: `Unknown` (top, not yet seen), a constant,
/// or `Over` (bottom, varies or cannot be folded).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Lat {
    Unknown,
    Const(Const),
    Over,
}

impl Lat {
    /// Lattice height; values may only rise, never descend.
    fn rank(self) -> u8 {
        match self {
            Lat::Unknown => 0,
            Lat::Const(_) => 1,
            Lat::Over => 2,
        }
    }
}

/// Registers, executable blocks and executable edges of one run.
struct Analysis {
    values: BTreeMap<Reg, Lat>,
    exec_blocks: BTreeSet<usize>,
    exec_edges: BTreeSet<(usize, usize)>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Sccp;

impl Sccp {
    pub fn new() -> Self {
        Self
    }

    /// Rewrites `f` in place; returns whether anything changed.
    pub fn run_on_function(f: &mut LirFunction) -> bool {
        let cfg = Cfg::build(f);
        let mut analysis = Analysis {
            values: BTreeMap::new(),
            exec_blocks: BTreeSet::from([f.entry]),
            exec_edges: BTreeSet::new(),
        };
        // An unpropagated lattice would fold too little, never too much, but
        // skipping the rewrite entirely keeps the no-change contract clean.
        if !analysis.propagate(f, &cfg) {
            return false;
        }
        rewrite::rewrite(f, &analysis)
    }
}

impl LirPass for Sccp {
    fn name(&self) -> &'static str {
        "sccp"
    }

    fn run(&mut self, module: &mut Vec<LirFunction>) -> DiagnosticResult<bool> {
        Ok(module
            .iter_mut()
            .map(Self::run_on_function)
            .fold(false, |a, b| a | b))
    }
}

impl Analysis {
    /// Reads a register; an unrecorded register is still `Unknown`.
    fn get(&self, reg: Reg) -> Lat {
        self.values.get(&reg).copied().unwrap_or(Lat::Unknown)
    }

    /// Raises `reg` to `value`; a descent is ignored, keeping the lattice
    /// monotone.
    fn set(&mut self, reg: Reg, value: Lat) -> bool {
        match self.values.get(&reg) {
            Some(old) if *old == value || old.rank() > value.rank() => false,
            _ => {
                self.values.insert(reg, value);
                true
            }
        }
    }

    /// Iterates every executable block until the lattice and the executability
    /// sets stop moving. Returns false if the round budget ran out.
    fn propagate(&mut self, f: &LirFunction, cfg: &Cfg) -> bool {
        // Each round applies at least one rise while any is pending; every
        // register rises at most twice (unknown -> constant -> overdefined)
        // and every block or edge flips at most once.
        let budget = round_budget(f);
        for _ in 0..budget {
            let mut changed = false;
            for &block in &cfg.rpo {
                if !self.exec_blocks.contains(&block) {
                    continue;
                }
                changed |= self.visit_block(f, block);
            }
            if !changed {
                return true;
            }
        }
        false
    }

    /// Recomputes one executable block: phis merge over executable incoming
    /// edges, instructions evaluate their operands, terminators open edges.
    fn visit_block(&mut self, f: &LirFunction, block: usize) -> bool {
        let Some(b) = cfg::block_of(f, block) else {
            return false;
        };
        let mut changed = false;
        for inst in &b.insts {
            let value = match inst {
                LirInst::Phi { incomings, .. } => self.phi_value(incomings, block),
                other => eval::inst_value(self, other),
            };
            if let Some(d) = inst.def() {
                changed |= self.set(d, value);
            }
        }
        changed |= self.visit_terminator(&b.terminator, block);
        changed
    }

    /// Meet of the incoming values over the executable incoming edges.
    fn phi_value(&mut self, incomings: &[(usize, Reg)], block: usize) -> Lat {
        let mut acc = Lat::Unknown;
        for (pred, reg) in incomings {
            if !self.exec_edges.contains(&(*pred, block)) {
                continue;
            }
            acc = meet(acc, self.get(*reg));
            if acc == Lat::Over {
                return acc;
            }
        }
        acc
    }

    /// Opens the edges a terminator takes given the condition's lattice value.
    fn visit_terminator(&mut self, t: &LirTerminator, block: usize) -> bool {
        match t {
            LirTerminator::Jump(target) => self.mark_edge(block, *target),
            LirTerminator::Branch {
                cond,
                if_true,
                if_false,
            } => {
                let mut changed = false;
                match self.get(*cond) {
                    Lat::Const(Const::Bool(true)) => changed |= self.mark_edge(block, *if_true),
                    Lat::Const(Const::Bool(false)) => changed |= self.mark_edge(block, *if_false),
                    // Unknown or overdefined: both edges stay possible.
                    _ => {
                        changed |= self.mark_edge(block, *if_true);
                        changed |= self.mark_edge(block, *if_false);
                    }
                }
                changed
            }
            LirTerminator::AsmGoto {
                targets,
                fallthrough,
                ..
            } => {
                let mut changed = false;
                for target in targets {
                    changed |= self.mark_edge(block, *target);
                }
                changed |= self.mark_edge(block, *fallthrough);
                changed
            }
            LirTerminator::Return(_) | LirTerminator::Trap { .. } | LirTerminator::Unreachable => {
                false
            }
        }
    }

    /// Marks an edge executable and its target block with it.
    fn mark_edge(&mut self, from: usize, to: usize) -> bool {
        if self.exec_edges.contains(&(from, to)) {
            return false;
        }
        self.exec_edges.insert((from, to));
        self.exec_blocks.insert(to);
        true
    }
}

/// Wegman-Zadeck meet: bottom absorbs, top waits, disagreeing constants fall.
fn meet(a: Lat, b: Lat) -> Lat {
    match (a, b) {
        (Lat::Unknown, x) | (x, Lat::Unknown) => x,
        (Lat::Over, _) | (_, Lat::Over) => Lat::Over,
        (c1, c2) if c1 == c2 => c1,
        _ => Lat::Over,
    }
}

/// One round propagates at least one pending rise: each register rises at most
/// twice (unknown -> constant -> overdefined) and each block or edge flips at
/// most once, so this budget reaches the fixpoint with room to spare.
fn round_budget(f: &LirFunction) -> usize {
    let mut defs = f.params.len();
    let mut edges = 0usize;
    for b in &f.blocks {
        edges += cfg::terminator_targets(&b.terminator).len();
        for inst in &b.insts {
            if inst.def().is_some() {
                defs += 1;
            }
        }
    }
    2 * defs + edges + f.blocks.len() + 1
}
