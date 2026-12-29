//! CFG simplification: constant terminators, unreachable block pruning, and linear merging.

use std::collections::{BTreeMap, BTreeSet};

use crate::ssa::arena::{BlockId, ValueId};
use crate::ssa::inst::{Inst, Term};
use crate::ssa::module::{SsaFunction, SsaModuleData};
use crate::ssa::passes::{SsaPass, compact_function};
use crate::ssa::verify::SsaCfg;

/// Folds constant terminators, eliminates unreachable blocks, and merges linear chains.
#[derive(Debug, Clone, Copy, Default)]
pub struct SimplifyCfgPass;

impl SsaPass for SimplifyCfgPass {
    fn name(&self) -> &'static str {
        "simplify-cfg"
    }

    fn run_on_module(&self, data: &mut SsaModuleData) -> bool {
        let mut changed = false;
        for (_, func) in data.functions.iter_mut() {
            if !func.is_declaration && !func.blocks.is_empty() && func.entry.is_some() {
                changed |= simplify_function(func);
            }
        }
        changed
    }
}

fn simplify_function(func: &mut SsaFunction) -> bool {
    let mut changed = false;
    changed |= fold_const_terminators(func);
    changed |= prune_unreachable_blocks(func);
    changed |= merge_linear_blocks(func);
    changed
}

fn fold_const_terminators(func: &mut SsaFunction) -> bool {
    let mut consts: BTreeMap<ValueId, u128> = BTreeMap::new();
    for (_, block) in func.blocks.iter() {
        for node in &block.insts {
            if let Inst::ConstInt { value, .. } = node.inst {
                consts.insert(node.result, value);
            }
        }
    }

    let mut changed = false;
    for (_, block) in func.blocks.iter_mut() {
        let replacement = match &block.term {
            Term::CondBr {
                cond,
                then_bb,
                else_bb,
            } => {
                if then_bb == else_bb {
                    Some(Term::Br(*then_bb))
                } else {
                    consts
                        .get(cond)
                        .map(|&v| Term::Br(if v != 0 { *then_bb } else { *else_bb }))
                }
            }
            Term::Switch {
                scrutinee,
                default_bb,
                cases,
            } => consts.get(scrutinee).map(|&v| {
                let target = cases
                    .iter()
                    .find(|(case_val, _)| *case_val == v)
                    .map(|(_, bb)| *bb)
                    .unwrap_or(*default_bb);
                Term::Br(target)
            }),
            _ => None,
        };
        if let Some(new_term) = replacement {
            block.term = new_term;
            changed = true;
        }
    }
    changed
}

fn prune_unreachable_blocks(func: &mut SsaFunction) -> bool {
    let cfg = SsaCfg::build(func);
    let reachable: BTreeSet<BlockId> = cfg
        .reachable
        .iter()
        .enumerate()
        .filter_map(|(i, &r)| r.then_some(BlockId(i as u32)))
        .collect();

    let mut changed = false;
    for &bb in &reachable {
        let reach_preds: BTreeSet<BlockId> = cfg.predecessors[bb.0 as usize]
            .iter()
            .copied()
            .filter(|p| cfg.reachable[p.0 as usize])
            .collect();
        let block = func.blocks.get_mut(bb.0).expect("reachable block exists");
        for node in &mut block.insts {
            if let Inst::Phi { incoming } = &mut node.inst {
                let before = incoming.len();
                incoming.retain(|(pred, _)| reach_preds.contains(pred));
                if incoming.len() != before {
                    changed = true;
                }
            }
        }
    }

    if reachable.len() < func.blocks.len() {
        compact_function(func, Some(&reachable));
        changed = true;
    }
    changed
}

fn find_merge_candidate(func: &SsaFunction, cfg: &SsaCfg) -> Option<(BlockId, BlockId)> {
    for (raw_a, block_a) in func.blocks.iter() {
        let a = BlockId(raw_a);
        let Term::Br(b) = block_a.term else {
            continue;
        };
        if a == b || func.entry == Some(b) {
            continue;
        }
        let ai = a.0 as usize;
        let bi = b.0 as usize;
        if ai >= cfg.reachable.len()
            || bi >= cfg.reachable.len()
            || !cfg.reachable[ai]
            || !cfg.reachable[bi]
        {
            continue;
        }
        let reach_preds = &cfg.predecessors[bi];
        let mut has_a = false;
        let mut sole_a = true;
        for &pred in reach_preds {
            if !cfg.reachable.get(pred.0 as usize).copied().unwrap_or(false) {
                continue;
            }
            if pred == a {
                has_a = true;
            } else {
                sole_a = false;
                break;
            }
        }
        if !has_a || !sole_a {
            continue;
        }
        let block_b = func.blocks.get(b.0).expect("block b exists");
        if block_b
            .insts
            .iter()
            .any(|node| matches!(node.inst, Inst::Phi { .. }))
        {
            continue;
        }
        return Some((a, b));
    }
    None
}

fn merge_linear_blocks(func: &mut SsaFunction) -> bool {
    let mut changed = false;
    loop {
        let cfg = SsaCfg::build(func);
        let Some((a, b)) = find_merge_candidate(func, &cfg) else {
            break;
        };
        let b_block = func.blocks.get(b.0).expect("b exists").clone();
        let b_succs: BTreeSet<BlockId> = cfg.successors[b.0 as usize].iter().copied().collect();
        {
            let a_block = func.blocks.get_mut(a.0).expect("a exists");
            a_block.insts.extend(b_block.insts);
            a_block.term = b_block.term;
        }
        for succ in b_succs {
            if let Some(s_block) = func.blocks.get_mut(succ.0) {
                for node in &mut s_block.insts {
                    if let Inst::Phi { incoming } = &mut node.inst {
                        for (pred, _) in incoming.iter_mut() {
                            if *pred == b {
                                *pred = a;
                            }
                        }
                    }
                }
            }
        }
        let mut kept: BTreeSet<BlockId> =
            (0..func.blocks.len()).map(|i| BlockId(i as u32)).collect();
        kept.remove(&b);
        compact_function(func, Some(&kept));
        changed = true;
    }
    changed
}
