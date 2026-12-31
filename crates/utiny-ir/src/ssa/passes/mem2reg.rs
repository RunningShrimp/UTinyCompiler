//! Cytron et al. iterated dominance frontier memory-to-register (`mem2reg`) promotion.

use std::collections::{BTreeMap, BTreeSet};

use crate::ssa::arena::{BlockId, TypeId, ValueId};
use crate::ssa::inst::{Inst, InstNode};
use crate::ssa::module::{SsaFunction, SsaModuleData, ValueDef, ValueKind};
use crate::ssa::passes::{
    SsaPass, ValueMap, compact_function, ensure_cfg_cache_len, resolve_replacement_dense,
    rewrite_uses_dense,
};
use crate::ssa::types::{SsaType, SsaTypeTable};
use crate::ssa::verify::SsaCfg;
use crate::ssa::visitor::{IrVisitor, walk_inst, walk_term};

/// Promotes non-escaping entry-block scalar allocas into pure SSA registers and minimal `Phi`s.
#[derive(Debug, Clone, Copy, Default)]
pub struct Mem2RegPass;

impl SsaPass for Mem2RegPass {
    fn name(&self) -> &'static str {
        "mem2reg"
    }

    fn preserves_cfg(&self) -> bool {
        true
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
                changed |= promote_function(types, func, &mut cfg_cache[raw_fid as usize]);
            }
        }
        changed
    }
}

struct ScalarCandidate {
    alloca_val: ValueId,
    ty: TypeId,
    def_blocks: BTreeSet<BlockId>,
    has_access: bool,
    eligible: bool,
}

struct UseCollector(Vec<ValueId>);

impl IrVisitor for UseCollector {
    fn visit_value(&mut self, val: ValueId) {
        self.0.push(val);
    }
}

fn is_scalar(types: &SsaTypeTable, ty: TypeId) -> bool {
    matches!(
        types.get(ty),
        Some(SsaType::Int { .. } | SsaType::Float(_) | SsaType::Ptr)
    )
}

fn val_ty(func: &SsaFunction, val: ValueId) -> Option<TypeId> {
    func.values.get(val.0).map(|d| d.ty)
}

fn alloc_inst_val(func: &mut SsaFunction, ty: TypeId, block: BlockId) -> ValueId {
    ValueId(func.values.alloc(ValueDef {
        ty,
        kind: ValueKind::Inst { block, index: 0 },
    }))
}

fn typed_zero_inst(types: &SsaTypeTable, ty: TypeId) -> Option<Inst> {
    match types.get(ty)? {
        SsaType::Int { .. } => Some(Inst::ConstInt { ty, value: 0 }),
        SsaType::Float(_) => Some(Inst::ConstFloat { ty, bits: 0 }),
        SsaType::Ptr => Some(Inst::ConstNull),
        _ => None,
    }
}

fn compute_dominance_frontiers(cfg: &SsaCfg, block_count: usize) -> Vec<BTreeSet<BlockId>> {
    let mut df = vec![BTreeSet::new(); block_count];
    for &bb in &cfg.rpo {
        let reach_preds: BTreeSet<BlockId> = cfg.predecessors[bb.0 as usize]
            .iter()
            .copied()
            .filter(|p| cfg.reachable.get(p.0 as usize).copied().unwrap_or(false))
            .collect();
        if reach_preds.len() < 2 {
            continue;
        }
        let Some(stop) = cfg.idom[bb.0 as usize] else {
            continue;
        };
        for pred in reach_preds {
            let mut runner = pred;
            while runner != stop {
                df[runner.0 as usize].insert(bb);
                match cfg.idom[runner.0 as usize] {
                    Some(parent) if parent != runner => runner = parent,
                    _ => break,
                }
            }
        }
    }
    df
}

/// Builds sorted immediate-dominator children lists from Cooper-Harvey-Kennedy `SsaCfg::idom`.
pub(crate) fn compute_dom_tree(cfg: &SsaCfg, block_count: usize) -> Vec<Vec<BlockId>> {
    let mut dom_children: Vec<Vec<BlockId>> = vec![Vec::new(); block_count];
    for &bb in &cfg.rpo {
        if bb == cfg.entry {
            continue;
        }
        if let Some(parent) = cfg.idom[bb.0 as usize] {
            if parent != bb {
                dom_children[parent.0 as usize].push(bb);
            }
        }
    }
    for children in &mut dom_children {
        children.sort_unstable();
    }
    dom_children
}

