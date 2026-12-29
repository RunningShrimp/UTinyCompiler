//! Field-level scalar replacement of aggregates (SROA) for flat stack structs.

use std::collections::{BTreeMap, BTreeSet};

use utiny_abi::TargetSpec;

use crate::ssa::arena::{BlockId, TypeId, ValueId};
use crate::ssa::inst::{GepIndex, Inst, InstNode};
use crate::ssa::module::{SsaFunction, SsaModuleData, ValueDef, ValueKind};
use crate::ssa::passes::{SsaPass, compact_function};
use crate::ssa::types::{SsaType, SsaTypeTable};
use crate::ssa::visitor::{IrVisitor, walk_inst, walk_term};

const MAX_SROA_FIELDS: usize = 16;

/// Replaces non-escaping small flat scalar struct allocas with per-field scalar allocas.
#[derive(Debug, Clone, Copy, Default)]
pub struct SroaPass;

impl SsaPass for SroaPass {
    fn name(&self) -> &'static str {
        "sroa"
    }

    fn run_on_module(&self, data: &mut SsaModuleData) -> bool {
        let target = TargetSpec::from_triple(&data.target_triple);
        let types = &data.types;
        let abi_layouts = &data.abi_layouts;
        let mut changed = false;
        for (_, func) in data.functions.iter_mut() {
            if !func.is_declaration && !func.blocks.is_empty() && func.entry.is_some() {
                changed |= sroa_function(types, target.as_ref(), abi_layouts, func);
            }
        }
        changed
    }
}

