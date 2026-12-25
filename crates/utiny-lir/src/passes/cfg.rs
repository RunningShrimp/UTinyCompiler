//! Control-flow-graph utilities shared by the middle-end passes: the graph
//! itself (reverse postorder, dominators, dominance frontiers) here, and the
//! function-level rewriting built on it in [`rewrite`]. Everything works on
//! reachable blocks only: a block the entry cannot reach has no meaning for
//! optimization and is dropped ([`remove_unreachable_blocks`]).

use std::collections::{BTreeMap, BTreeSet};

use crate::{LirBlock, LirFunction, LirTerminator};

mod fresh_fn;
mod rewrite;
pub use fresh_fn::{fresh_block_id, fresh_reg, value_types};
pub use rewrite::{
    count_instructions, is_int, is_signed_int, is_trap_only, may_trap, remove_unreachable_blocks,
    replace_uses, strip_safety_guards,
};

/// Block ids a terminator can jump to.
pub fn terminator_targets(t: &LirTerminator) -> Vec<usize> {
    match t {
        LirTerminator::Jump(target) => vec![*target],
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

/// Rewrites every block id a terminator can jump to.
pub fn map_terminator_targets(t: &mut LirTerminator, map: &mut dyn FnMut(usize) -> usize) {
    match t {
        LirTerminator::Jump(target) => *target = map(*target),
        LirTerminator::Branch {
            if_true, if_false, ..
        } => {
            *if_true = map(*if_true);
            *if_false = map(*if_false);
        }
        LirTerminator::AsmGoto {
            targets,
            fallthrough,
            ..
        } => {
            for target in targets {
                *target = map(*target);
            }
            *fallthrough = map(*fallthrough);
        }
        LirTerminator::Return(_) | LirTerminator::Trap { .. } | LirTerminator::Unreachable => {}
    }
}

/// A branch whose two arms go to the same block is a jump.
pub fn normalize_branch(t: &mut LirTerminator) -> bool {
    if let LirTerminator::Branch {
        if_true, if_false, ..
    } = t
    {
        if if_true == if_false {
            *t = LirTerminator::Jump(*if_true);
            return true;
        }
    }
    false
}

pub fn block_index(f: &LirFunction, id: usize) -> Option<usize> {
    f.blocks.iter().position(|b| b.id == id)
}

pub fn block_of(f: &LirFunction, id: usize) -> Option<&LirBlock> {
    f.blocks.iter().find(|b| b.id == id)
}

/// The control-flow graph over the reachable blocks of a function.
#[derive(Debug, Clone, Default)]
pub struct Cfg {
    pub entry: usize,
    /// Reachable block ids in reverse postorder.
    pub rpo: Vec<usize>,
    rpo_index: BTreeMap<usize, usize>,
    /// Reachable predecessors, deduplicated, in reverse postorder.
    pub preds: BTreeMap<usize, Vec<usize>>,
    /// Reachable successors, deduplicated.
    pub succs: BTreeMap<usize, Vec<usize>>,
    /// Immediate dominator; the entry dominates itself.
    pub idom: BTreeMap<usize, usize>,
    /// Dominator-tree children, in reverse postorder.
    pub children: BTreeMap<usize, Vec<usize>>,
    /// Dominance frontier.
    pub frontiers: BTreeMap<usize, BTreeSet<usize>>,
}

impl Cfg {
    pub fn build(f: &LirFunction) -> Self {
        let mut cfg = Self {
            entry: f.entry,
            ..Self::default()
        };
        cfg.rpo = reverse_postorder(f);
        for (i, &id) in cfg.rpo.iter().enumerate() {
            cfg.rpo_index.insert(id, i);
            cfg.preds.entry(id).or_default();
        }
        for &id in &cfg.rpo {
            let succs = dedup(terminator_targets(&block_of(f, id).unwrap().terminator));
            for &s in &succs {
                cfg.preds.entry(s).or_default().push(id);
            }
            cfg.succs.insert(id, succs);
        }
        cfg.idom = immediate_dominators(&cfg);
        for &id in &cfg.rpo {
            if id != cfg.entry {
                cfg.children.entry(cfg.idom[&id]).or_default().push(id);
            }
        }
        for &b in &cfg.rpo {
            let preds = &cfg.preds[&b];
            if preds.len() < 2 {
                continue;
            }
            for &p in preds {
                let mut runner = p;
                while runner != cfg.idom[&b] {
                    cfg.frontiers.entry(runner).or_default().insert(b);
                    runner = cfg.idom[&runner];
                }
            }
        }
        cfg
    }

    pub fn is_reachable(&self, id: usize) -> bool {
        self.succs.contains_key(&id)
    }

    pub fn position(&self, id: usize) -> usize {
        self.rpo_index[&id]
    }

    pub fn dominates(&self, a: usize, b: usize) -> bool {
        let mut runner = b;
        loop {
            if runner == a {
                return true;
            }
            if runner == self.entry {
                return false;
            }
            runner = self.idom[&runner];
        }
    }
}

fn reverse_postorder(f: &LirFunction) -> Vec<usize> {
    let mut order = Vec::new();
    let mut visited = BTreeSet::new();
    let mut stack = vec![(f.entry, false)];
    while let Some((id, expanded)) = stack.pop() {
        if expanded {
            order.push(id);
            continue;
        }
        if !visited.insert(id) {
            continue;
        }
        stack.push((id, true));
        let mut targets = terminator_targets(&block_of(f, id).unwrap().terminator);
        targets.reverse();
        for t in targets {
            if !visited.contains(&t) {
                stack.push((t, false));
            }
        }
    }
    order.reverse();
    order
}

fn dedup(mut ids: Vec<usize>) -> Vec<usize> {
    let mut seen = BTreeSet::new();
    ids.retain(|id| seen.insert(*id));
    ids
}

/// Cooper-Harvey-Kennedy immediate dominators over the reverse postorder.
fn immediate_dominators(cfg: &Cfg) -> BTreeMap<usize, usize> {
    let mut idom = BTreeMap::from([(cfg.entry, cfg.entry)]);
    let mut changed = true;
    while changed {
        changed = false;
        for &b in cfg.rpo.iter().skip(1) {
            let preds = &cfg.preds[&b];
            let mut known = preds.iter().filter(|p| idom.contains_key(p));
            let Some(first) = known.next().copied() else {
                continue;
            };
            let mut candidate = first;
            for &p in known {
                candidate = intersect(&idom, &cfg.rpo_index, p, candidate);
            }
            if idom.get(&b) != Some(&candidate) {
                idom.insert(b, candidate);
                changed = true;
            }
        }
    }
    idom
}

fn intersect(
    idom: &BTreeMap<usize, usize>,
    rpo_index: &BTreeMap<usize, usize>,
    mut a: usize,
    mut b: usize,
) -> usize {
    while a != b {
        while rpo_index[&a] > rpo_index[&b] {
            a = idom[&a];
        }
        while rpo_index[&b] > rpo_index[&a] {
            b = idom[&b];
        }
    }
    a
}
