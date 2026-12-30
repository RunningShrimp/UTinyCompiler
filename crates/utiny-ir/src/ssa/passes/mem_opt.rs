//! Conservative intra-block Store-to-Load Forwarding, Redundant Load Elimination,
//! and Dead Store Elimination (DSE) for SSA IR v3.

use std::collections::{BTreeMap, BTreeSet};

use utiny_abi::{TargetSpec, TypeLayout};

use crate::ssa::arena::{GlobalId, SymbolRef, TypeId, ValueId};
use crate::ssa::inst::{GepIndex, Inst, Term};
use crate::ssa::module::{SsaFunction, SsaModuleData, ValueKind};
use crate::ssa::passes::const_prop::sext_u128;
use crate::ssa::passes::{
    SsaPass, compact_function, resolve_replacement, rewrite_uses_in_function,
};
use crate::ssa::types::{SsaType, SsaTypeTable};
use crate::ssa::visitor::{IrVisitor, walk_inst, walk_term};

const MAX_PTR_TRACE_DEPTH: usize = 32;

/// Performs alias-sound, intra-block Store-to-Load Forwarding, redundant Load elimination,
/// and Dead Store Elimination (overwrite DSE plus dead stores to non-escaping allocas
/// before `Term::Ret` / `Term::Unreachable`).
#[derive(Debug, Clone, Copy, Default)]
pub struct MemOptPass;

