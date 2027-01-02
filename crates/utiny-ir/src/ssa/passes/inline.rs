//! Small internal leaf function inlining pass for SSA IR v3.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use utiny_abi::TargetSpec;

use crate::ssa::arena::{BlockId, FuncId, TypeId, ValueId};
use crate::ssa::inst::{CallingConv, Inst, InstNode, Linkage, Term};
use crate::ssa::module::{InlineHint, SsaBlock, SsaFunction, SsaModuleData, ValueDef, ValueKind};
use crate::ssa::passes::{
    SsaPass, compact_function, ensure_cfg_cache_len, rewrite_single_use_in_function,
};
use crate::ssa::types::{SsaType, SsaTypeTable};
use crate::ssa::verify::SsaCfg;
use crate::ssa::visitor::{
    IrRewriter, IrVisitor, rewrite_inst, rewrite_term, walk_inst, walk_term,
};

const MAX_CALLEE_BLOCKS: usize = 4;
const MAX_CALLEE_INSTS: usize = 32;
const MAX_INLINES_PER_CALLER: usize = 16;
const MAX_CALLER_GROWTH_INSTS: usize = 256;
const MAX_HOISTED_ALLOCAS_PER_CALLSITE: usize = 8;
const MAX_HOISTED_ALLOCA_BYTES: u64 = 128;
const MAX_ESCAPING_ALLOCAS: usize = 1;
const MAX_ESCAPING_ALLOCA_BYTES: u64 = 32;

/// Inlines small internal leaf functions (including entry-block static `Alloca`s hoisted
/// into the caller's entry block) while rewriting DWARF locations to the call site so debug
/// subprograms never leak across function boundaries.
/// Budgets are tracked cumulatively per caller across all `PassManager` rounds and
/// cleared by [`SsaPass::reset_state`] at the start of each [`PassManager::run`].
/// Because per-run cumulative budget state is stored via interior mutability (`Mutex`),
/// a `PassManager` containing `InlinePass` is single-run-at-a-time and must not be
/// shared across concurrent `PassManager::run()` calls.
#[derive(Debug, Default)]
pub struct InlinePass {
    budgets: Mutex<BTreeMap<FuncId, (usize, usize)>>,
}

impl InlinePass {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SsaPass for InlinePass {
    fn name(&self) -> &'static str {
        "inline"
    }

    fn reset_state(&self) {
        self.budgets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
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
        let target = TargetSpec::from_triple(&data.target_triple);
        let mut callee_plans: Vec<PlanSlot> = Vec::with_capacity(data.functions.len());
        callee_plans.resize_with(data.functions.len(), || PlanSlot::Uncomputed);
        let mut caller_ids = Vec::new();
        for (raw, f) in data.functions.iter() {
            if !f.is_declaration && !f.blocks.is_empty() && f.entry.is_some() {
                caller_ids.push(FuncId(raw));
            }
        }
        let mut changed = false;
        for caller_id in caller_ids {
            changed |= inline_into_caller(
                caller_id,
                data,
                target.as_ref(),
                &mut callee_plans,
                cfg_cache,
                &self.budgets,
            );
        }
        changed
    }
}

enum PlanSlot {
    Uncomputed,
    Ineligible,
    Eligible(CalleePlan),
}

struct CalleePlan {
    reachable: Vec<BlockId>,
    inst_count: usize,
    calling_conv: CallingConv,
    ret_ty: TypeId,
    param_tys: Vec<TypeId>,
}

struct BlockRefCollector(BTreeSet<BlockId>);

impl IrVisitor for BlockRefCollector {
    fn visit_block_ref(&mut self, block: BlockId) {
        self.0.insert(block);
    }
}

struct InlineRewriter<'a> {
    value_map: &'a BTreeMap<ValueId, ValueId>,
    block_map: &'a BTreeMap<BlockId, BlockId>,
}

impl IrRewriter for InlineRewriter<'_> {
    fn rewrite_value(&mut self, val: ValueId) -> ValueId {
        self.value_map.get(&val).copied().unwrap_or(val)
    }

    fn rewrite_block_ref(&mut self, block: BlockId) -> BlockId {
        self.block_map.get(&block).copied().unwrap_or(block)
    }
}

struct CallSite {
    bb: BlockId,
    inst_idx: usize,
    callee_id: FuncId,
    callee_blocks: Vec<BlockId>,
    callee_inst_count: usize,
}