struct StructCandidate {
    alloca_val: ValueId,
    ty: TypeId,
    fields: Vec<TypeId>,
    struct_size: Option<u64>,
    has_use: bool,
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

fn match_field_gep(
    indices: &[GepIndex],
    base: ValueId,
    field_count: usize,
    consts: &BTreeMap<ValueId, u128>,
) -> Option<usize> {
    let fi = match indices {
        [GepIndex::Field(fi)] => *fi as usize,
        [GepIndex::Elem(zero_v), GepIndex::Field(fi)]
            if *zero_v != base && consts.get(zero_v) == Some(&0) =>
        {
            *fi as usize
        }
        _ => return None,
    };
    (fi < field_count).then_some(fi)
}

fn sroa_function(
    types: &SsaTypeTable,
    target: Option<&TargetSpec>,
    abi_layouts: &BTreeMap<TypeId, utiny_abi::TypeLayout>,
    func: &mut SsaFunction,
) -> bool {
    let Some(entry_bb) = func.entry else {
        return false;
    };
    let Some(entry_block) = func.blocks.get(entry_bb.0) else {
        return false;
    };

    let mut cands: Vec<StructCandidate> = Vec::new();
    let mut cand_map: BTreeMap<ValueId, usize> = BTreeMap::new();
    for node in &entry_block.insts {
        let Inst::Alloca {
            ty, count: None, ..
        } = node.inst
        else {
            continue;
        };
        let Some(SsaType::Struct { fields, .. }) = types.get(ty) else {
            continue;
        };
        if fields.is_empty()
            || fields.len() > MAX_SROA_FIELDS
            || !fields.iter().all(|&ft| is_scalar(types, ft))
        {
            continue;
        }
        let mut struct_size = target.and_then(|t| types.size_of(t, ty));
        if let Some(layout) = abi_layouts.get(&ty) {
            if struct_size != Some(layout.size) {
                struct_size = None;
            }
        }
        let ci = cands.len();
        cands.push(StructCandidate {
            alloca_val: node.result,
            ty,
            fields: fields.clone(),
            struct_size,
            has_use: false,
            eligible: true,
        });
        cand_map.insert(node.result, ci);
    }
    if cands.is_empty() {
        return false;
    }

    let mut consts: BTreeMap<ValueId, u128> = BTreeMap::new();
    for (_, block) in func.blocks.iter() {
        for node in &block.insts {
            if let Inst::ConstInt { value, .. } = node.inst {
                consts.insert(node.result, value);
            }
        }
    }

    // Pass A: validate direct uses of candidate struct allocas across all blocks & terminators.
    let mut gep_map: BTreeMap<ValueId, (usize, usize)> = BTreeMap::new();
    let mut gep_defs: BTreeMap<(BlockId, usize), usize> = BTreeMap::new();
    let mut whole_stores: BTreeMap<(BlockId, usize), usize> = BTreeMap::new();
    let mut zero_memsets: BTreeMap<(BlockId, usize), usize> = BTreeMap::new();
    let mut uses = UseCollector(Vec::new());

    for (raw_bb, block) in func.blocks.iter() {
        let bb = BlockId(raw_bb);
        for (idx, node) in block.insts.iter().enumerate() {
            match &node.inst {
                Inst::Gep {
                    base,
                    base_ty,
                    indices,
                } if cand_map.contains_key(base) => {
                    let ci = cand_map[base];
                    if *base_ty == cands[ci].ty {
                        if let Some(fi) =
                            match_field_gep(indices, *base, cands[ci].fields.len(), &consts)
                        {
                            cands[ci].has_use = true;
                            gep_map.insert(node.result, (ci, fi));
                            gep_defs.insert((bb, idx), ci);
                        } else {
                            cands[ci].eligible = false;
                        }
                    } else {
                        cands[ci].eligible = false;
                    }
                    for gidx in indices {
                        if let GepIndex::Elem(v) = gidx {
                            if let Some(&oci) = cand_map.get(v) {
                                cands[oci].eligible = false;
                            }
                        }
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
                        cands[ci].has_use = true;
                        whole_stores.insert((bb, idx), ci);
                    } else {
                        cands[ci].eligible = false;
                    }
                    if let Some(&oci) = cand_map.get(val) {
                        cands[oci].eligible = false;
                    }
                }
                Inst::Memset {
                    dst,
                    val,
                    len,
                    volatile,
                } if cand_map.contains_key(dst) => {
                    let ci = cand_map[dst];
                    let exact_zero_len = cands[ci].struct_size.is_some_and(|sz| {
                        consts.get(val) == Some(&0) && consts.get(len) == Some(&(u128::from(sz)))
                    });
                    if !*volatile && exact_zero_len && val != dst && len != dst {
                        cands[ci].has_use = true;
                        zero_memsets.insert((bb, idx), ci);
                    } else {
                        cands[ci].eligible = false;
                    }
                    for extra in [val, len] {
                        if let Some(&oci) = cand_map.get(extra) {
                            cands[oci].eligible = false;
                        }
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

    // Pass B: validate every use of derived field GEPs across all blocks & terminators.
    if !gep_map.is_empty() {
        for (_, block) in func.blocks.iter() {
            for node in &block.insts {
                match &node.inst {
                    Inst::Load {
                        ptr,
                        ty: load_ty,
                        volatile,
                        atomic,
                        ..
                    } if gep_map.contains_key(ptr) => {
                        let (ci, fi) = gep_map[ptr];
                        let fty = cands[ci].fields[fi];
                        if *volatile || atomic.is_some() || *load_ty != fty || node.result_ty != fty
                        {
                            cands[ci].eligible = false;
                        }
                    }
                    Inst::Store {
                        ptr,
                        val,
                        volatile,
                        atomic,
                        ..
                    } if gep_map.contains_key(ptr) => {
                        let (ci, fi) = gep_map[ptr];
                        let fty = cands[ci].fields[fi];
                        if *volatile
                            || atomic.is_some()
                            || val == ptr
                            || val_ty(func, *val) != Some(fty)
                        {
                            cands[ci].eligible = false;
                        }
                        if let Some(&(oci, _)) = gep_map.get(val) {
                            cands[oci].eligible = false;
                        }
                    }
                    other => {
                        uses.0.clear();
                        walk_inst(&mut uses, other);
                        for &v in &uses.0 {
                            if let Some(&(ci, _)) = gep_map.get(&v) {
                                cands[ci].eligible = false;
                            }
                        }
                    }
                }
            }
            uses.0.clear();
            walk_term(&mut uses, &block.term);
            for &v in &uses.0 {
                if let Some(&(ci, _)) = gep_map.get(&v) {
                    cands[ci].eligible = false;
                }
            }
        }
    }

    let mut active_allocas: BTreeMap<ValueId, usize> = BTreeMap::new();
    let mut active_count = 0_usize;
    for (ci, cand) in cands.iter().enumerate() {
        if cand.eligible && cand.has_use {
            active_allocas.insert(cand.alloca_val, ci);
            active_count += 1;
        }
    }
    if active_count == 0 {
        return false;
    }

    let mut field_allocas: Vec<Vec<ValueId>> = vec![Vec::new(); cands.len()];
    for (ci, cand) in cands.iter().enumerate() {
        if !active_allocas.contains_key(&cand.alloca_val) {
            continue;
        }
        let mut slots = Vec::with_capacity(cand.fields.len());
        for _ in &cand.fields {
            slots.push(alloc_inst_val(func, SsaTypeTable::PTR, entry_bb));
        }
        field_allocas[ci] = slots;
    }

    let block_ids: Vec<BlockId> = func.blocks.iter().map(|(raw, _)| BlockId(raw)).collect();
    let active_cands: BTreeSet<usize> = active_allocas.values().copied().collect();

    for bb in block_ids {
        let old_insts = {
            let block = func.blocks.get_mut(bb.0).expect("block exists");
            std::mem::take(&mut block.insts)
        };
        let mut new_insts = Vec::with_capacity(old_insts.len());
        for (idx, mut node) in old_insts.into_iter().enumerate() {
            if let Some(&ci) = active_allocas.get(&node.result) {
                for (fi, &fty) in cands[ci].fields.iter().enumerate() {
                    new_insts.push(InstNode {
                        inst: Inst::Alloca {
                            ty: fty,
                            align: 0,
                            count: None,
                        },
                        result: field_allocas[ci][fi],
                        result_ty: SsaTypeTable::PTR,
                        span: node.span.clone(),
                        debug_loc: node.debug_loc.clone(),
                    });
                }
                continue;
            }
            if let Some(&ci) = gep_defs.get(&(bb, idx)) {
                if active_cands.contains(&ci) {
                    continue;
                }
            }
            if let Some(&ci) = whole_stores.get(&(bb, idx)) {
                if active_cands.contains(&ci) {
                    let Inst::Store { val, .. } = node.inst else {
                        unreachable!("whole_stores points to Store");
                    };
                    let agg_ty = cands[ci].ty;
                    let fields = cands[ci].fields.clone();
                    for (fi, fty) in fields.into_iter().enumerate() {
                        let ev_val = alloc_inst_val(func, fty, bb);
                        new_insts.push(InstNode {
                            inst: Inst::ExtractValue {
                                agg: val,
                                agg_ty,
                                indices: vec![fi as u32],
                            },
                            result: ev_val,
                            result_ty: fty,
                            span: node.span.clone(),
                            debug_loc: node.debug_loc.clone(),
                        });
                        let st_val = alloc_inst_val(func, SsaTypeTable::VOID, bb);
                        new_insts.push(InstNode {
                            inst: Inst::Store {
                                ptr: field_allocas[ci][fi],
                                val: ev_val,
                                align: 0,
                                volatile: false,
                                atomic: None,
                            },
                            result: st_val,
                            result_ty: SsaTypeTable::VOID,
                            span: node.span.clone(),
                            debug_loc: node.debug_loc.clone(),
                        });
                    }
                    continue;
                }
            }
            if let Some(&ci) = zero_memsets.get(&(bb, idx)) {
                if active_cands.contains(&ci) {
                    let fields = cands[ci].fields.clone();
                    for (fi, fty) in fields.into_iter().enumerate() {
                        let z_inst =
                            typed_zero_inst(types, fty).expect("SROA field must be scalar");
                        let z_val = alloc_inst_val(func, fty, bb);
                        new_insts.push(InstNode {
                            inst: z_inst,
                            result: z_val,
                            result_ty: fty,
                            span: node.span.clone(),
                            debug_loc: node.debug_loc.clone(),
                        });
                        let st_val = alloc_inst_val(func, SsaTypeTable::VOID, bb);
                        new_insts.push(InstNode {
                            inst: Inst::Store {
                                ptr: field_allocas[ci][fi],
                                val: z_val,
                                align: 0,
                                volatile: false,
                                atomic: None,
                            },
                            result: st_val,
                            result_ty: SsaTypeTable::VOID,
                            span: node.span.clone(),
                            debug_loc: node.debug_loc.clone(),
                        });
                    }
                    continue;
                }
            }
            match &mut node.inst {
                Inst::Load { ptr, align, .. } => {
                    if let Some(&(ci, fi)) = gep_map.get(ptr) {
                        if active_cands.contains(&ci) {
                            *ptr = field_allocas[ci][fi];
                            *align = 0;
                        }
                    }
                }
                Inst::Store { ptr, align, .. } => {
                    if let Some(&(ci, fi)) = gep_map.get(ptr) {
                        if active_cands.contains(&ci) {
                            *ptr = field_allocas[ci][fi];
                            *align = 0;
                        }
                    }
                }
                _ => {}
            }
            new_insts.push(node);
        }
        func.blocks.get_mut(bb.0).expect("block exists").insts = new_insts;
    }

    compact_function(func, None);
    true
}
