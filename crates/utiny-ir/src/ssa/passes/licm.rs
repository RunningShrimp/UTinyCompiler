//! Natural-loop invariant code motion (LICM) pass for SSA IR v3.

use std::collections::{BTreeMap, BTreeSet};

use crate::ssa::arena::{BlockId, ValueId};
use crate::ssa::inst::{BinOp, FpCastOp, Inst, InstNode, Term};
use crate::ssa::module::{SsaBlock, SsaFunction, SsaModuleData, ValueKind};
use crate::ssa::passes::dce::is_side_effecting;
use crate::ssa::passes::{SsaPass, compact_function, ensure_cfg_cache_len};
use crate::ssa::verify::SsaCfg;
use crate::ssa::visitor::{IrRewriter, IrVisitor, rewrite_term, walk_inst};

/// Hoists pure, non-trapping loop-invariant instructions out of natural loops into
/// existing or lazily created single-entry preheaders.
#[derive(Debug, Clone, Copy, Default)]
pub struct LicmPass;

impl SsaPass for LicmPass {
    fn name(&self) -> &'static str {
        "licm"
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
        let mut changed = false;
        for (raw_fid, func) in data.functions.iter_mut() {
            if !func.is_declaration && !func.blocks.is_empty() && func.entry.is_some() {
                changed |= licm_function(func, &mut cfg_cache[raw_fid as usize]);
            }
        }
        changed
    }
}

struct UseCollector(Vec<ValueId>);

impl IrVisitor for UseCollector {
    fn visit_value(&mut self, val: ValueId) {
        self.0.push(val);
    }
}

struct BlockRedirectRewriter {
    from: BlockId,
    to: BlockId,
}

impl IrRewriter for BlockRedirectRewriter {
    fn rewrite_block_ref(&mut self, block: BlockId) -> BlockId {
        if block == self.from { self.to } else { block }
    }
}

fn is_hoistable(inst: &Inst) -> bool {
    !is_side_effecting(inst)
        && !matches!(
            inst,
            Inst::Phi { .. }
                | Inst::Alloca { .. }
                | Inst::FpCast {
                    op: FpCastOp::FpToSI | FpCastOp::FpToUI,
                    ..
                }
                | Inst::BinOp {
                    op: BinOp::FDiv | BinOp::FRem,
                    ..
                }
        )
}

fn collect_natural_loops(cfg: &SsaCfg) -> Vec<(BlockId, BTreeSet<BlockId>)> {
    let mut backedges_by_header: BTreeMap<BlockId, Vec<BlockId>> = BTreeMap::new();
    for &latch in &cfg.rpo {
        for &succ in &cfg.successors[latch.0 as usize] {
            let succ_reachable = cfg.reachable.get(succ.0 as usize).copied().unwrap_or(false);
            if succ_reachable && cfg.dominates(succ, latch) {
                backedges_by_header.entry(succ).or_default().push(latch);
            }
        }
    }

    let mut loops = Vec::with_capacity(backedges_by_header.len());
    for (header, latches) in backedges_by_header {
        let mut loop_blocks = BTreeSet::new();
        loop_blocks.insert(header);
        let mut stack = Vec::new();
        for latch in latches {
            if loop_blocks.insert(latch) {
                stack.push(latch);
            }
        }
        while let Some(bb) = stack.pop() {
            for &pred in &cfg.predecessors[bb.0 as usize] {
                if cfg.reachable.get(pred.0 as usize).copied().unwrap_or(false)
                    && loop_blocks.insert(pred)
                {
                    stack.push(pred);
                }
            }
        }
        loops.push((header, loop_blocks));
    }
    loops.sort_by_key(|(header, blocks)| (blocks.len(), header.0));
    loops
}