fn is_leaf_inst(inst: &Inst) -> bool {
    !matches!(
        inst,
        Inst::Call { .. }
            | Inst::CallIndirect { .. }
            | Inst::Alloca { .. }
            | Inst::InlineAsm(_)
            | Inst::VaArg { .. }
            | Inst::VaCtl { .. }
    )
}

fn is_allowed_callee_term(term: &Term) -> bool {
    matches!(
        term,
        Term::Ret(_) | Term::Br(_) | Term::CondBr { .. } | Term::Switch { .. } | Term::Unreachable
    )
}

fn insert_hoisted_allocas(caller: &mut SsaFunction, hoisted: Vec<InstNode>) {
    if hoisted.is_empty() {
        return;
    }
    let caller_entry = caller.entry.expect("caller entry exists");
    let entry_block = caller
        .blocks
        .get_mut(caller_entry.0)
        .expect("caller entry block exists");
    let insert_at = entry_block
        .insts
        .iter()
        .take_while(|n| matches!(n.inst, Inst::Alloca { count: None, .. }))
        .count();
    entry_block.insts.splice(insert_at..insert_at, hoisted);
}

struct UseCollector(Vec<ValueId>);

impl IrVisitor for UseCollector {
    fn visit_value(&mut self, val: ValueId) {
        self.0.push(val);
    }
}

fn is_scalar_type(types: &SsaTypeTable, ty: TypeId) -> bool {
    matches!(
        types.get(ty),
        Some(SsaType::Int { .. } | SsaType::Float(_) | SsaType::Ptr)
    )
}

/// Checks whether a static entry-block alloca is strictly `mem2reg`-promotable (scalar type,
/// accessed solely via non-volatile non-atomic loads/stores of matching type, never escaping).
fn is_promotable_scalar_alloca(
    callee: &SsaFunction,
    types: &SsaTypeTable,
    alloca_val: ValueId,
    alloca_ty: TypeId,
) -> bool {
    if !is_scalar_type(types, alloca_ty) {
        return false;
    }
    let mut uses = UseCollector(Vec::new());
    for (_, block) in callee.blocks.iter() {
        for node in &block.insts {
            match &node.inst {
                Inst::Load {
                    ptr,
                    ty: load_ty,
                    volatile,
                    atomic,
                    ..
                } if *ptr == alloca_val => {
                    if *volatile
                        || atomic.is_some()
                        || *load_ty != alloca_ty
                        || node.result_ty != alloca_ty
                    {
                        return false;
                    }
                }
                Inst::Store {
                    ptr,
                    val,
                    volatile,
                    atomic,
                    ..
                } if *ptr == alloca_val => {
                    if *volatile
                        || atomic.is_some()
                        || *val == alloca_val
                        || callee.values.get(val.0).map(|d| d.ty) != Some(alloca_ty)
                    {
                        return false;
                    }
                }
                other => {
                    uses.0.clear();
                    walk_inst(&mut uses, other);
                    if uses.0.contains(&alloca_val) {
                        return false;
                    }
                }
            }
        }
        uses.0.clear();
        walk_term(&mut uses, &block.term);
        if uses.0.contains(&alloca_val) {
            return false;
        }
    }
    true
}