impl SsaPass for MemOptPass {
    fn name(&self) -> &'static str {
        "mem-opt"
    }

    fn run_on_module(&self, data: &mut SsaModuleData) -> bool {
        let Some(target) = TargetSpec::from_triple(&data.target_triple) else {
            return false;
        };
        let types = &data.types;
        let abi_layouts = &data.abi_layouts;
        let mut changed = false;
        for (_, func) in data.functions.iter_mut() {
            if !func.is_declaration && !func.blocks.is_empty() && func.entry.is_some() {
                changed |= mem_opt_function(types, &target, abi_layouts, func);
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
struct MemRange {
    base: BasePtr,
    off: i64,
    size: u64,
}

struct UseCollector(Vec<ValueId>);

impl IrVisitor for UseCollector {
    fn visit_value(&mut self, val: ValueId) {
        self.0.push(val);
    }
}

fn val_ty(func: &SsaFunction, val: ValueId) -> Option<TypeId> {
    func.values.get(val.0).map(|d| d.ty)
}

fn is_non_escaping_alloca(base: BasePtr, non_escaping: &BTreeSet<ValueId>) -> bool {
    matches!(base, BasePtr::Alloca(a) if non_escaping.contains(&a))
}

fn may_alias(
    a: (BasePtr, Option<i64>, u64),
    b: (BasePtr, Option<i64>, u64),
    non_escaping: &BTreeSet<ValueId>,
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
    consts: &BTreeMap<ValueId, (TypeId, u128)>,
    types: &SsaTypeTable,
) -> Option<i128> {
    let &(ty, raw) = consts.get(&val)?;
    let bits = types.int_bits(ty)?;
    Some(sext_u128(raw, bits))
}

fn eval_gep_offset(
    types: &SsaTypeTable,
    target: &TargetSpec,
    abi_layouts: &BTreeMap<TypeId, TypeLayout>,
    base_ty: TypeId,
    indices: &[GepIndex],
    consts: &BTreeMap<ValueId, (TypeId, u128)>,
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

fn resolve_root_alloca(
    v: ValueId,
    allocas: &BTreeSet<ValueId>,
    derived_from: &BTreeMap<ValueId, ValueId>,
    memo: &mut BTreeMap<ValueId, Option<ValueId>>,
    visiting: &mut BTreeSet<ValueId>,
) -> Option<ValueId> {
    if let Some(&cached) = memo.get(&v) {
        return cached;
    }
    if allocas.contains(&v) {
        memo.insert(v, Some(v));
        return Some(v);
    }
    let Some(&parent) = derived_from.get(&v) else {
        memo.insert(v, None);
        return None;
    };
    if !visiting.insert(v) {
        memo.insert(v, None);
        return None;
    }
    let root = resolve_root_alloca(parent, allocas, derived_from, memo, visiting);
    visiting.remove(&v);
    memo.insert(v, root);
    root
}

fn compute_non_escaping_allocas(func: &SsaFunction) -> BTreeSet<ValueId> {
    let mut allocas = BTreeSet::new();
    let mut derived_from = BTreeMap::new();
    for (_, block) in func.blocks.iter() {
        for node in &block.insts {
            match node.inst {
                Inst::Alloca { count: None, .. } => {
                    allocas.insert(node.result);
                }
                Inst::Gep { base, .. } if node.result_ty == SsaTypeTable::PTR => {
                    derived_from.insert(node.result, base);
                }
                Inst::BitCast { val, to }
                    if to == SsaTypeTable::PTR && node.result_ty == SsaTypeTable::PTR =>
                {
                    derived_from.insert(node.result, val);
                }
                _ => {}
            }
        }
    }
    if allocas.is_empty() {
        return allocas;
    }

    let mut memo = BTreeMap::new();
    let mut visiting = BTreeSet::new();
    let mut root_map: BTreeMap<ValueId, ValueId> = BTreeMap::new();
    let candidates: Vec<ValueId> = allocas
        .iter()
        .copied()
        .chain(derived_from.keys().copied())
        .collect();
    for v in candidates {
        if let Some(root) =
            resolve_root_alloca(v, &allocas, &derived_from, &mut memo, &mut visiting)
        {
            root_map.insert(v, root);
        }
    }

    let mut escaping = BTreeSet::new();
    let mut mark_esc = |v: ValueId| {
        if let Some(&root) = root_map.get(&v) {
            escaping.insert(root);
        }
    };
    let mut uses = UseCollector(Vec::new());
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
                    walk_inst(&mut uses, other);
                    for &v in &uses.0 {
                        mark_esc(v);
                    }
                }
            }
        }
        uses.0.clear();
        walk_term(&mut uses, &block.term);
        for &v in &uses.0 {
            mark_esc(v);
        }
    }

    allocas
        .into_iter()
        .filter(|a| !escaping.contains(a))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn resolve_ptr_loc(
    val: ValueId,
    func: &SsaFunction,
    types: &SsaTypeTable,
    target: &TargetSpec,
    abi_layouts: &BTreeMap<TypeId, TypeLayout>,
    consts: &BTreeMap<ValueId, (TypeId, u128)>,
    memo: &mut BTreeMap<ValueId, PtrLoc>,
    depth: usize,
) -> PtrLoc {
    if let Some(&cached) = memo.get(&val) {
        return cached;
    }
    let fallback = PtrLoc {
        base: BasePtr::Unknown(val),
        offset: Some(0),
    };
    if depth >= MAX_PTR_TRACE_DEPTH {
        return PtrLoc {
            base: BasePtr::Unknown(val),
            offset: None,
        };
    }
    let Some(def) = func.values.get(val.0) else {
        return fallback;
    };
    let loc = match def.kind {
        ValueKind::Param { index } => PtrLoc {
            base: BasePtr::Param(index),
            offset: Some(0),
        },
        ValueKind::Inst { block, index } => {
            let Some(inst) = func
                .blocks
                .get(block.0)
                .and_then(|b| b.insts.get(index as usize))
                .map(|n| &n.inst)
            else {
                return fallback;
            };
            match inst {
                Inst::Alloca { count: None, .. } => PtrLoc {
                    base: BasePtr::Alloca(val),
                    offset: Some(0),
                },
                Inst::ConstAddr {
                    sym: SymbolRef::Global(gid),
                } => PtrLoc {
                    base: BasePtr::Global(*gid),
                    offset: Some(0),
                },
                Inst::BitCast { val: inner, .. } => resolve_ptr_loc(
                    *inner,
                    func,
                    types,
                    target,
                    abi_layouts,
                    consts,
                    memo,
                    depth + 1,
                ),
                Inst::Gep {
                    base,
                    base_ty,
                    indices,
                } => {
                    let base_loc = resolve_ptr_loc(
                        *base,
                        func,
                        types,
                        target,
                        abi_layouts,
                        consts,
                        memo,
                        depth + 1,
                    );
                    let delta =
                        eval_gep_offset(types, target, abi_layouts, *base_ty, indices, consts);
                    let offset = match (base_loc.offset, delta) {
                        (Some(bo), Some(d)) => i128::from(bo)
                            .checked_add(d)
                            .and_then(|sum| i64::try_from(sum).ok()),
                        _ => None,
                    };
                    PtrLoc {
                        base: base_loc.base,
                        offset,
                    }
                }
                _ => fallback,
            }
        }
        ValueKind::CallBrResult { .. } => fallback,
    };
    memo.insert(val, loc);
    loc
}

fn mem_opt_function(
    types: &SsaTypeTable,
    target: &TargetSpec,
    abi_layouts: &BTreeMap<TypeId, TypeLayout>,
    func: &mut SsaFunction,
) -> bool {
    let mut consts: BTreeMap<ValueId, (TypeId, u128)> = BTreeMap::new();
    for (_, block) in func.blocks.iter() {
        for node in &block.insts {
            if let Inst::ConstInt { ty, value } = node.inst {
                consts.insert(node.result, (ty, value));
            }
        }
    }
    let non_escaping = compute_non_escaping_allocas(func);
    let mut ptr_memo: BTreeMap<ValueId, PtrLoc> = BTreeMap::new();
    let mut subst: BTreeMap<ValueId, ValueId> = BTreeMap::new();
    let mut removed_loads: BTreeMap<u32, BTreeSet<usize>> = BTreeMap::new();

    // Forward pass: Store-to-Load Forwarding & Redundant Load Elimination (intra-block).
    for (raw_bb, block) in func.blocks.iter() {
        let mut known: Vec<KnownSlot> = Vec::new();
        for (idx, node) in block.insts.iter().enumerate() {
            match &node.inst {
                Inst::Store {
                    ptr,
                    val,
                    volatile,
                    atomic,
                    ..
                } => {
                    let loc = resolve_ptr_loc(
                        *ptr,
                        func,
                        types,
                        target,
                        abi_layouts,
                        &consts,
                        &mut ptr_memo,
                        0,
                    );
                    let vty = val_ty(func, *val);
                    let size = vty.and_then(|t| types.size_of(target, t)).unwrap_or(0);
                    let store_loc = (loc.base, loc.offset, size);
                    if *volatile || atomic.is_some() {
                        known.retain(|e| {
                            is_non_escaping_alloca(e.base, &non_escaping)
                                && !may_alias(
                                    (e.base, Some(e.off), e.size),
                                    store_loc,
                                    &non_escaping,
                                )
                        });
                    } else {
                        known.retain(|e| {
                            !may_alias((e.base, Some(e.off), e.size), store_loc, &non_escaping)
                        });
                        if let (Some(off), Some(ty)) = (loc.offset, vty) {
                            if size > 0 {
                                known.push(KnownSlot {
                                    base: loc.base,
                                    off,
                                    size,
                                    ty,
                                    val: resolve_replacement(*val, &subst),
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
                    let loc = resolve_ptr_loc(
                        *ptr,
                        func,
                        types,
                        target,
                        abi_layouts,
                        &consts,
                        &mut ptr_memo,
                        0,
                    );
                    let size = types.size_of(target, *ty).unwrap_or(0);
                    let load_loc = (loc.base, loc.offset, size);
                    if *volatile || atomic.is_some() {
                        known.retain(|e| {
                            is_non_escaping_alloca(e.base, &non_escaping)
                                && !may_alias(
                                    (e.base, Some(e.off), e.size),
                                    load_loc,
                                    &non_escaping,
                                )
                        });
                        continue;
                    }
                    if let Some(off) = loc.offset {
                        if size > 0 && *ty == node.result_ty {
                            if let Some(hit) = known.iter().find(|e| {
                                e.base == loc.base && e.off == off && e.size == size && e.ty == *ty
                            }) {
                                let replacement = resolve_replacement(hit.val, &subst);
                                if replacement != node.result {
                                    subst.insert(node.result, replacement);
                                    removed_loads.entry(raw_bb).or_default().insert(idx);
                                }
                                continue;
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
                Inst::Memcpy { dst, volatile, .. } | Inst::Memset { dst, volatile, .. } => {
                    let dst_loc = resolve_ptr_loc(
                        *dst,
                        func,
                        types,
                        target,
                        abi_layouts,
                        &consts,
                        &mut ptr_memo,
                        0,
                    );
                    let dst_range = (dst_loc.base, None, 0);
                    known.retain(|e| {
                        (!*volatile || is_non_escaping_alloca(e.base, &non_escaping))
                            && !may_alias((e.base, Some(e.off), e.size), dst_range, &non_escaping)
                    });
                }
                Inst::Call { .. }
                | Inst::CallIndirect { .. }
                | Inst::InlineAsm(_)
                | Inst::Fence { .. }
                | Inst::AtomicRmw { .. }
                | Inst::CmpXchg { .. }
                | Inst::VaCtl { .. }
                | Inst::VaArg { .. } => {
                    known.retain(|e| is_non_escaping_alloca(e.base, &non_escaping));
                }
                _ => {}
            }
        }
    }

    let mut changed = false;
    if !subst.is_empty() || !removed_loads.is_empty() {
        changed |= rewrite_uses_in_function(func, &subst);
        for (raw_bb, dead) in removed_loads {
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

    // Recompute value-keyed maps only if forward pass compacted? We haven't compacted yet,
    // so ValueIds are still identical for the backward DSE pass.
    let mut removed_stores: BTreeMap<u32, BTreeSet<usize>> = BTreeMap::new();
    for (raw_bb, block) in func.blocks.iter() {
        let mut killed: Vec<MemRange> = Vec::new();
        let mut dead_allocas_at_exit = if matches!(block.term, Term::Ret(_) | Term::Unreachable) {
            non_escaping.clone()
        } else {
            BTreeSet::new()
        };
        for (idx, node) in block.insts.iter().enumerate().rev() {
            match &node.inst {
                Inst::Store {
                    ptr,
                    val,
                    volatile,
                    atomic,
                    ..
                } => {
                    let loc = resolve_ptr_loc(
                        *ptr,
                        func,
                        types,
                        target,
                        abi_layouts,
                        &consts,
                        &mut ptr_memo,
                        0,
                    );
                    let size = val_ty(func, *val)
                        .and_then(|t| types.size_of(target, t))
                        .unwrap_or(0);
                    if !*volatile && atomic.is_none() {
                        let dead_by_exit = matches!(loc.base, BasePtr::Alloca(a) if dead_allocas_at_exit.contains(&a));
                        let dead_by_overwrite = match loc.offset {
                            Some(off) if size > 0 => killed.iter().any(|k| {
                                k.base == loc.base
                                    && i128::from(k.off) <= i128::from(off)
                                    && i128::from(off) + i128::from(size)
                                        <= i128::from(k.off) + i128::from(k.size)
                            }),
                            _ => false,
                        };
                        if dead_by_exit || dead_by_overwrite {
                            removed_stores.entry(raw_bb).or_default().insert(idx);
                        } else if let Some(off) = loc.offset {
                            if size > 0 {
                                killed.push(MemRange {
                                    base: loc.base,
                                    off,
                                    size,
                                });
                            }
                        }
                    } else {
                        let store_loc = (loc.base, loc.offset, size);
                        killed.retain(|k| {
                            is_non_escaping_alloca(k.base, &non_escaping)
                                && !may_alias(
                                    (k.base, Some(k.off), k.size),
                                    store_loc,
                                    &non_escaping,
                                )
                        });
                        if let BasePtr::Alloca(a) = loc.base {
                            dead_allocas_at_exit.remove(&a);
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
                    let loc = resolve_ptr_loc(
                        *ptr,
                        func,
                        types,
                        target,
                        abi_layouts,
                        &consts,
                        &mut ptr_memo,
                        0,
                    );
                    let size = types.size_of(target, *ty).unwrap_or(0);
                    let load_loc = (loc.base, loc.offset, size);
                    if *volatile || atomic.is_some() {
                        killed.retain(|k| {
                            is_non_escaping_alloca(k.base, &non_escaping)
                                && !may_alias(
                                    (k.base, Some(k.off), k.size),
                                    load_loc,
                                    &non_escaping,
                                )
                        });
                    } else {
                        killed.retain(|k| {
                            !may_alias((k.base, Some(k.off), k.size), load_loc, &non_escaping)
                        });
                    }
                    if let BasePtr::Alloca(a) = loc.base {
                        dead_allocas_at_exit.remove(&a);
                    }
                }
                Inst::Memcpy {
                    dst, src, volatile, ..
                } => {
                    let src_loc = resolve_ptr_loc(
                        *src,
                        func,
                        types,
                        target,
                        abi_layouts,
                        &consts,
                        &mut ptr_memo,
                        0,
                    );
                    let src_range = (src_loc.base, None, 0);
                    killed.retain(|k| {
                        !may_alias((k.base, Some(k.off), k.size), src_range, &non_escaping)
                    });
                    if let BasePtr::Alloca(a) = src_loc.base {
                        dead_allocas_at_exit.remove(&a);
                    }
                    if *volatile {
                        let dst_loc = resolve_ptr_loc(
                            *dst,
                            func,
                            types,
                            target,
                            abi_layouts,
                            &consts,
                            &mut ptr_memo,
                            0,
                        );
                        let dst_range = (dst_loc.base, None, 0);
                        killed.retain(|k| {
                            is_non_escaping_alloca(k.base, &non_escaping)
                                && !may_alias(
                                    (k.base, Some(k.off), k.size),
                                    dst_range,
                                    &non_escaping,
                                )
                        });
                        if let BasePtr::Alloca(a) = dst_loc.base {
                            dead_allocas_at_exit.remove(&a);
                        }
                    }
                }
                Inst::Memset { dst, volatile, .. } => {
                    if *volatile {
                        let dst_loc = resolve_ptr_loc(
                            *dst,
                            func,
                            types,
                            target,
                            abi_layouts,
                            &consts,
                            &mut ptr_memo,
                            0,
                        );
                        let dst_range = (dst_loc.base, None, 0);
                        killed.retain(|k| {
                            is_non_escaping_alloca(k.base, &non_escaping)
                                && !may_alias(
                                    (k.base, Some(k.off), k.size),
                                    dst_range,
                                    &non_escaping,
                                )
                        });
                        if let BasePtr::Alloca(a) = dst_loc.base {
                            dead_allocas_at_exit.remove(&a);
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
                    killed.retain(|k| is_non_escaping_alloca(k.base, &non_escaping));
                }
                _ => {}
            }
        }
    }

    if !removed_stores.is_empty() {
        for (raw_bb, dead) in removed_stores {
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
