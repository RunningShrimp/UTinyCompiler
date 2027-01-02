//! Alias-sound dominator-tree Store-to-Load Forwarding, Redundant Load Elimination,
//! `Memset(0)` zero forwarding, range-precise `Memcpy`/`Memset` kills, and
//! backward Dead Store Elimination (DSE) for SSA IR v3.

use std::collections::{BTreeMap, BTreeSet};

use utiny_abi::{TargetSpec, TypeLayout};

use crate::ssa::arena::{BlockId, GlobalId, SymbolRef, TypeId, ValueId};
use crate::ssa::inst::{GepIndex, Inst, Linkage, Term};
use crate::ssa::module::{SsaFunction, SsaModuleData, SymbolAlias, ValueKind};
use crate::ssa::passes::const_prop::{mask_u128, sext_u128};
use crate::ssa::passes::mem2reg::compute_dom_tree;
use crate::ssa::passes::{
    SsaPass, ValueMap, ValueSet, compact_function, ensure_cfg_cache_len, resolve_replacement_dense,
    rewrite_uses_dense,
};
use crate::ssa::types::{FloatKind, SsaType, SsaTypeTable};
use crate::ssa::verify::SsaCfg;
use crate::ssa::visitor::{IrVisitor, walk_inst, walk_term};

const MAX_PTR_TRACE_DEPTH: usize = 32;

/// Performs alias-sound dominator-tree Store-to-Load Forwarding (single-predecessor chains),
/// redundant Load elimination, `Memset(0)` zero forwarding, range-precise `Memcpy`/`Memset`
/// kills, and backward Dead Store Elimination (overwrite DSE plus dead stores/`Memcpy`/`Memset`
/// to non-escaping allocas before `Term::Ret` / `Term::Unreachable`).
#[derive(Debug, Clone, Copy, Default)]
pub struct MemOptPass;