fn compute_callee_plan(
    callee: &SsaFunction,
    types: &SsaTypeTable,
    target: Option<&TargetSpec>,
    cached_cfg: &mut Option<SsaCfg>,
) -> Option<CalleePlan> {
    if callee.linkage != Linkage::Internal
        || callee.is_declaration
        || callee.variadic
        || callee.section.is_some()
        || callee.is_noreturn
        || callee.inline_hint == InlineHint::NoInline
        || callee.params.iter().any(|p| p.byval_align.is_some())
        || callee.entry.is_none()
        || callee.blocks.is_empty()
    {
        return None;
    }

    let callee_entry = callee.entry?;
    let cfg = cached_cfg.get_or_insert_with(|| SsaCfg::build(callee));
    let reachable = &cfg.rpo;
    if reachable.is_empty() || reachable.len() > MAX_CALLEE_BLOCKS {
        return None;
    }

    let enforce_alloca_caps = callee.inline_hint != InlineHint::AlwaysInline;
    let mut inst_count = 0_usize;
    let mut ret_count = 0_usize;
    let mut hoisted_allocas = 0_usize;
    let mut total_alloca_bytes = 0_u64;
    let mut escaping_allocas = 0_usize;
    let mut escaping_bytes = 0_u64;
    for &rb in reachable {
        let block = callee.blocks.get(rb.0)?;
        if !is_allowed_callee_term(&block.term) {
            return None;
        }
        if matches!(block.term, Term::Ret(_)) {
            ret_count += 1;
        }
        inst_count += block.insts.len();
        if inst_count > MAX_CALLEE_INSTS {
            return None;
        }
        for n in &block.insts {
            if let Inst::Alloca { ty, count, .. } = n.inst {
                if rb != callee_entry || count.is_some() {
                    return None;
                }
                hoisted_allocas += 1;
                if hoisted_allocas > MAX_HOISTED_ALLOCAS_PER_CALLSITE {
                    return None;
                }
                if enforce_alloca_caps {
                    let sz = target.and_then(|t| types.size_of(t, ty))?;
                    total_alloca_bytes = total_alloca_bytes.checked_add(sz)?;
                    if total_alloca_bytes > MAX_HOISTED_ALLOCA_BYTES {
                        return None;
                    }
                    if !is_promotable_scalar_alloca(callee, types, n.result, ty) {
                        escaping_allocas += 1;
                        escaping_bytes = escaping_bytes.checked_add(sz)?;
                        if escaping_allocas > MAX_ESCAPING_ALLOCAS
                            || escaping_bytes > MAX_ESCAPING_ALLOCA_BYTES
                        {
                            return None;
                        }
                    }
                }
            } else if !is_leaf_inst(&n.inst) {
                return None;
            }
        }
    }
    if ret_count == 0 {
        return None;
    }
    Some(CalleePlan {
        reachable: reachable.clone(),
        inst_count,
        calling_conv: callee.calling_conv,
        ret_ty: callee.ret_ty,
        param_tys: callee.params.iter().map(|p| p.ty).collect(),
    })
}

fn callee_plan_matches_call(
    caller_id: FuncId,
    caller: &SsaFunction,
    call_node: &InstNode,
    callee_id: FuncId,
    args: &[ValueId],
    plan: &CalleePlan,
    growth_insts: usize,
) -> bool {
    if callee_id == caller_id
        || plan.calling_conv != caller.calling_conv
        || args.len() != plan.param_tys.len()
        || call_node.result_ty != plan.ret_ty
        || caller.entry.is_none()
        || growth_insts + plan.inst_count > MAX_CALLER_GROWTH_INSTS
    {
        return false;
    }
    args.iter()
        .zip(&plan.param_tys)
        .all(|(&arg, &param_ty)| caller.values.get(arg.0).map(|d| d.ty) == Some(param_ty))
}

fn get_or_compute_callee_plan<'a>(
    callee_id: FuncId,
    data: &SsaModuleData,
    target: Option<&TargetSpec>,
    callee_plans: &'a mut [PlanSlot],
    cfg_cache: &mut [Option<SsaCfg>],
) -> Option<&'a CalleePlan> {
    let idx = callee_id.0 as usize;
    if idx >= callee_plans.len() {
        return None;
    }
    if matches!(callee_plans[idx], PlanSlot::Uncomputed) {
        let computed = data.functions.get(callee_id.0).and_then(|callee| {
            compute_callee_plan(callee, &data.types, target, &mut cfg_cache[idx])
        });
        callee_plans[idx] = match computed {
            Some(plan) => PlanSlot::Eligible(plan),
            None => PlanSlot::Ineligible,
        };
    }
    match &callee_plans[idx] {
        PlanSlot::Eligible(plan) => Some(plan),
        PlanSlot::Uncomputed | PlanSlot::Ineligible => None,
    }
}

fn caller_has_eligible_call(
    caller_id: FuncId,
    data: &SsaModuleData,
    target: Option<&TargetSpec>,
    callee_plans: &mut [PlanSlot],
    cfg_cache: &mut [Option<SsaCfg>],
    growth_insts: usize,
) -> bool {
    let Some(caller) = data.functions.get(caller_id.0) else {
        return false;
    };
    for (_, block) in caller.blocks.iter() {
        for node in &block.insts {
            if let Inst::Call { callee, args } = &node.inst {
                if *callee == caller_id {
                    continue;
                }
                let Some(plan) =
                    get_or_compute_callee_plan(*callee, data, target, callee_plans, cfg_cache)
                else {
                    continue;
                };
                if callee_plan_matches_call(
                    caller_id,
                    caller,
                    node,
                    *callee,
                    args,
                    plan,
                    growth_insts,
                ) {
                    return true;
                }
            }
        }
    }
    false
}