fn promote_function(
    types: &SsaTypeTable,
    func: &mut SsaFunction,
    cached_cfg: &mut Option<SsaCfg>,
) -> bool {
    let Some(entry_bb) = func.entry else {
        return false;
    };
    let Some(entry_block) = func.blocks.get(entry_bb.0) else {
        return false;
    };

    let mut cands: Vec<ScalarCandidate> = Vec::new();
    let mut cand_map: BTreeMap<ValueId, usize> = BTreeMap::new();
    for node in &entry_block.insts {
        if let Inst::Alloca {
            ty, count: None, ..
        } = node.inst
        {
            if is_scalar(types, ty) {
                let ci = cands.len();
                cands.push(ScalarCandidate {
                    alloca_val: node.result,
                    ty,
                    def_blocks: BTreeSet::new(),
                    has_access: false,
                    eligible: true,
                });
                cand_map.insert(node.result, ci);
            }
        }
    }
    if cands.is_empty() {
        return false;
    }

    let cfg = cached_cfg.get_or_insert_with(|| SsaCfg::build(func));
    let block_count = func.blocks.len();
    let mut uses = UseCollector(Vec::new());

    for (raw_bb, block) in func.blocks.iter() {
        let bb = BlockId(raw_bb);
        let is_reachable = cfg.reachable.get(raw_bb as usize).copied().unwrap_or(false);
        for node in &block.insts {
            if !is_reachable {
                uses.0.clear();
                walk_inst(&mut uses, &node.inst);
                for &v in &uses.0 {
                    if let Some(&ci) = cand_map.get(&v) {
                        cands[ci].eligible = false;
                    }
                }
                continue;
            }
            match &node.inst {
                Inst::Load {
                    ptr,
                    ty: load_ty,
                    volatile,
                    atomic,
                    ..
                } if cand_map.contains_key(ptr) => {
                    let ci = cand_map[ptr];
                    if !*volatile
                        && atomic.is_none()
                        && *load_ty == cands[ci].ty
                        && node.result_ty == cands[ci].ty
                    {
                        cands[ci].has_access = true;
                    } else {
                        cands[ci].eligible = false;
                    }
                }
                Inst::Store {
                    ptr,
                    val,
                    volatile,
                    atomic,
                    ..
                } if cand_map.contains_key(ptr) => {
                    let ci = cand_map[ptr];
                    if !*volatile
                        && atomic.is_none()
                        && val != ptr
                        && val_ty(func, *val) == Some(cands[ci].ty)
                    {
                        cands[ci].has_access = true;
                        cands[ci].def_blocks.insert(bb);
                    } else {
                        cands[ci].eligible = false;
                    }
                    if let Some(&oci) = cand_map.get(val) {
                        cands[oci].eligible = false;
                    }
                }
                other => {
                    uses.0.clear();
                    walk_inst(&mut uses, other);
                    for &v in &uses.0 {
                        if let Some(&ci) = cand_map.get(&v) {
                            cands[ci].eligible = false;
                        }
                    }
                }
            }
        }
        uses.0.clear();
        walk_term(&mut uses, &block.term);
        for &v in &uses.0 {
            if let Some(&ci) = cand_map.get(&v) {
                cands[ci].eligible = false;
            }
        }
    }

    let mut active_map: BTreeMap<ValueId, usize> = BTreeMap::new();
    let mut active_indices: Vec<usize> = Vec::new();
    for (ci, cand) in cands.iter().enumerate() {
        if cand.eligible && cand.has_access {
            active_map.insert(cand.alloca_val, active_indices.len());
            active_indices.push(ci);
        }
    }
    if active_indices.is_empty() {
        return false;
    }

    let df = compute_dominance_frontiers(cfg, block_count);
    let dom_children = compute_dom_tree(cfg, block_count);

    // Insert minimal Phi nodes at iterated dominance frontiers (strictly excluding entry).
    let mut phi_owner: BTreeMap<ValueId, usize> = BTreeMap::new();
    let mut new_phis: BTreeMap<BlockId, Vec<InstNode>> = BTreeMap::new();
    for (ai, &ci) in active_indices.iter().enumerate() {
        let ty = cands[ci].ty;
        let mut has_phi = BTreeSet::new();
        let mut in_work = cands[ci].def_blocks.clone();
        let mut work: Vec<BlockId> = in_work.iter().copied().collect();
        while let Some(b) = work.pop() {
            for &y in &df[b.0 as usize] {
                if y == cfg.entry {
                    continue;
                }
                if has_phi.insert(y) {
                    let phi_val = alloc_inst_val(func, ty, y);
                    phi_owner.insert(phi_val, ai);
                    new_phis.entry(y).or_default().push(InstNode {
                        inst: Inst::Phi {
                            incoming: Vec::new(),
                        },
                        result: phi_val,
                        result_ty: ty,
                        span: None,
                        debug_loc: None,
                    });
                    if in_work.insert(y) {
                        work.push(y);
                    }
                }
            }
        }
    }
    for (bb, phis) in new_phis {
        if let Some(block) = func.blocks.get_mut(bb.0) {
            block.insts.splice(0..0, phis);
        }
    }

    // Emit one typed zero constant per distinct promoted scalar type at the start of entry.
    let mut zero_by_ty: BTreeMap<TypeId, ValueId> = BTreeMap::new();
    let mut zero_nodes: Vec<InstNode> = Vec::new();
    let mut stacks: Vec<Vec<ValueId>> = Vec::with_capacity(active_indices.len());
    for &ci in &active_indices {
        let ty = cands[ci].ty;
        let zv = *zero_by_ty.entry(ty).or_insert_with(|| {
            let v = alloc_inst_val(func, ty, entry_bb);
            let z_inst = typed_zero_inst(types, ty).expect("promoted alloca must be scalar");
            zero_nodes.push(InstNode {
                inst: z_inst,
                result: v,
                result_ty: ty,
                span: None,
                debug_loc: None,
            });
            v
        });
        stacks.push(vec![zv]);
    }
    if let Some(entry_blk) = func.blocks.get_mut(entry_bb.0) {
        let phi_end = entry_blk
            .insts
            .iter()
            .take_while(|n| matches!(n.inst, Inst::Phi { .. }))
            .count();
        entry_blk.insts.splice(phi_end..phi_end, zero_nodes);
    }

    // Deterministic iterative dominator-tree DFS renaming.
    let mut load_replacements: ValueMap<ValueId> = ValueMap::with_capacity(func.values.len());
    let mut dfs_stack: Vec<(BlockId, bool)> = vec![(cfg.entry, false)];
    let mut saved_depths: Vec<Vec<usize>> = Vec::new();

    while let Some((bb, exiting)) = dfs_stack.pop() {
        if exiting {
            let depths = saved_depths.pop().expect("balanced DFS depth stack");
            for (ai, depth) in depths.into_iter().enumerate() {
                stacks[ai].truncate(depth);
            }
            continue;
        }
        saved_depths.push(stacks.iter().map(Vec::len).collect());
        if let Some(block) = func.blocks.get(bb.0) {
            for node in &block.insts {
                match &node.inst {
                    Inst::Phi { .. } => {
                        if let Some(&ai) = phi_owner.get(&node.result) {
                            stacks[ai].push(node.result);
                        }
                    }
                    Inst::Load { ptr, .. } => {
                        if let Some(&ai) = active_map.get(ptr) {
                            let top = *stacks[ai].last().expect("stack seeded with zero");
                            load_replacements.insert(node.result, top);
                        }
                    }
                    Inst::Store { ptr, val, .. } => {
                        if let Some(&ai) = active_map.get(ptr) {
                            let resolved =
                                resolve_replacement_dense(*val, load_replacements.as_slice());
                            stacks[ai].push(resolved);
                        }
                    }
                    _ => {}
                }
            }
        }

        let unique_succs: BTreeSet<BlockId> = cfg.successors[bb.0 as usize]
            .iter()
            .copied()
            .filter(|s| cfg.reachable.get(s.0 as usize).copied().unwrap_or(false))
            .collect();
        for succ in unique_succs {
            if let Some(succ_blk) = func.blocks.get_mut(succ.0) {
                for node in &mut succ_blk.insts {
                    let Inst::Phi { incoming } = &mut node.inst else {
                        break;
                    };
                    if let Some(&ai) = phi_owner.get(&node.result) {
                        let top = *stacks[ai].last().expect("stack seeded with zero");
                        incoming.push((bb, top));
                    }
                }
            }
        }

        dfs_stack.push((bb, true));
        for &child in dom_children[bb.0 as usize].iter().rev() {
            dfs_stack.push((child, false));
        }
    }

    rewrite_uses_dense(func, &load_replacements);

    for (_, block) in func.blocks.iter_mut() {
        block.insts.retain(|node| match &node.inst {
            Inst::Alloca { .. } => !active_map.contains_key(&node.result),
            Inst::Load { ptr, .. } | Inst::Store { ptr, .. } => !active_map.contains_key(ptr),
            _ => true,
        });
    }

    compact_function(func, None);
    true
}