impl SsaPass for MemOptPass {
    fn name(&self) -> &'static str {
        "mem-opt"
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
        let Some(target) = TargetSpec::from_triple(&data.target_triple) else {
            return false;
        };
        ensure_cfg_cache_len(cfg_cache, data.functions.len());
        let alias_map = build_global_alias_resolution(data);
        let types = &data.types;
        let abi_layouts = &data.abi_layouts;
        let mut scratch = MemOptScratch::default();
        let mut changed = false;
        for (raw_fid, func) in data.functions.iter_mut() {
            if !func.is_declaration && !func.blocks.is_empty() && func.entry.is_some() {
                let cfg = cfg_cache[raw_fid as usize].get_or_insert_with(|| SsaCfg::build(func));
                changed |= mem_opt_function(
                    types,
                    &target,
                    abi_layouts,
                    &alias_map,
                    cfg,
                    func,
                    &mut scratch,
                );
            }
        }
        changed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum BasePtr {
    Alloca(ValueId),
    Global(GlobalId),
    Param(u32),
    Unknown(ValueId),
}

#[derive(Debug, Clone, Copy)]
struct PtrLoc {
    base: BasePtr,
    offset: Option<i64>,
}

#[derive(Debug, Clone, Copy)]
struct KnownSlot {
    base: BasePtr,
    off: i64,
    size: u64,
    ty: TypeId,
    val: ValueId,
}

#[derive(Debug, Clone, Copy)]
struct ZeroRange {
    base: BasePtr,
    off: i64,
    size: u64,
}

#[derive(Debug, Clone, Copy)]
struct MemRange {
    base: BasePtr,
    off: i64,
    size: u64,
    ty: Option<TypeId>,
}

fn has_unwritten_padding_bits(types: &SsaTypeTable, ty: TypeId) -> bool {
    match types.get(ty) {
        Some(SsaType::Int { bits }) => !matches!(bits, 8 | 16 | 32 | 64 | 128),
        Some(SsaType::Float(FloatKind::F80)) => true,
        Some(SsaType::Float(FloatKind::F32 | FloatKind::F64) | SsaType::Ptr) => false,
        Some(
            SsaType::Struct { .. } | SsaType::Array { .. } | SsaType::Void | SsaType::Func { .. },
        )
        | None => true,
    }
}

fn build_global_alias_resolution(data: &SsaModuleData) -> BTreeMap<GlobalId, Option<GlobalId>> {
    let mut result = BTreeMap::new();
    if data.aliases.is_empty() {
        return result;
    }
    let mut alias_by_name: BTreeMap<&str, Option<&SymbolAlias>> = BTreeMap::new();
    let mut poisoned: BTreeSet<GlobalId> = BTreeSet::new();
    let mut poisoned_names: BTreeSet<&str> = BTreeSet::new();
    for alias in &data.aliases {
        alias_by_name
            .entry(alias.name.as_str())
            .and_modify(|slot| {
                *slot = None;
                poisoned_names.insert(alias.name.as_str());
            })
            .or_insert(Some(alias));
        let alias_weak = matches!(alias.linkage, Linkage::Weak | Linkage::ExternWeak);
        match alias.target {
            SymbolRef::Global(tgid) => {
                let target_weak = data
                    .globals
                    .get(tgid.0)
                    .is_none_or(|g| matches!(g.linkage, Linkage::Weak | Linkage::ExternWeak));
                if alias_weak || target_weak {
                    poisoned_names.insert(alias.name.as_str());
                    poisoned.insert(tgid);
                }
            }
            SymbolRef::Func(_) => {
                poisoned_names.insert(alias.name.as_str());
            }
        }
    }
    let mut gids_by_name: BTreeMap<&str, Vec<GlobalId>> = BTreeMap::new();
    for (raw_gid, gdata) in data.globals.iter() {
        let gid = GlobalId(raw_gid);
        gids_by_name
            .entry(gdata.name.as_str())
            .or_default()
            .push(gid);
        if poisoned_names.contains(gdata.name.as_str()) {
            poisoned.insert(gid);
        }
    }
    // Bidirectional poisoning closure across any alias chain (forward and backward).
    let mut changed = true;
    while changed {
        changed = false;
        for alias in &data.aliases {
            let SymbolRef::Global(tgid) = alias.target else {
                continue;
            };
            let alias_poisoned = gids_by_name
                .get(alias.name.as_str())
                .is_some_and(|gids| gids.iter().any(|g| poisoned.contains(g)));
            let target_poisoned = poisoned.contains(&tgid);
            if alias_poisoned && poisoned.insert(tgid) {
                changed = true;
            }
            if target_poisoned {
                if let Some(gids) = gids_by_name.get(alias.name.as_str()) {
                    for &g in gids {
                        if poisoned.insert(g) {
                            changed = true;
                        }
                    }
                }
            }
        }
    }
    for (raw_gid, _) in data.globals.iter() {
        let gid = GlobalId(raw_gid);
        if poisoned.contains(&gid) {
            result.insert(gid, None);
            continue;
        }
        let Some(gdata) = data.globals.get(gid.0) else {
            continue;
        };
        if !alias_by_name.contains_key(gdata.name.as_str()) {
            continue;
        }
        let mut cur = gid;
        let mut visited = BTreeSet::new();
        let resolved = loop {
            if poisoned.contains(&cur) {
                break None;
            }
            let Some(cg) = data.globals.get(cur.0) else {
                break None;
            };
            let Some(entry) = alias_by_name.get(cg.name.as_str()) else {
                break Some(cur);
            };
            let Some(alias) = *entry else {
                break None;
            };
            if !visited.insert(cur) {
                break None;
            }
            if matches!(alias.linkage, Linkage::Weak | Linkage::ExternWeak) {
                break None;
            }
            match alias.target {
                SymbolRef::Global(next) => {
                    if matches!(cg.linkage, Linkage::Weak | Linkage::ExternWeak) {
                        break None;
                    }
                    cur = next;
                }
                SymbolRef::Func(_) => break None,
            }
        };
        if resolved.is_none() {
            for v in visited {
                result.insert(v, None);
            }
        }
        result.insert(gid, resolved);
    }
    result
}

#[derive(Default)]
struct UseCollector(Vec<ValueId>);

impl IrVisitor for UseCollector {
    fn visit_value(&mut self, val: ValueId) {
        self.0.push(val);
    }
}

fn val_ty(func: &SsaFunction, val: ValueId) -> Option<TypeId> {
    func.values.get(val.0).map(|d| d.ty)
}

fn is_non_escaping_alloca(base: BasePtr, non_escaping: &ValueSet) -> bool {
    matches!(base, BasePtr::Alloca(a) if non_escaping.contains(a))
}

fn may_alias(
    a: (BasePtr, Option<i64>, u64),
    b: (BasePtr, Option<i64>, u64),
    non_escaping: &ValueSet,
) -> bool {
    match (a.0, b.0) {
        (BasePtr::Alloca(x), BasePtr::Alloca(y)) if x != y => false,
        (BasePtr::Alloca(_), BasePtr::Global(_)) | (BasePtr::Global(_), BasePtr::Alloca(_)) => {
            false
        }
        (BasePtr::Global(x), BasePtr::Global(y)) if x != y => false,
        (x, BasePtr::Param(_) | BasePtr::Unknown(_)) if is_non_escaping_alloca(x, non_escaping) => {
            false
        }
        (BasePtr::Param(_) | BasePtr::Unknown(_), y) if is_non_escaping_alloca(y, non_escaping) => {
            false
        }
        (x, y) if x == y => {
            if let (Some(oa), Some(ob)) = (a.1, b.1) {
                if a.2 > 0 && b.2 > 0 {
                    let a_end = i128::from(oa) + i128::from(a.2);
                    let b_end = i128::from(ob) + i128::from(b.2);
                    return !(a_end <= i128::from(ob) || b_end <= i128::from(oa));
                }
            }
            true
        }
        _ => true,
    }
}

fn signed_const_i128(
    val: ValueId,
    consts: &ValueMap<(TypeId, u128)>,
    types: &SsaTypeTable,
) -> Option<i128> {
    let &(ty, raw) = consts.get(val)?;
    let bits = types.int_bits(ty)?;
    Some(sext_u128(raw, bits))
}

fn eval_gep_offset(
    types: &SsaTypeTable,
    target: &TargetSpec,
    abi_layouts: &BTreeMap<TypeId, TypeLayout>,
    base_ty: TypeId,
    indices: &[GepIndex],
    consts: &ValueMap<(TypeId, u128)>,
) -> Option<i128> {
    let mut cur = base_ty;
    let mut total = 0_i128;
    for (i, idx) in indices.iter().enumerate() {
        match *idx {
            GepIndex::Elem(v) => {
                let count = signed_const_i128(v, consts, types)?;
                let elem_ty = if i == 0 {
                    cur
                } else {
                    match types.get(cur) {
                        Some(SsaType::Array { elem, .. }) => *elem,
                        _ => return None,
                    }
                };
                let elem_size = types.size_of(target, elem_ty)?;
                if let Some(layout) = abi_layouts.get(&elem_ty) {
                    if layout.size != elem_size {
                        return None;
                    }
                }
                let step = count.checked_mul(i128::from(elem_size))?;
                total = total.checked_add(step)?;
                cur = elem_ty;
            }
            GepIndex::Field(fi) => {
                let Some(SsaType::Struct { fields, .. }) = types.get(cur) else {
                    return None;
                };
                let fi_usize = fi as usize;
                let &field_ty = fields.get(fi_usize)?;
                let struct_size = types.size_of(target, cur)?;
                let field_off = types.field_offset(target, cur, fi_usize)?;
                if let Some(layout) = abi_layouts.get(&cur) {
                    if layout.size != struct_size
                        || layout.fields.get(fi_usize).map(|f| f.offset) != Some(field_off)
                    {
                        return None;
                    }
                }
                total = total.checked_add(i128::from(field_off))?;
                cur = field_ty;
            }
        }
    }
    Some(total)
}

fn trace_root_alloca(
    start: ValueId,
    allocas: &ValueSet,
    derived_from: &ValueMap<ValueId>,
    memo: &mut ValueMap<Option<(ValueId, usize)>>,
) -> Option<(ValueId, usize)> {
    let mut path = Vec::new();
    let mut visiting = BTreeSet::new();
    let mut cur = start;
    let mut base_res = None;
    loop {
        if let Some(&cached) = memo.get(cur) {
            base_res = cached;
            break;
        }
        if allocas.contains(cur) {
            base_res = Some((cur, 0));
            memo.insert(cur, base_res);
            break;
        }
        let Some(&parent) = derived_from.get(cur) else {
            memo.insert(cur, None);
            break;
        };
        if !visiting.insert(cur) {
            break;
        }
        path.push(cur);
        cur = parent;
    }
    let mut res = base_res;
    for node in path.into_iter().rev() {
        res = res.map(|(root, dist)| (root, dist.saturating_add(1)));
        memo.insert(node, res);
    }
    res
}

#[derive(Default)]
struct MemOptScratch {
    consts: ValueMap<(TypeId, u128)>,
    allocas: ValueSet,
    derived_from: ValueMap<ValueId>,
    root_memo: ValueMap<Option<(ValueId, usize)>>,
    root_map: ValueMap<ValueId>,
    escaping: ValueSet,
    non_escaping: ValueSet,
    ptr_memo: ValueMap<PtrLoc>,
    subst: ValueMap<ValueId>,
    dead_allocas_at_exit: ValueSet,
    uses: UseCollector,
    alloca_ids: Vec<ValueId>,
    derived_ids: Vec<ValueId>,
    killed: Vec<MemRange>,
    removed_loads: BTreeMap<u32, BTreeSet<usize>>,
    removed_stores: BTreeMap<u32, BTreeSet<usize>>,
    zero_folds: Vec<(u32, usize, Inst)>,
}

fn compute_non_escaping_allocas(func: &SsaFunction, scratch: &mut MemOptScratch) {
    scratch.allocas.clear();
    scratch.derived_from.clear();
    scratch.alloca_ids.clear();
    scratch.derived_ids.clear();
    scratch.non_escaping.clear();
    for (_, block) in func.blocks.iter() {
        for node in &block.insts {
            match node.inst {
                Inst::Alloca { count: None, .. } => {
                    if scratch.allocas.insert(node.result) {
                        scratch.alloca_ids.push(node.result);
                    }
                }
                Inst::Gep { base, .. } if node.result_ty == SsaTypeTable::PTR => {
                    if scratch.derived_from.insert(node.result, base).is_none() {
                        scratch.derived_ids.push(node.result);
                    }
                }
                Inst::BitCast { val, to }
                    if to == SsaTypeTable::PTR
                        && node.result_ty == SsaTypeTable::PTR
                        && scratch.derived_from.insert(node.result, val).is_none() =>
                {
                    scratch.derived_ids.push(node.result);
                }
                _ => {}
            }
        }
    }
    if scratch.allocas.is_empty() {
        return;
    }

    scratch.root_memo.clear();
    scratch.root_map.clear();
    scratch.escaping.clear();
    for v in scratch
        .alloca_ids
        .iter()
        .copied()
        .chain(scratch.derived_ids.iter().copied())
    {
        if let Some((root, dist)) = trace_root_alloca(
            v,
            &scratch.allocas,
            &scratch.derived_from,
            &mut scratch.root_memo,
        ) {
            if dist >= MAX_PTR_TRACE_DEPTH {
                scratch.escaping.insert(root);
            }
            scratch.root_map.insert(v, root);
        }
    }

    let root_map = &scratch.root_map;
    let escaping = &mut scratch.escaping;
    let uses = &mut scratch.uses;
    let mut mark_esc = |v: ValueId| {
        if let Some(&root) = root_map.get(v) {
            escaping.insert(root);
        }
    };
    for (_, block) in func.blocks.iter() {
        for node in &block.insts {
            match &node.inst {
                Inst::Gep { indices, .. } => {
                    for idx in indices {
                        if let GepIndex::Elem(v) = *idx {
                            mark_esc(v);
                        }
                    }
                }
                Inst::BitCast { val, to }
                    if *to == SsaTypeTable::PTR && node.result_ty == SsaTypeTable::PTR =>
                {
                    let _ = val;
                }
                Inst::Load { .. } => {}
                Inst::Store { val, .. } => mark_esc(*val),
                Inst::Memcpy { len, .. } => mark_esc(*len),
                Inst::Memset { val, len, .. } => {
                    mark_esc(*val);
                    mark_esc(*len);
                }
                other => {
                    uses.0.clear();
                    walk_inst(uses, other);
                    for &v in &uses.0 {
                        mark_esc(v);
                    }
                }
            }
        }
        uses.0.clear();
        walk_term(uses, &block.term);
        for &v in &uses.0 {
            mark_esc(v);
        }
    }

    for &a in &scratch.alloca_ids {
        if !scratch.escaping.contains(a) {
            scratch.non_escaping.insert(a);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_ptr_loc(
    val: ValueId,
    func: &SsaFunction,
    types: &SsaTypeTable,
    target: &TargetSpec,
    abi_layouts: &BTreeMap<TypeId, TypeLayout>,
    alias_map: &BTreeMap<GlobalId, Option<GlobalId>>,
    consts: &ValueMap<(TypeId, u128)>,
    memo: &mut ValueMap<PtrLoc>,
    depth: usize,
) -> (PtrLoc, bool) {
    if let Some(&cached) = memo.get(val) {
        return (cached, false);
    }
    let fallback = PtrLoc {
        base: BasePtr::Unknown(val),
        offset: Some(0),
    };
    if depth >= MAX_PTR_TRACE_DEPTH {
        return (
            PtrLoc {
                base: BasePtr::Unknown(val),
                offset: None,
            },
            true,
        );
    }
    let Some(def) = func.values.get(val.0) else {
        return (fallback, false);
    };
    let (loc, truncated) = match def.kind {
        ValueKind::Param { index } => (
            PtrLoc {
                base: BasePtr::Param(index),
                offset: Some(0),
            },
            false,
        ),
        ValueKind::Inst { block, index } => {
            let Some(inst) = func
                .blocks
                .get(block.0)
                .and_then(|b| b.insts.get(index as usize))
                .map(|n| &n.inst)
            else {
                return (fallback, false);
            };
            match inst {
                Inst::Alloca { count: None, .. } => (
                    PtrLoc {
                        base: BasePtr::Alloca(val),
                        offset: Some(0),
                    },
                    false,
                ),
                Inst::ConstAddr {
                    sym: SymbolRef::Global(gid),
                } => {
                    let base = match alias_map.get(gid) {
                        Some(Some(root)) => BasePtr::Global(*root),
                        Some(None) => BasePtr::Unknown(val),
                        None => BasePtr::Global(*gid),
                    };
                    (
                        PtrLoc {
                            base,
                            offset: Some(0),
                        },
                        false,
                    )
                }
                Inst::BitCast { val: inner, .. } => resolve_ptr_loc(
                    *inner,
                    func,
                    types,
                    target,
                    abi_layouts,
                    alias_map,
                    consts,
                    memo,
                    depth + 1,
                ),
                Inst::Gep {
                    base,
                    base_ty,
                    indices,
                } => {
                    let (base_loc, trunc) = resolve_ptr_loc(
                        *base,
                        func,
                        types,
                        target,
                        abi_layouts,
                        alias_map,
                        consts,
                        memo,
                        depth + 1,
                    );
                    let offset = if trunc {
                        None
                    } else {
                        let delta =
                            eval_gep_offset(types, target, abi_layouts, *base_ty, indices, consts);
                        match (base_loc.offset, delta) {
                            (Some(bo), Some(d)) => i128::from(bo)
                                .checked_add(d)
                                .and_then(|sum| i64::try_from(sum).ok()),
                            _ => None,
                        }
                    };
                    (
                        PtrLoc {
                            base: base_loc.base,
                            offset,
                        },
                        trunc,
                    )
                }
                _ => (fallback, false),
            }
        }
        ValueKind::CallBrResult { .. } => (fallback, false),
    };
    if !truncated {
        memo.insert(val, loc);
    }
    (loc, truncated)
}

fn const_len_u64(
    val: ValueId,
    consts: &ValueMap<(TypeId, u128)>,
    types: &SsaTypeTable,
) -> Option<u64> {
    let signed = signed_const_i128(val, consts, types)?;
    if signed < 0 {
        return None;
    }
    u64::try_from(signed).ok()
}

fn is_const_zero(val: ValueId, consts: &ValueMap<(TypeId, u128)>, types: &SsaTypeTable) -> bool {
    let Some(&(ty, raw)) = consts.get(val) else {
        return false;
    };
    let Some(bits) = types.int_bits(ty) else {
        return false;
    };
    (raw & mask_u128(bits)) == 0
}

fn zero_const_inst(types: &SsaTypeTable, ty: TypeId) -> Option<Inst> {
    match types.get(ty)? {
        SsaType::Int { bits } if *bits % 8 == 0 => Some(Inst::ConstInt { ty, value: 0 }),
        SsaType::Float(_) => Some(Inst::ConstFloat { ty, bits: 0 }),
        SsaType::Ptr => Some(Inst::ConstNull),
        _ => None,
    }
}

fn range_covers(k: &MemRange, off: i64, size: u64) -> bool {
    i128::from(k.off) <= i128::from(off)
        && i128::from(off) + i128::from(size) <= i128::from(k.off) + i128::from(k.size)
}

fn compute_single_dom_preds(cfg: &SsaCfg, block_count: usize) -> Vec<Option<BlockId>> {
    let mut single = vec![None; block_count];
    for &bb in &cfg.rpo {
        if bb == cfg.entry {
            continue;
        }
        let mut uniq: Option<BlockId> = None;
        let mut ok = true;
        for &p in &cfg.predecessors[bb.0 as usize] {
            if !cfg.reachable.get(p.0 as usize).copied().unwrap_or(false) {
                continue;
            }
            match uniq {
                None => uniq = Some(p),
                Some(prev) if prev == p => {}
                Some(_) => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            if let Some(p) = uniq {
                if cfg.idom[bb.0 as usize] == Some(p) {
                    single[bb.0 as usize] = Some(p);
                }
            }
        }
    }
    single
}

fn mem_opt_function(
    types: &SsaTypeTable,
    target: &TargetSpec,
    abi_layouts: &BTreeMap<TypeId, TypeLayout>,
    alias_map: &BTreeMap<GlobalId, Option<GlobalId>>,
    cfg: &SsaCfg,
    func: &mut SsaFunction,
    scratch: &mut MemOptScratch,
) -> bool {
    compute_non_escaping_allocas(func, scratch);
    let consts = &mut scratch.consts;
    let non_escaping = &scratch.non_escaping;
    let ptr_memo = &mut scratch.ptr_memo;
    let subst = &mut scratch.subst;
    let removed_loads = &mut scratch.removed_loads;
    let zero_folds = &mut scratch.zero_folds;
    let removed_stores = &mut scratch.removed_stores;
    let killed = &mut scratch.killed;
    let dead_allocas_at_exit = &mut scratch.dead_allocas_at_exit;
    consts.clear();
    ptr_memo.clear();
    subst.clear();
    removed_loads.clear();
    zero_folds.clear();
    removed_stores.clear();
    for (_, block) in func.blocks.iter() {
        for node in &block.insts {
            if let Inst::ConstInt { ty, value } = node.inst {
                consts.insert(node.result, (ty, value));
            }
        }
    }

    // Forward pass: dominator-tree DFS carrying state ONLY across single-predecessor
    // dominated edges (entry, multi-predecessor joins, and loop headers start fresh).
    let block_count = func.blocks.len();
    let dom_children = compute_dom_tree(cfg, block_count);
    let single_dom_pred = compute_single_dom_preds(cfg, block_count);

    let mut stack: Vec<(BlockId, Vec<KnownSlot>, Vec<ZeroRange>)> =
        vec![(cfg.entry, Vec::new(), Vec::new())];
    while let Some((bb, mut known, mut zeros)) = stack.pop() {
        let raw_bb = bb.0;
        let Some(block) = func.blocks.get(raw_bb) else {
            continue;
        };
        for (idx, node) in block.insts.iter().enumerate() {
            match &node.inst {
                Inst::Store {
                    ptr,
                    val,
                    volatile,
                    atomic,
                    ..
                } => {
                    let (loc, _) = resolve_ptr_loc(
                        *ptr,
                        func,
                        types,
                        target,
                        abi_layouts,
                        alias_map,
                        consts,
                        ptr_memo,
                        0,
                    );
                    let vty = val_ty(func, *val);
                    let size = vty.and_then(|t| types.size_of(target, t)).unwrap_or(0);
                    let store_loc = (loc.base, loc.offset, size);
                    if *volatile || atomic.is_some() {
                        known.retain(|e| {
                            is_non_escaping_alloca(e.base, non_escaping)
                                && !may_alias(
                                    (e.base, Some(e.off), e.size),
                                    store_loc,
                                    non_escaping,
                                )
                        });
                        zeros.retain(|z| {
                            is_non_escaping_alloca(z.base, non_escaping)
                                && !may_alias(
                                    (z.base, Some(z.off), z.size),
                                    store_loc,
                                    non_escaping,
                                )
                        });
                    } else {
                        known.retain(|e| {
                            !may_alias((e.base, Some(e.off), e.size), store_loc, non_escaping)
                        });
                        zeros.retain(|z| {
                            !may_alias((z.base, Some(z.off), z.size), store_loc, non_escaping)
                        });
                        if let (Some(off), Some(ty)) = (loc.offset, vty) {
                            if size > 0 {
                                known.push(KnownSlot {
                                    base: loc.base,
                                    off,
                                    size,
                                    ty,
                                    val: resolve_replacement_dense(*val, subst.as_slice()),
                                });
                            }
                        }
                    }
                }
                Inst::Load {
                    ptr,
                    ty,
                    volatile,
                    atomic,
                    ..
                } => {
                    let (loc, _) = resolve_ptr_loc(
                        *ptr,
                        func,
                        types,
                        target,
                        abi_layouts,
                        alias_map,
                        consts,
                        ptr_memo,
                        0,
                    );
                    let size = types.size_of(target, *ty).unwrap_or(0);
                    let load_loc = (loc.base, loc.offset, size);
                    if *volatile || atomic.is_some() {
                        known.retain(|e| {
                            is_non_escaping_alloca(e.base, non_escaping)
                                && !may_alias((e.base, Some(e.off), e.size), load_loc, non_escaping)
                        });
                        zeros.retain(|z| {
                            is_non_escaping_alloca(z.base, non_escaping)
                                && !may_alias((z.base, Some(z.off), z.size), load_loc, non_escaping)
                        });
                        continue;
                    }
                    if let Some(off) = loc.offset {
                        if size > 0 && *ty == node.result_ty {
                            if let Some(hit) = known.iter().find(|e| {
                                e.base == loc.base && e.off == off && e.size == size && e.ty == *ty
                            }) {
                                let replacement =
                                    resolve_replacement_dense(hit.val, subst.as_slice());
                                if replacement != node.result {
                                    subst.insert(node.result, replacement);
                                    removed_loads.entry(raw_bb).or_default().insert(idx);
                                }
                                continue;
                            }
                            if let Some(z_inst) = zero_const_inst(types, *ty) {
                                let covered = zeros.iter().any(|z| {
                                    z.base == loc.base
                                        && i128::from(z.off) <= i128::from(off)
                                        && i128::from(off) + i128::from(size)
                                            <= i128::from(z.off) + i128::from(z.size)
                                });
                                if covered {
                                    zero_folds.push((raw_bb, idx, z_inst));
                                    known.push(KnownSlot {
                                        base: loc.base,
                                        off,
                                        size,
                                        ty: *ty,
                                        val: node.result,
                                    });
                                    continue;
                                }
                            }
                            known.push(KnownSlot {
                                base: loc.base,
                                off,
                                size,
                                ty: *ty,
                                val: node.result,
                            });
                        }
                    }
                }
                Inst::Memcpy {
                    dst, len, volatile, ..
                } => {
                    let (dst_loc, _) = resolve_ptr_loc(
                        *dst,
                        func,
                        types,
                        target,
                        abi_layouts,
                        alias_map,
                        consts,
                        ptr_memo,
                        0,
                    );
                    let const_len = const_len_u64(*len, consts, types);
                    if !*volatile && const_len == Some(0) {
                        continue;
                    }
                    let dst_range = match (dst_loc.offset, const_len) {
                        (Some(off), Some(sz)) if sz > 0 => (dst_loc.base, Some(off), sz),
                        _ => (dst_loc.base, None, 0),
                    };
                    known.retain(|e| {
                        (!*volatile || is_non_escaping_alloca(e.base, non_escaping))
                            && !may_alias((e.base, Some(e.off), e.size), dst_range, non_escaping)
                    });
                    zeros.retain(|z| {
                        (!*volatile || is_non_escaping_alloca(z.base, non_escaping))
                            && !may_alias((z.base, Some(z.off), z.size), dst_range, non_escaping)
                    });
                }
                Inst::Memset {
                    dst,
                    val,
                    len,
                    volatile,
                } => {
                    let (dst_loc, _) = resolve_ptr_loc(
                        *dst,
                        func,
                        types,
                        target,
                        abi_layouts,
                        alias_map,
                        consts,
                        ptr_memo,
                        0,
                    );
                    let const_len = const_len_u64(*len, consts, types);
                    if !*volatile && const_len == Some(0) {
                        continue;
                    }
                    let dst_range = match (dst_loc.offset, const_len) {
                        (Some(off), Some(sz)) if sz > 0 => (dst_loc.base, Some(off), sz),
                        _ => (dst_loc.base, None, 0),
                    };
                    known.retain(|e| {
                        (!*volatile || is_non_escaping_alloca(e.base, non_escaping))
                            && !may_alias((e.base, Some(e.off), e.size), dst_range, non_escaping)
                    });
                    zeros.retain(|z| {
                        (!*volatile || is_non_escaping_alloca(z.base, non_escaping))
                            && !may_alias((z.base, Some(z.off), z.size), dst_range, non_escaping)
                    });
                    if !*volatile && is_const_zero(*val, consts, types) {
                        if let (Some(off), Some(sz)) = (dst_loc.offset, const_len) {
                            if sz > 0 {
                                zeros.push(ZeroRange {
                                    base: dst_loc.base,
                                    off,
                                    size: sz,
                                });
                            }
                        }
                    }
                }
                Inst::Call { .. }
                | Inst::CallIndirect { .. }
                | Inst::InlineAsm(_)
                | Inst::Fence { .. }
                | Inst::AtomicRmw { .. }
                | Inst::CmpXchg { .. }
                | Inst::VaCtl { .. }
                | Inst::VaArg { .. } => {
                    known.retain(|e| is_non_escaping_alloca(e.base, non_escaping));
                    zeros.retain(|z| is_non_escaping_alloca(z.base, non_escaping));
                }
                _ => {}
            }
        }
        if matches!(block.term, Term::CallBr { .. }) {
            known.retain(|e| is_non_escaping_alloca(e.base, non_escaping));
            zeros.retain(|z| is_non_escaping_alloca(z.base, non_escaping));
        }
        for &child in dom_children[raw_bb as usize].iter().rev() {
            if single_dom_pred[child.0 as usize] == Some(bb) {
                stack.push((child, known.clone(), zeros.clone()));
            } else {
                stack.push((child, Vec::new(), Vec::new()));
            }
        }
    }

    let mut changed = false;
    if !zero_folds.is_empty() {
        for (raw_bb, idx, z_inst) in zero_folds.drain(..) {
            if let Some(node) = func
                .blocks
                .get_mut(raw_bb)
                .and_then(|b| b.insts.get_mut(idx))
            {
                node.inst = z_inst;
                changed = true;
            }
        }
    }
    if !subst.is_empty() || !removed_loads.is_empty() {
        changed |= rewrite_uses_dense(func, subst);
        for (&raw_bb, dead) in removed_loads.iter() {
            if let Some(block) = func.blocks.get_mut(raw_bb) {
                let old_len = block.insts.len();
                let mut i = 0;
                block.insts.retain(|_| {
                    let keep = !dead.contains(&i);
                    i += 1;
                    keep
                });
                if block.insts.len() != old_len {
                    changed = true;
                }
            }
        }
    }

    // Forward pass did not compact yet, so ValueIds are still identical for the backward DSE pass.
    for (raw_bb, block) in func.blocks.iter() {
        killed.clear();
        if !non_escaping.is_empty() && matches!(block.term, Term::Ret(_) | Term::Unreachable) {
            dead_allocas_at_exit.copy_from(non_escaping);
        } else {
            dead_allocas_at_exit.clear();
        }
        for (idx, node) in block.insts.iter().enumerate().rev() {
            match &node.inst {
                Inst::Store {
                    ptr,
                    val,
                    volatile,
                    atomic,
                    ..
                } => {
                    let (loc, _) = resolve_ptr_loc(
                        *ptr,
                        func,
                        types,
                        target,
                        abi_layouts,
                        alias_map,
                        consts,
                        ptr_memo,
                        0,
                    );
                    let vty = val_ty(func, *val);
                    let size = vty.and_then(|t| types.size_of(target, t)).unwrap_or(0);
                    if !*volatile && atomic.is_none() {
                        let dead_by_exit = matches!(loc.base, BasePtr::Alloca(a) if dead_allocas_at_exit.contains(a));
                        let dead_by_overwrite = match loc.offset {
                            Some(off) if size > 0 => killed.iter().any(|k| {
                                k.base == loc.base
                                    && k.ty.is_none_or(|kt| {
                                        !has_unwritten_padding_bits(types, kt)
                                            || (vty == Some(kt)
                                                && !matches!(
                                                    types.get(kt),
                                                    Some(
                                                        SsaType::Struct { .. }
                                                            | SsaType::Array { .. }
                                                    )
                                                ))
                                    })
                                    && range_covers(k, off, size)
                            }),
                            _ => false,
                        };
                        if dead_by_exit || dead_by_overwrite {
                            removed_stores.entry(raw_bb).or_default().insert(idx);
                        } else if let (Some(off), Some(ty)) = (loc.offset, vty) {
                            if size > 0 {
                                killed.push(MemRange {
                                    base: loc.base,
                                    off,
                                    size,
                                    ty: Some(ty),
                                });
                            }
                        }
                    } else {
                        let store_loc = (loc.base, loc.offset, size);
                        killed.retain(|k| {
                            is_non_escaping_alloca(k.base, non_escaping)
                                && !may_alias(
                                    (k.base, Some(k.off), k.size),
                                    store_loc,
                                    non_escaping,
                                )
                        });
                        if let BasePtr::Alloca(a) = loc.base {
                            dead_allocas_at_exit.remove(a);
                        }
                    }
                }
                Inst::Load {
                    ptr,
                    ty,
                    volatile,
                    atomic,
                    ..
                } => {
                    let (loc, _) = resolve_ptr_loc(
                        *ptr,
                        func,
                        types,
                        target,
                        abi_layouts,
                        alias_map,
                        consts,
                        ptr_memo,
                        0,
                    );
                    let size = types.size_of(target, *ty).unwrap_or(0);
                    let load_loc = (loc.base, loc.offset, size);
                    if *volatile || atomic.is_some() {
                        killed.retain(|k| {
                            is_non_escaping_alloca(k.base, non_escaping)
                                && !may_alias((k.base, Some(k.off), k.size), load_loc, non_escaping)
                        });
                    } else {
                        killed.retain(|k| {
                            !may_alias((k.base, Some(k.off), k.size), load_loc, non_escaping)
                        });
                    }
                    if let BasePtr::Alloca(a) = loc.base {
                        dead_allocas_at_exit.remove(a);
                    }
                }
                Inst::Memcpy {
                    dst,
                    src,
                    len,
                    volatile,
                    ..
                } => {
                    let (dst_loc, _) = resolve_ptr_loc(
                        *dst,
                        func,
                        types,
                        target,
                        abi_layouts,
                        alias_map,
                        consts,
                        ptr_memo,
                        0,
                    );
                    let (src_loc, _) = resolve_ptr_loc(
                        *src,
                        func,
                        types,
                        target,
                        abi_layouts,
                        alias_map,
                        consts,
                        ptr_memo,
                        0,
                    );
                    let const_len = const_len_u64(*len, consts, types);
                    if !*volatile {
                        let dead_by_exit = matches!(dst_loc.base, BasePtr::Alloca(a) if dead_allocas_at_exit.contains(a));
                        let dead_by_overwrite = match (dst_loc.offset, const_len) {
                            (Some(off), Some(sz)) if sz > 0 => killed.iter().any(|k| {
                                k.base == dst_loc.base
                                    && k.ty.is_none_or(|kt| !has_unwritten_padding_bits(types, kt))
                                    && range_covers(k, off, sz)
                            }),
                            _ => false,
                        };
                        if dead_by_exit || dead_by_overwrite {
                            removed_stores.entry(raw_bb).or_default().insert(idx);
                            continue;
                        }
                        if const_len == Some(0) {
                            continue;
                        }
                        if let (Some(off), Some(sz)) = (dst_loc.offset, const_len) {
                            if sz > 0 {
                                killed.push(MemRange {
                                    base: dst_loc.base,
                                    off,
                                    size: sz,
                                    ty: None,
                                });
                            }
                        }
                        let src_range = match (src_loc.offset, const_len) {
                            (Some(off), Some(sz)) if sz > 0 => (src_loc.base, Some(off), sz),
                            _ => (src_loc.base, None, 0),
                        };
                        killed.retain(|k| {
                            !may_alias((k.base, Some(k.off), k.size), src_range, non_escaping)
                        });
                        if let BasePtr::Alloca(a) = src_loc.base {
                            dead_allocas_at_exit.remove(a);
                        }
                    } else {
                        let src_range = (src_loc.base, None, 0);
                        let dst_range = (dst_loc.base, None, 0);
                        killed.retain(|k| {
                            is_non_escaping_alloca(k.base, non_escaping)
                                && !may_alias(
                                    (k.base, Some(k.off), k.size),
                                    src_range,
                                    non_escaping,
                                )
                                && !may_alias(
                                    (k.base, Some(k.off), k.size),
                                    dst_range,
                                    non_escaping,
                                )
                        });
                        if let BasePtr::Alloca(a) = src_loc.base {
                            dead_allocas_at_exit.remove(a);
                        }
                        if let BasePtr::Alloca(a) = dst_loc.base {
                            dead_allocas_at_exit.remove(a);
                        }
                    }
                }
                Inst::Memset {
                    dst, len, volatile, ..
                } => {
                    let (dst_loc, _) = resolve_ptr_loc(
                        *dst,
                        func,
                        types,
                        target,
                        abi_layouts,
                        alias_map,
                        consts,
                        ptr_memo,
                        0,
                    );
                    let const_len = const_len_u64(*len, consts, types);
                    if !*volatile {
                        let dead_by_exit = matches!(dst_loc.base, BasePtr::Alloca(a) if dead_allocas_at_exit.contains(a));
                        let dead_by_overwrite = match (dst_loc.offset, const_len) {
                            (Some(off), Some(sz)) if sz > 0 => killed.iter().any(|k| {
                                k.base == dst_loc.base
                                    && k.ty.is_none_or(|kt| !has_unwritten_padding_bits(types, kt))
                                    && range_covers(k, off, sz)
                            }),
                            _ => false,
                        };
                        if dead_by_exit || dead_by_overwrite {
                            removed_stores.entry(raw_bb).or_default().insert(idx);
                        } else if let (Some(off), Some(sz)) = (dst_loc.offset, const_len) {
                            if sz > 0 {
                                killed.push(MemRange {
                                    base: dst_loc.base,
                                    off,
                                    size: sz,
                                    ty: None,
                                });
                            }
                        }
                    } else {
                        let dst_range = (dst_loc.base, None, 0);
                        killed.retain(|k| {
                            is_non_escaping_alloca(k.base, non_escaping)
                                && !may_alias(
                                    (k.base, Some(k.off), k.size),
                                    dst_range,
                                    non_escaping,
                                )
                        });
                        if let BasePtr::Alloca(a) = dst_loc.base {
                            dead_allocas_at_exit.remove(a);
                        }
                    }
                }
                Inst::Call { .. }
                | Inst::CallIndirect { .. }
                | Inst::InlineAsm(_)
                | Inst::Fence { .. }
                | Inst::AtomicRmw { .. }
                | Inst::CmpXchg { .. }
                | Inst::VaCtl { .. }
                | Inst::VaArg { .. } => {
                    killed.retain(|k| is_non_escaping_alloca(k.base, non_escaping));
                }
                _ => {}
            }
        }
    }

    if !removed_stores.is_empty() {
        for (&raw_bb, dead) in removed_stores.iter() {
            if let Some(block) = func.blocks.get_mut(raw_bb) {
                let old_len = block.insts.len();
                let mut i = 0;
                block.insts.retain(|_| {
                    let keep = !dead.contains(&i);
                    i += 1;
                    keep
                });
                if block.insts.len() != old_len {
                    changed = true;
                }
            }
        }
    }

    if changed {
        compact_function(func, None);
    }
    changed
}