fn find_next_call_site(
    caller_id: FuncId,
    data: &SsaModuleData,
    caller_cfg: &SsaCfg,
    target: Option<&TargetSpec>,
    callee_plans: &mut [PlanSlot],
    cfg_cache: &mut [Option<SsaCfg>],
    growth_insts: usize,
) -> Option<CallSite> {
    let caller = data.functions.get(caller_id.0)?;
    for &bb in &caller_cfg.rpo {
        let block = caller.blocks.get(bb.0)?;
        for (inst_idx, node) in block.insts.iter().enumerate() {
            if let Inst::Call { callee, args } = &node.inst {
                if *callee == caller_id {
                    continue;
                }
                let Some(plan) =
                    get_or_compute_callee_plan(*callee, data, target, callee_plans, cfg_cache)
                else {
                    continue;
                };
                if callee_plan_matches_call(
                    caller_id,
                    caller,
                    node,
                    *callee,
                    args,
                    plan,
                    growth_insts,
                ) {
                    return Some(CallSite {
                        bb,
                        inst_idx,
                        callee_id: *callee,
                        callee_blocks: plan.reachable.clone(),
                        callee_inst_count: plan.inst_count,
                    });
                }
            }
        }
    }
    None
}

fn inline_into_caller(
    caller_id: FuncId,
    data: &mut SsaModuleData,
    target: Option<&TargetSpec>,
    callee_plans: &mut [PlanSlot],
    cfg_cache: &mut [Option<SsaCfg>],
    budgets: &Mutex<BTreeMap<FuncId, (usize, usize)>>,
) -> bool {
    let (mut inlined, mut growth_insts) = budgets
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&caller_id)
        .copied()
        .unwrap_or((0, 0));
    if inlined >= MAX_INLINES_PER_CALLER {
        return false;
    }
    if !caller_has_eligible_call(
        caller_id,
        data,
        target,
        callee_plans,
        cfg_cache,
        growth_insts,
    ) {
        return false;
    }

    let mut changed_this_round = false;
    while inlined < MAX_INLINES_PER_CALLER {
        let site = {
            let Some(caller) = data.functions.get(caller_id.0) else {
                break;
            };
            let caller_cfg = cfg_cache[caller_id.0 as usize]
                .take()
                .unwrap_or_else(|| SsaCfg::build(caller));
            let found = find_next_call_site(
                caller_id,
                data,
                &caller_cfg,
                target,
                callee_plans,
                cfg_cache,
                growth_insts,
            );
            cfg_cache[caller_id.0 as usize] = Some(caller_cfg);
            found
        };
        let Some(site) = site else {
            break;
        };
        let callee_snapshot = data
            .functions
            .get(site.callee_id.0)
            .expect("callee exists")
            .clone();
        let caller = data.functions.get_mut(caller_id.0).expect("caller exists");
        if site.callee_blocks.len() == 1 {
            inline_single_block(caller, &callee_snapshot, &site);
        } else {
            inline_multi_block(caller, &callee_snapshot, &site);
            cfg_cache[caller_id.0 as usize] = None;
        }
        inlined += 1;
        growth_insts += site.callee_inst_count;
        changed_this_round = true;
    }

    if changed_this_round {
        budgets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(caller_id, (inlined, growth_insts));
        let caller = data.functions.get_mut(caller_id.0).expect("caller exists");
        compact_function(caller, None);
        // Invalidate the mutated caller's cached summary so later callers recompute lazily.
        callee_plans[caller_id.0 as usize] = PlanSlot::Uncomputed;
        true
    } else {
        false
    }
}