fn licm_function(func: &mut SsaFunction, cached_cfg: &mut Option<SsaCfg>) -> bool {
    let mut any_changed = false;
    let max_iters = func.blocks.len().saturating_mul(2).saturating_add(16);
    let mut cfg_opt = cached_cfg.take();

    for _ in 0..max_iters {
        let cfg = cfg_opt.get_or_insert_with(|| SsaCfg::build(func));
        let loops = collect_natural_loops(cfg);
        if loops.is_empty() {
            break;
        }
        let mut iter_changed = false;
        let mut created_preheader = false;

        for (header, loop_blocks) in loops {
            if header == cfg.entry {
                continue;
            }
            let outside_preds: BTreeSet<BlockId> = cfg.predecessors[header.0 as usize]
                .iter()
                .copied()
                .filter(|p| {
                    cfg.reachable.get(p.0 as usize).copied().unwrap_or(false)
                        && !loop_blocks.contains(p)
                })
                .collect();
            if outside_preds.len() != 1 {
                continue;
            }
            let pred = *outside_preds.iter().next().expect("single outside pred");
            let pred_term = &func.blocks.get(pred.0).expect("pred exists").term;
            let reuse_pred = matches!(pred_term, Term::Br(target) if *target == header);
            if !reuse_pred && matches!(pred_term, Term::CallBr { .. }) {
                continue;
            }

            let ordered_blocks: Vec<BlockId> = cfg
                .rpo
                .iter()
                .copied()
                .filter(|b| loop_blocks.contains(b))
                .collect();
            let mut hoisted_vals: BTreeSet<ValueId> = BTreeSet::new();
            let mut hoisted_locs: BTreeSet<(BlockId, usize)> = BTreeSet::new();
            let mut hoisted_order: Vec<(BlockId, usize)> = Vec::new();
            let mut uses = UseCollector(Vec::new());

            loop {
                let mut found_new = false;
                for &bb in &ordered_blocks {
                    let Some(block) = func.blocks.get(bb.0) else {
                        continue;
                    };
                    for (idx, node) in block.insts.iter().enumerate() {
                        if hoisted_locs.contains(&(bb, idx)) || !is_hoistable(&node.inst) {
                            continue;
                        }
                        uses.0.clear();
                        walk_inst(&mut uses, &node.inst);
                        let all_invariant =
                            uses.0.iter().all(|&val| match func.values.get(val.0) {
                                Some(vdef) => match vdef.kind {
                                    ValueKind::Param { .. } => true,
                                    ValueKind::Inst { block: def_bb, .. } => {
                                        !loop_blocks.contains(&def_bb)
                                            || hoisted_vals.contains(&val)
                                    }
                                    ValueKind::CallBrResult { .. } => false,
                                },
                                None => false,
                            });
                        if all_invariant {
                            hoisted_vals.insert(node.result);
                            hoisted_locs.insert((bb, idx));
                            hoisted_order.push((bb, idx));
                            found_new = true;
                        }
                    }
                }
                if !found_new {
                    break;
                }
            }

            if hoisted_order.is_empty() {
                continue;
            }

            let preheader = if reuse_pred {
                pred
            } else {
                let hdr_name = func
                    .blocks
                    .get(header.0)
                    .expect("header exists")
                    .name
                    .clone();
                let ph_bb = BlockId(func.blocks.alloc(SsaBlock {
                    name: format!("{hdr_name}_preheader"),
                    insts: Vec::new(),
                    term: Term::Br(header),
                }));
                let mut redirect = BlockRedirectRewriter {
                    from: header,
                    to: ph_bb,
                };
                rewrite_term(
                    &mut redirect,
                    &mut func.blocks.get_mut(pred.0).expect("pred exists").term,
                );
                for node in &mut func.blocks.get_mut(header.0).expect("header exists").insts {
                    if let Inst::Phi { incoming } = &mut node.inst {
                        for (in_bb, _) in incoming.iter_mut() {
                            if *in_bb == pred {
                                *in_bb = ph_bb;
                            }
                        }
                    } else {
                        break;
                    }
                }
                created_preheader = true;
                ph_bb
            };

            let mut moved_nodes: Vec<InstNode> = Vec::with_capacity(hoisted_order.len());
            for &(bb, idx) in &hoisted_order {
                moved_nodes
                    .push(func.blocks.get(bb.0).expect("src block exists").insts[idx].clone());
            }

            let mut affected_blocks: BTreeSet<BlockId> = BTreeSet::new();
            for &(bb, _) in &hoisted_order {
                affected_blocks.insert(bb);
            }
            for bb in affected_blocks {
                let block = func.blocks.get_mut(bb.0).expect("src block exists");
                let mut idx = 0_usize;
                block.insts.retain(|_| {
                    let keep = !hoisted_locs.contains(&(bb, idx));
                    idx += 1;
                    keep
                });
                for (new_idx, node) in block.insts.iter().enumerate() {
                    if let Some(vdef) = func.values.get_mut(node.result.0) {
                        vdef.kind = ValueKind::Inst {
                            block: bb,
                            index: new_idx as u32,
                        };
                    }
                }
            }

            let ph_block = func.blocks.get_mut(preheader.0).expect("preheader exists");
            for node in moved_nodes {
                let new_idx = ph_block.insts.len() as u32;
                let res = node.result;
                ph_block.insts.push(node);
                if let Some(vdef) = func.values.get_mut(res.0) {
                    vdef.kind = ValueKind::Inst {
                        block: preheader,
                        index: new_idx,
                    };
                }
            }

            iter_changed = true;
            any_changed = true;
            if created_preheader {
                break;
            }
        }

        if created_preheader {
            cfg_opt = None;
        }
        if !iter_changed {
            break;
        }
    }

    if any_changed {
        compact_function(func, None);
    }
    *cached_cfg = cfg_opt;
    any_changed
}
