//! Scalar replacement of aggregates (SROA) for flat structs (typed & byte-offset GEPs)
//! and small disjoint-slice `[N x i8]` stack buffers.

use std::collections::{BTreeMap, BTreeSet};

use utiny_abi::{TargetSpec, TypeLayout};

use crate::ssa::arena::{BlockId, TypeId, ValueId};
use crate::ssa::inst::{GepIndex, Inst, InstNode};
use crate::ssa::module::{SsaFunction, SsaModuleData, ValueDef, ValueKind};
use crate::ssa::passes::const_prop::{mask_u128, sext_u128};
use crate::ssa::passes::{SsaPass, compact_function};
use crate::ssa::types::{SsaType, SsaTypeTable};
use crate::ssa::visitor::{IrVisitor, walk_inst, walk_term};

const MAX_SROA_FIELDS: usize = 16;
const MAX_BYTE_ARRAY_LEN: u64 = 128;

/// Replaces non-escaping flat scalar struct allocas (typed or byte-offset accesses)
/// and small disjoint-slice `[N x i8]` allocas with per-field scalar allocas.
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

enum CandKind {
    Struct {
        ty: TypeId,
        fields: Vec<TypeId>,
        struct_size: Option<u64>,
        offset_to_field: Option<BTreeMap<u64, usize>>,
    },
    ByteArray {
        len: u64,
        slices: BTreeMap<u64, (TypeId, u64)>,
    },
}

struct SroaCandidate {
    alloca_val: ValueId,
    kind: CandKind,
    has_use: bool,
    eligible: bool,
}