fn inline_single_block(caller: &mut SsaFunction, callee: &SsaFunction, site: &CallSite) {
    let caller_entry = caller.entry.expect("caller entry exists");
    let call_node = caller
        .blocks
        .get(site.bb.0)
        .expect("call block exists")
        .insts[site.inst_idx]
        .clone();
    let args = match &call_node.inst {
        Inst::Call { args, .. } => args,
        _ => unreachable!("site must refer to Inst::Call"),
    };
    let callee_bb = site.callee_blocks[0];
    let callee_block = callee.blocks.get(callee_bb.0).expect("callee entry exists");

    let mut value_map: BTreeMap<ValueId, ValueId> = BTreeMap::new();
    for (param, &arg) in callee.params.iter().zip(args) {
        value_map.insert(param.value, arg);
    }

    let empty_blocks: BTreeMap<BlockId, BlockId> = BTreeMap::new();
    let mut hoisted_allocas = Vec::new();
    let mut cloned_insts = Vec::with_capacity(callee_block.insts.len());
    for node in &callee_block.insts {
        let is_hoisted = matches!(node.inst, Inst::Alloca { count: None, .. });
        let owner_bb = if is_hoisted { caller_entry } else { site.bb };
        let fresh_v = ValueId(caller.values.alloc(ValueDef {
            ty: node.result_ty,
            kind: ValueKind::Inst {
                block: owner_bb,
                index: 0,
            },
        }));
        value_map.insert(node.result, fresh_v);
        let mut inst = node.inst.clone();
        let mut rewriter = InlineRewriter {
            value_map: &value_map,
            block_map: &empty_blocks,
        };
        rewrite_inst(&mut rewriter, &mut inst);
        let cloned = InstNode {
            inst,
            result: fresh_v,
            result_ty: node.result_ty,
            span: call_node.span.clone(),
            debug_loc: call_node.debug_loc.clone(),
        };
        if is_hoisted {
            hoisted_allocas.push(cloned);
        } else {
            cloned_insts.push(cloned);
        }
    }

    // Splice at `site.inst_idx` before hoisting into `caller_entry` so indices stay exact
    // even when `site.bb == caller_entry`.
    caller
        .blocks
        .get_mut(site.bb.0)
        .expect("call block exists")
        .insts
        .splice(site.inst_idx..=site.inst_idx, cloned_insts);
    insert_hoisted_allocas(caller, hoisted_allocas);

    if call_node.result_ty != SsaTypeTable::VOID {
        if let Term::Ret(Some(rv)) = callee_block.term {
            let mapped = value_map
                .get(&rv)
                .copied()
                .expect("callee return value must be mapped");
            rewrite_single_use_in_function(caller, call_node.result, mapped);
        }
    }
}

