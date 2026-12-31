//! CFG simplification: constant terminators, unreachable block pruning, and linear merging.

use std::collections::{BTreeMap, BTreeSet};

use crate::ssa::arena::{BlockId, TypeId, ValueId};
use crate::ssa::inst::{Inst, Term};
use crate::ssa::module::{SsaFunction, SsaModuleData};
use crate::ssa::passes::const_prop::mask_u128;
use crate::ssa::passes::{SsaPass, compact_function, ensure_cfg_cache_len};
use crate::ssa::types::{SsaType, SsaTypeTable};
use crate::ssa::verify::SsaCfg;

/// Folds constant terminators, eliminates unreachable blocks, and merges linear chains.
#[derive(Debug, Clone, Copy, Default)]
pub struct SimplifyCfgPass;

impl SsaPass for SimplifyCfgPass {
    fn name(&self) -> &'static str {
        "simplify-cfg"
    }

    fn run_on_module(&self, data: &mut SsaModuleData) -> bool {
        let mut cfg_cache = vec![None; data.functions.len()];
        self.run_on_module_with_cfg(data, &mut cfg_cache)
    }

    fn run_on_module_with_cfg(
        &self,
        data: &mut SsaModuleData,
        cfg_cache: &mut Vec<Option<SsaCfg>>,
    ) -> bool {
        ensure_cfg_cache_len(cfg_cache, data.functions.len());
        let types = &data.types;
        let mut changed = false;
        for (raw_fid, func) in data.functions.iter_mut() {
            if !func.is_declaration && !func.blocks.is_empty() && func.entry.is_some() {
                changed |= simplify_function(func, types, &mut cfg_cache[raw_fid as usize]);
            }
        }
        changed
    }
}

fn simplify_function(
    func: &mut SsaFunction,
    types: &SsaTypeTable,
    cached_cfg: &mut Option<SsaCfg>,
) -> bool {
    let mut changed = false;
    if fold_const_terminators(func, types) {
        *cached_cfg = None;
        changed = true;
    }
    if prune_unreachable_blocks(func, cached_cfg) {
        *cached_cfg = None;
        changed = true;
    }
    if merge_linear_blocks(func, cached_cfg) {
        *cached_cfg = None;
        changed = true;
    }
    changed
}

fn int_bits(types: &SsaTypeTable, ty: TypeId) -> Option<u16> {
    match types.get(ty) {
        Some(SsaType::Int { bits }) => Some(*bits),
        _ => None,
    }
}

fn fold_const_terminators(func: &mut SsaFunction, types: &SsaTypeTable) -> bool {
    let mut consts: BTreeMap<ValueId, (u128, Option<u16>)> = BTreeMap::new();
    for (_, block) in func.blocks.iter() {
        for node in &block.insts {
            if let Inst::ConstInt { ty, value } = node.inst {
                let bits = int_bits(types, ty);
                let masked = bits.map_or(value, |b| value & mask_u128(b));
                consts.insert(node.result, (masked, bits));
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
                        .map(|&(v, _)| Term::Br(if v != 0 { *then_bb } else { *else_bb }))
                }
            }
            Term::Switch {
                scrutinee,
                default_bb,
                cases,
            } => consts.get(scrutinee).map(|&(v, bits)| {
                let target = cases
                    .iter()
                    .find(|(case_val, _)| {
                        let c_masked = bits.map_or(*case_val, |b| *case_val & mask_u128(b));
                        c_masked == v
                    })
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

fn prune_unreachable_blocks(func: &mut SsaFunction, cached_cfg: &mut Option<SsaCfg>) -> bool {
    let cfg = cached_cfg.get_or_insert_with(|| SsaCfg::build(func));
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

fn merge_linear_blocks(func: &mut SsaFunction, cached_cfg: &mut Option<SsaCfg>) -> bool {
    let cfg = cached_cfg.get_or_insert_with(|| SsaCfg::build(func));
    let count = func.blocks.len();
    if count == 0 {
        return false;
    }

    let mut sole_pred: Vec<Option<BlockId>> = vec![None; count];
    let mut multi_pred = vec![false; count];
    for (bi, preds) in cfg.predecessors.iter().enumerate() {
        if !cfg.reachable.get(bi).copied().unwrap_or(false) {
            continue;
        }
        for &pred in preds {
            if !cfg.reachable.get(pred.0 as usize).copied().unwrap_or(false) {
                continue;
            }
            match sole_pred[bi] {
                None => sole_pred[bi] = Some(pred),
                Some(prev) if prev == pred => {}
                Some(_) => {
                    multi_pred[bi] = true;
                    break;
                }
            }
        }
    }

    let mut has_phi = vec![false; count];
    let mut br_target: Vec<Option<BlockId>> = vec![None; count];
    for (raw, block) in func.blocks.iter() {
        let i = raw as usize;
        has_phi[i] = block
            .insts
            .iter()
            .any(|node| matches!(node.inst, Inst::Phi { .. }));
        if let Term::Br(target) = block.term {
            br_target[i] = Some(target);
        }
    }

    let entry = func.entry;
    let is_mergeable = |b: BlockId| -> bool {
        let bi = b.0 as usize;
        if bi >= count || entry == Some(b) || !cfg.reachable[bi] || has_phi[bi] || multi_pred[bi] {
            return false;
        }
        let Some(a) = sole_pred[bi] else {
            return false;
        };
        a != b && br_target[a.0 as usize] == Some(b)
    };

    let mut removed: BTreeSet<BlockId> = BTreeSet::new();
    let mut tail_to_head: BTreeMap<BlockId, BlockId> = BTreeMap::new();

    for raw_a in 0..count {
        let a = BlockId(raw_a as u32);
        if !cfg.reachable[raw_a] || is_mergeable(a) {
            continue;
        }
        let Some(mut cur) = br_target[raw_a] else {
            continue;
        };
        if !is_mergeable(cur) || removed.contains(&cur) {
            continue;
        }

        let mut merged_insts = Vec::new();
        let mut tail = cur;
        let mut final_term = Term::Unreachable;
        while is_mergeable(cur) && cur != a && removed.insert(cur) {
            let cur_blk = func.blocks.get_mut(cur.0).expect("mergeable block exists");
            merged_insts.extend(std::mem::take(&mut cur_blk.insts));
            final_term = std::mem::replace(&mut cur_blk.term, Term::Unreachable);
            tail = cur;
            match &final_term {
                Term::Br(next) => cur = *next,
                _ => break,
            }
        }

        let a_blk = func.blocks.get_mut(a.0).expect("chain head exists");
        a_blk.insts.extend(merged_insts);
        a_blk.term = final_term;
        tail_to_head.insert(tail, a);
    }

    if removed.is_empty() {
        return false;
    }

    for (raw_bb, block) in func.blocks.iter_mut() {
        if removed.contains(&BlockId(raw_bb)) {
            continue;
        }
        for node in &mut block.insts {
            let Inst::Phi { incoming } = &mut node.inst else {
                break;
            };
            for (pred, _) in incoming.iter_mut() {
                if let Some(&head) = tail_to_head.get(pred) {
                    *pred = head;
                }
            }
        }
    }

    let kept: BTreeSet<BlockId> = (0..count)
        .map(|i| BlockId(i as u32))
        .filter(|b| !removed.contains(b))
        .collect();
    compact_function(func, Some(&kept));
    true
}