#[derive(Clone, Copy)]
enum AccessSlot {
    Field(usize),
    ByteOff(u64),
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

fn signed_const_int_u64(
    val: ValueId,
    consts: &BTreeMap<ValueId, (TypeId, u128)>,
    types: &SsaTypeTable,
) -> Option<u64> {
    let &(ty, raw) = consts.get(&val)?;
    let bits = types.int_bits(ty)?;
    let signed = sext_u128(raw, bits);
    if signed < 0 {
        return None;
    }
    u64::try_from(signed).ok()
}

fn is_const_zero(
    val: ValueId,
    consts: &BTreeMap<ValueId, (TypeId, u128)>,
    types: &SsaTypeTable,
) -> bool {
    let Some(&(ty, raw)) = consts.get(&val) else {
        return false;
    };
    let Some(bits) = types.int_bits(ty) else {
        return false;
    };
    (raw & mask_u128(bits)) == 0
}

fn const_matches_u64(
    val: ValueId,
    expected: u64,
    consts: &BTreeMap<ValueId, (TypeId, u128)>,
    types: &SsaTypeTable,
) -> bool {
    let Some(&(ty, raw)) = consts.get(&val) else {
        return false;
    };
    let Some(bits) = types.int_bits(ty) else {
        return false;
    };
    (raw & mask_u128(bits)) == u128::from(expected)
}

fn build_struct_layout_info(
    types: &SsaTypeTable,
    target: Option<&TargetSpec>,
    ty: TypeId,
    fields: &[TypeId],
    abi_layouts: &BTreeMap<TypeId, TypeLayout>,
) -> (Option<u64>, Option<BTreeMap<u64, usize>>) {
    let Some(t) = target else {
        return (None, None);
    };
    let Some(struct_size) = types.size_of(t, ty) else {
        return (None, None);
    };
    let layout = abi_layouts.get(&ty);
    if let Some(l) = layout {
        if l.size != struct_size {
            return (None, None);
        }
    }
    let mut map = BTreeMap::new();
    let mut prev_end = 0_u64;
    let mut layout_ok = layout.is_none_or(|l| l.fields.len() == fields.len());
    for (fi, &fty) in fields.iter().enumerate() {
        let (Some(off), Some(sz)) = (types.field_offset(t, ty, fi), types.size_of(t, fty)) else {
            return (Some(struct_size), None);
        };
        let Some(end) = off.checked_add(sz) else {
            return (Some(struct_size), None);
        };
        if sz == 0 || off < prev_end || end > struct_size {
            return (Some(struct_size), None);
        }
        if let Some(l) = layout {
            if !layout_ok || l.fields[fi].offset != off || l.fields[fi].size != sz {
                layout_ok = false;
            }
        }
        map.insert(off, fi);
        prev_end = end;
    }
    (Some(struct_size), layout_ok.then_some(map))
}

fn match_field_gep(
    indices: &[GepIndex],
    base: ValueId,
    field_count: usize,
    consts: &BTreeMap<ValueId, (TypeId, u128)>,
    types: &SsaTypeTable,
) -> Option<usize> {
    let fi = match indices {
        [GepIndex::Field(fi)] => *fi as usize,
        [GepIndex::Elem(zero_v), GepIndex::Field(fi)]
            if *zero_v != base && is_const_zero(*zero_v, consts, types) =>
        {
            *fi as usize
        }
        _ => return None,
    };
    (fi < field_count).then_some(fi)
}

fn record_byte_array_slice(
    cand: &mut SroaCandidate,
    offset: u64,
    access_ty: TypeId,
    types: &SsaTypeTable,
    target: Option<&TargetSpec>,
) -> bool {
    if !is_scalar(types, access_ty) {
        cand.eligible = false;
        return false;
    }
    let Some(sz) = target.and_then(|t| types.size_of(t, access_ty)) else {
        cand.eligible = false;
        return false;
    };
    let CandKind::ByteArray { len, slices } = &mut cand.kind else {
        cand.eligible = false;
        return false;
    };
    if sz == 0 || offset.checked_add(sz).is_none_or(|end| end > *len) {
        cand.eligible = false;
        return false;
    }
    if let Some(&(prev_ty, _)) = slices.get(&offset) {
        if prev_ty != access_ty {
            cand.eligible = false;
            return false;
        }
    } else {
        slices.insert(offset, (access_ty, sz));
    }
    cand.has_use = true;
    true
}

fn slices_are_disjoint(len: u64, slices: &BTreeMap<u64, (TypeId, u64)>) -> bool {
    if slices.is_empty() || slices.len() > MAX_SROA_FIELDS {
        return false;
    }
    let mut prev_end = 0_u64;
    for (&off, &(_, sz)) in slices {
        let Some(end) = off.checked_add(sz) else {
            return false;
        };
        if sz == 0 || off < prev_end || end > len {
            return false;
        }
        prev_end = end;
    }
    true
}

fn emit_zero_stores(
    func: &mut SsaFunction,
    types: &SsaTypeTable,
    bb: BlockId,
    node: &InstNode,
    slots: &[(TypeId, ValueId)],
    out: &mut Vec<InstNode>,
) {
    for &(fty, slot_ptr) in slots {
        let z_inst = typed_zero_inst(types, fty).expect("SROA field must be scalar");
        let z_val = alloc_inst_val(func, fty, bb);
        out.push(InstNode {
            inst: z_inst,
            result: z_val,
            result_ty: fty,
            span: node.span.clone(),
            debug_loc: node.debug_loc.clone(),
        });
        let st_val = alloc_inst_val(func, SsaTypeTable::VOID, bb);
        out.push(InstNode {
            inst: Inst::Store {
                ptr: slot_ptr,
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
}

fn sroa_function(
    types: &SsaTypeTable,
    target: Option<&TargetSpec>,
    abi_layouts: &BTreeMap<TypeId, TypeLayout>,
    func: &mut SsaFunction,
) -> bool {
    let Some(entry_bb) = func.entry else {
        return false;
    };
    let Some(entry_block) = func.blocks.get(entry_bb.0) else {
        return false;
    };

    let mut cands: Vec<SroaCandidate> = Vec::new();
    let mut cand_map: BTreeMap<ValueId, usize> = BTreeMap::new();
    for node in &entry_block.insts {
        let Inst::Alloca {
            ty, count: None, ..
        } = node.inst
        else {
            continue;
        };
        let kind = match types.get(ty) {
            Some(SsaType::Struct { fields, .. })
                if !fields.is_empty()
                    && fields.len() <= MAX_SROA_FIELDS
                    && fields.iter().all(|&ft| is_scalar(types, ft)) =>
            {
                let (struct_size, offset_to_field) =
                    build_struct_layout_info(types, target, ty, fields, abi_layouts);
                CandKind::Struct {
                    ty,
                    fields: fields.clone(),
                    struct_size,
                    offset_to_field,
                }
            }
            Some(SsaType::Array {
                elem: SsaTypeTable::I8,
                len,
            }) if target.is_some()
                && (1..=MAX_BYTE_ARRAY_LEN).contains(len)
                && abi_layouts.get(&ty).is_none_or(|l| l.size == *len) =>
            {
                CandKind::ByteArray {
                    len: *len,
                    slices: BTreeMap::new(),
                }
            }
            _ => continue,
        };
        let ci = cands.len();
        cands.push(SroaCandidate {
            alloca_val: node.result,
            kind,
            has_use: false,
            eligible: true,
        });
        cand_map.insert(node.result, ci);
    }
    if cands.is_empty() {
        return false;
    }

    let mut consts: BTreeMap<ValueId, (TypeId, u128)> = BTreeMap::new();
    for (_, block) in func.blocks.iter() {
        for node in &block.insts {
            if let Inst::ConstInt { ty, value } = node.inst {
                consts.insert(node.result, (ty, value));
            }
        }
    }

    // Pass A: validate direct uses of candidate allocas across all blocks & terminators.
    let mut gep_map: BTreeMap<ValueId, (usize, AccessSlot)> = BTreeMap::new();
    let mut gep_defs: BTreeMap<(BlockId, usize), usize> = BTreeMap::new();
    let mut direct_ops: BTreeMap<(BlockId, usize), (usize, AccessSlot)> = BTreeMap::new();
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
                    match &cands[ci].kind {
                        CandKind::Struct {
                            ty,
                            fields,
                            offset_to_field,
                            ..
                        } => {
                            if *base_ty == *ty {
                                if let Some(fi) =
                                    match_field_gep(indices, *base, fields.len(), &consts, types)
                                {
                                    cands[ci].has_use = true;
                                    gep_map.insert(node.result, (ci, AccessSlot::Field(fi)));
                                    gep_defs.insert((bb, idx), ci);
                                } else {
                                    cands[ci].eligible = false;
                                }
                            } else if *base_ty == SsaTypeTable::I8 {
                                let matched = match indices.as_slice() {
                                    [GepIndex::Elem(off_v)] if *off_v != *base => {
                                        signed_const_int_u64(*off_v, &consts, types).and_then(
                                            |off| {
                                                offset_to_field
                                                    .as_ref()
                                                    .and_then(|m| m.get(&off).copied())
                                            },
                                        )
                                    }
                                    _ => None,
                                };
                                if let Some(fi) = matched {
                                    cands[ci].has_use = true;
                                    gep_map.insert(node.result, (ci, AccessSlot::Field(fi)));
                                    gep_defs.insert((bb, idx), ci);
                                } else {
                                    cands[ci].eligible = false;
                                }
                            } else {
                                cands[ci].eligible = false;
                            }
                        }
                        CandKind::ByteArray { len, .. } => {
                            let matched_off = match indices.as_slice() {
                                [GepIndex::Elem(off_v)]
                                    if *base_ty == SsaTypeTable::I8 && *off_v != *base =>
                                {
                                    signed_const_int_u64(*off_v, &consts, types)
                                        .filter(|&off| off < *len)
                                }
                                _ => None,
                            };
                            if let Some(off) = matched_off {
                                gep_map.insert(node.result, (ci, AccessSlot::ByteOff(off)));
                                gep_defs.insert((bb, idx), ci);
                            } else {
                                cands[ci].eligible = false;
                            }
                        }
                    }
                    for gidx in indices {
                        if let GepIndex::Elem(v) = gidx {
                            if let Some(&oci) = cand_map.get(v) {
                                cands[oci].eligible = false;
                            }
                        }
                    }
                }
                Inst::Load {
                    ptr,
                    ty: load_ty,
                    volatile,
                    atomic,
                    ..
                } if cand_map.contains_key(ptr) => {
                    let ci = cand_map[ptr];
                    if *volatile || atomic.is_some() || *load_ty != node.result_ty {
                        cands[ci].eligible = false;
                    } else {
                        match &cands[ci].kind {
                            CandKind::Struct {
                                fields,
                                offset_to_field,
                                ..
                            } => {
                                if offset_to_field.as_ref().and_then(|m| m.get(&0)) == Some(&0)
                                    && *load_ty == fields[0]
                                {
                                    cands[ci].has_use = true;
                                    direct_ops.insert((bb, idx), (ci, AccessSlot::Field(0)));
                                } else {
                                    cands[ci].eligible = false;
                                }
                            }
                            CandKind::ByteArray { .. } => {
                                if record_byte_array_slice(
                                    &mut cands[ci],
                                    0,
                                    *load_ty,
                                    types,
                                    target,
                                ) {
                                    direct_ops.insert((bb, idx), (ci, AccessSlot::ByteOff(0)));
                                }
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
                    let vty = val_ty(func, *val);
                    if *volatile || atomic.is_some() || val == ptr {
                        cands[ci].eligible = false;
                    } else {
                        match &cands[ci].kind {
                            CandKind::Struct {
                                ty,
                                fields,
                                offset_to_field,
                                ..
                            } => {
                                if vty == Some(*ty) {
                                    cands[ci].has_use = true;
                                    whole_stores.insert((bb, idx), ci);
                                } else if offset_to_field.as_ref().and_then(|m| m.get(&0))
                                    == Some(&0)
                                    && vty == Some(fields[0])
                                {
                                    cands[ci].has_use = true;
                                    direct_ops.insert((bb, idx), (ci, AccessSlot::Field(0)));
                                } else {
                                    cands[ci].eligible = false;
                                }
                            }
                            CandKind::ByteArray { .. } => {
                                if let Some(vt) = vty {
                                    if record_byte_array_slice(&mut cands[ci], 0, vt, types, target)
                                    {
                                        direct_ops.insert((bb, idx), (ci, AccessSlot::ByteOff(0)));
                                    }
                                } else {
                                    cands[ci].eligible = false;
                                }
                            }
                        }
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
                    let expected_size = match &cands[ci].kind {
                        CandKind::Struct { struct_size, .. } => *struct_size,
                        CandKind::ByteArray { len, .. } => Some(*len),
                    };
                    let exact_zero_len = expected_size.is_some_and(|sz| {
                        is_const_zero(*val, &consts, types)
                            && const_matches_u64(*len, sz, &consts, types)
                    });
                    if !*volatile && exact_zero_len && val != dst && len != dst {
                        if matches!(cands[ci].kind, CandKind::Struct { .. }) {
                            cands[ci].has_use = true;
                        }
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

    // Pass B: validate every use of derived GEPs across all blocks & terminators.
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
                        let (ci, slot) = gep_map[ptr];
                        if *volatile || atomic.is_some() || *load_ty != node.result_ty {
                            cands[ci].eligible = false;
                        } else {
                            match slot {
                                AccessSlot::Field(fi) => {
                                    let CandKind::Struct { fields, .. } = &cands[ci].kind else {
                                        unreachable!("Field slot belongs to Struct");
                                    };
                                    if *load_ty != fields[fi] {
                                        cands[ci].eligible = false;
                                    }
                                }
                                AccessSlot::ByteOff(off) => {
                                    record_byte_array_slice(
                                        &mut cands[ci],
                                        off,
                                        *load_ty,
                                        types,
                                        target,
                                    );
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
                    } if gep_map.contains_key(ptr) => {
                        let (ci, slot) = gep_map[ptr];
                        let vty = val_ty(func, *val);
                        if *volatile || atomic.is_some() || val == ptr {
                            cands[ci].eligible = false;
                        } else {
                            match slot {
                                AccessSlot::Field(fi) => {
                                    let CandKind::Struct { fields, .. } = &cands[ci].kind else {
                                        unreachable!("Field slot belongs to Struct");
                                    };
                                    if vty != Some(fields[fi]) {
                                        cands[ci].eligible = false;
                                    }
                                }
                                AccessSlot::ByteOff(off) => {
                                    if let Some(vt) = vty {
                                        record_byte_array_slice(
                                            &mut cands[ci],
                                            off,
                                            vt,
                                            types,
                                            target,
                                        );
                                    } else {
                                        cands[ci].eligible = false;
                                    }
                                }
                            }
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
    for (ci, cand) in cands.iter().enumerate() {
        if !cand.eligible {
            continue;
        }
        let ok = match &cand.kind {
            CandKind::Struct { .. } => cand.has_use,
            CandKind::ByteArray { len, slices } => slices_are_disjoint(*len, slices),
        };
        if ok {
            active_allocas.insert(cand.alloca_val, ci);
        }
    }
    if active_allocas.is_empty() {
        return false;
    }

    // Allocate replacement scalar slot ValueIds deterministically (fields order or BTreeMap offset order).
    let mut slot_defs: Vec<Vec<(TypeId, ValueId)>> = vec![Vec::new(); cands.len()];
    let mut byte_slot_idx: BTreeMap<(usize, u64), usize> = BTreeMap::new();
    for (ci, cand) in cands.iter().enumerate() {
        if !active_allocas.contains_key(&cand.alloca_val) {
            continue;
        }
        match &cand.kind {
            CandKind::Struct { fields, .. } => {
                let mut slots = Vec::with_capacity(fields.len());
                for &fty in fields {
                    slots.push((fty, alloc_inst_val(func, SsaTypeTable::PTR, entry_bb)));
                }
                slot_defs[ci] = slots;
            }
            CandKind::ByteArray { slices, .. } => {
                let mut slots = Vec::with_capacity(slices.len());
                for (si, (&off, &(sty, _))) in slices.iter().enumerate() {
                    byte_slot_idx.insert((ci, off), si);
                    slots.push((sty, alloc_inst_val(func, SsaTypeTable::PTR, entry_bb)));
                }
                slot_defs[ci] = slots;
            }
        }
    }

    let resolve_slot_ptr = |ci: usize, slot: AccessSlot| -> ValueId {
        match slot {
            AccessSlot::Field(fi) => slot_defs[ci][fi].1,
            AccessSlot::ByteOff(off) => {
                let si = byte_slot_idx[&(ci, off)];
                slot_defs[ci][si].1
            }
        }
    };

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
                for &(fty, slot_ptr) in &slot_defs[ci] {
                    new_insts.push(InstNode {
                        inst: Inst::Alloca {
                            ty: fty,
                            align: 0,
                            count: None,
                        },
                        result: slot_ptr,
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
                    let CandKind::Struct { ty: agg_ty, .. } = cands[ci].kind else {
                        unreachable!("whole_stores belongs to Struct");
                    };
                    let slots = slot_defs[ci].clone();
                    for (fi, (fty, slot_ptr)) in slots.into_iter().enumerate() {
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
                                ptr: slot_ptr,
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
                    let slots = slot_defs[ci].clone();
                    emit_zero_stores(func, types, bb, &node, &slots, &mut new_insts);
                    continue;
                }
            }
            if let Some(&(ci, slot)) = direct_ops.get(&(bb, idx)) {
                if active_cands.contains(&ci) {
                    match &mut node.inst {
                        Inst::Load { ptr, align, .. } | Inst::Store { ptr, align, .. } => {
                            *ptr = resolve_slot_ptr(ci, slot);
                            *align = 0;
                        }
                        _ => unreachable!("direct_ops points to Load/Store"),
                    }
                    new_insts.push(node);
                    continue;
                }
            }
            match &mut node.inst {
                Inst::Load { ptr, align, .. } | Inst::Store { ptr, align, .. } => {
                    if let Some(&(ci, slot)) = gep_map.get(ptr) {
                        if active_cands.contains(&ci) {
                            *ptr = resolve_slot_ptr(ci, slot);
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