fn inline_multi_block(caller: &mut SsaFunction, callee: &SsaFunction, site: &CallSite) {
    let caller_entry = caller.entry.expect("caller entry exists");
    let callee_entry = callee.entry.expect("callee entry exists");
    let call_bb = site.bb;
    let (call_bb_name, call_node, after_insts, orig_term) = {
        let block = caller.blocks.get_mut(call_bb.0).expect("call block exists");
        let after = block.insts.split_off(site.inst_idx + 1);
        let node = block.insts.pop().expect("call node exists");
        let term = std::mem::replace(&mut block.term, Term::Unreachable);
        (block.name.clone(), node, after, term)
    };
    let args = match &call_node.inst {
        Inst::Call { args, .. } => args,
        _ => unreachable!("site must refer to Inst::Call"),
    };

    let cont_bb = BlockId(caller.blocks.alloc(SsaBlock {
        name: format!("{call_bb_name}_inline_cont"),
        insts: after_insts,
        term: orig_term,
    }));

    // Keep CallBrResult owner synchronized if the split terminator was CallBr.
    let mut succs = BlockRefCollector(BTreeSet::new());
    let term = &caller.blocks.get(cont_bb.0).expect("cont exists").term;
    walk_term(&mut succs, term);
    let moved_callbr_res = match term {
        Term::CallBr { result, .. } => Some(*result),
        _ => None,
    };
    if let Some(res) = moved_callbr_res {
        if let Some(vdef) = caller.values.get_mut(res.0) {
            vdef.kind = ValueKind::CallBrResult { block: cont_bb };
        }
    }

    // Rewrite Phi incoming block references from call_bb -> cont_bb in every original successor
    // (including call_bb itself when it has a self-loop edge).
    for succ in succs.0 {
        if let Some(succ_blk) = caller.blocks.get_mut(succ.0) {
            for node in &mut succ_blk.insts {
                if let Inst::Phi { incoming } = &mut node.inst {
                    for (pred, _) in incoming.iter_mut() {
                        if *pred == call_bb {
                            *pred = cont_bb;
                        }
                    }
                } else {
                    break;
                }
            }
        }
    }

    // Pre-allocate all cloned blocks and value IDs so back-edges/Phis resolve in one pass.
    let mut block_map: BTreeMap<BlockId, BlockId> = BTreeMap::new();
    for &rb in &site.callee_blocks {
        let name = callee
            .blocks
            .get(rb.0)
            .expect("callee block exists")
            .name
            .clone();
        let fresh_bb = BlockId(caller.blocks.alloc(SsaBlock {
            name: format!("{}_{}", callee.name, name),
            insts: Vec::new(),
            term: Term::Unreachable,
        }));
        block_map.insert(rb, fresh_bb);
    }

    let mut value_map: BTreeMap<ValueId, ValueId> = BTreeMap::new();
    for (param, &arg) in callee.params.iter().zip(args) {
        value_map.insert(param.value, arg);
    }
    for &rb in &site.callee_blocks {
        let new_bb = block_map[&rb];
        let cblk = callee.blocks.get(rb.0).expect("callee block exists");
        for node in &cblk.insts {
            let is_hoisted =
                rb == callee_entry && matches!(node.inst, Inst::Alloca { count: None, .. });
            let owner_bb = if is_hoisted { caller_entry } else { new_bb };
            let fresh_v = ValueId(caller.values.alloc(ValueDef {
                ty: node.result_ty,
                kind: ValueKind::Inst {
                    block: owner_bb,
                    index: 0,
                },
            }));
            value_map.insert(node.result, fresh_v);
        }
    }

    let mut hoisted_allocas = Vec::new();
    let mut ret_edges: Vec<(BlockId, ValueId)> = Vec::new();
    for &rb in &site.callee_blocks {
        let new_bb = block_map[&rb];
        let cblk = callee.blocks.get(rb.0).expect("callee block exists");
        let mut rewriter = InlineRewriter {
            value_map: &value_map,
            block_map: &block_map,
        };
        let mut cloned_insts = Vec::with_capacity(cblk.insts.len());
        for node in &cblk.insts {
            let is_hoisted =
                rb == callee_entry && matches!(node.inst, Inst::Alloca { count: None, .. });
            let mut inst = node.inst.clone();
            rewrite_inst(&mut rewriter, &mut inst);
            let cloned = InstNode {
                inst,
                result: value_map[&node.result],
                result_ty: node.result_ty,
                span: call_node.span.clone(),
                debug_loc: call_node.debug_loc.clone(),
            };
            if is_hoisted {
                hoisted_allocas.push(cloned);
            } else {
                cloned_insts.push(cloned);
            }
        }
        let new_term = match &cblk.term {
            Term::Ret(ret_opt) => {
                if let Some(rv) = ret_opt {
                    let mapped = value_map
                        .get(rv)
                        .copied()
                        .expect("callee return value must be mapped");
                    ret_edges.push((new_bb, mapped));
                }
                Term::Br(cont_bb)
            }
            other => {
                let mut t = other.clone();
                rewrite_term(&mut rewriter, &mut t);
                t
            }
        };
        let dest = caller
            .blocks
            .get_mut(new_bb.0)
            .expect("cloned block exists");
        dest.insts = cloned_insts;
        dest.term = new_term;
    }

    caller
        .blocks
        .get_mut(call_bb.0)
        .expect("call block exists")
        .term = Term::Br(block_map[&callee_entry]);
    insert_hoisted_allocas(caller, hoisted_allocas);

    if call_node.result_ty != SsaTypeTable::VOID {
        if ret_edges.len() == 1 {
            rewrite_single_use_in_function(caller, call_node.result, ret_edges[0].1);
        } else if ret_edges.len() >= 2 {
            caller
                .blocks
                .get_mut(cont_bb.0)
                .expect("cont block exists")
                .insts
                .insert(
                    0,
                    InstNode {
                        inst: Inst::Phi {
                            incoming: ret_edges,
                        },
                        result: call_node.result,
                        result_ty: call_node.result_ty,
                        span: call_node.span,
                        debug_loc: call_node.debug_loc,
                    },
                );
        }
    }
}
