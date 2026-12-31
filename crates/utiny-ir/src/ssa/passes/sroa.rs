//! Scalar replacement of aggregates (SROA) for nested scalar structs (typed & byte-offset GEPs,
//! constant-length `Memcpy` decomposition), small fixed-size scalar arrays (`N <= 8`),
//! and disjoint-slice `[N x i8]` stack buffers.

use std::collections::{BTreeMap, BTreeSet};

use utiny_abi::{TargetSpec, TypeLayout};

use crate::ssa::arena::{BlockId, TypeId, ValueId};
use crate::ssa::inst::{GepIndex, Inst, InstNode};
use crate::ssa::module::{SsaFunction, SsaModuleData, ValueDef, ValueKind};
use crate::ssa::passes::const_prop::{mask_u128, sext_u128};
use crate::ssa::passes::{SsaPass, compact_function};
use crate::ssa::types::{FloatKind, SsaType, SsaTypeTable};
use crate::ssa::visitor::{IrVisitor, walk_inst, walk_term};

const MAX_SROA_DEPTH: usize = 4;
const MAX_SROA_FIELDS: usize = 32;
const MAX_SCALAR_ARRAY_LEN: u64 = 8;
const MAX_BYTE_ARRAY_LEN: u64 = 128;

/// Replaces non-escaping scalar structs (including nested structs up to depth 4 and 32 leaves,
/// typed or byte-offset GEPs, and exact constant-length `Memcpy`), small fixed-size scalar
/// arrays (`1 <= len <= 8`), and disjoint-slice `[N x i8]` allocas with per-field scalar allocas.
#[derive(Debug, Clone, Copy, Default)]
pub struct SroaPass;

impl SsaPass for SroaPass {
    fn name(&self) -> &'static str {
        "sroa"
    }

    fn preserves_cfg(&self) -> bool {
        true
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct FlatField {
    offset: Option<u64>,
    ty: TypeId,
    path: Vec<u32>,
}

#[derive(Clone, Debug)]
enum AggNode {
    Scalar {
        leaf_idx: usize,
        ty: TypeId,
        offset: Option<u64>,
    },
    Struct {
        ty: TypeId,
        offset: Option<u64>,
        children: Vec<usize>,
    },
    Array {
        ty: TypeId,
        elem: TypeId,
        offset: Option<u64>,
        children: Vec<usize>,
    },
}

impl AggNode {
    fn offset(&self) -> Option<u64> {
        match *self {
            Self::Scalar { offset, .. }
            | Self::Struct { offset, .. }
            | Self::Array { offset, .. } => offset,
        }
    }
}

struct AggLayout {
    root_ty: TypeId,
    root_node: usize,
    nodes: Vec<AggNode>,
    leaf_nodes: Vec<usize>,
    flat_fields: Vec<FlatField>,
    agg_size: Option<u64>,
    offset_to_field: Option<BTreeMap<u64, usize>>,
    has_partial_byte_int: bool,
    has_unpreserved_bytes: bool,
}

enum CandKind {
    Agg(AggLayout),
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
    AggNode(usize),
    ByteOff(u64),
}

enum MemcpyPlan {
    SelfNoop(usize),
    Decomp {
        dst_ci: Option<usize>,
        src_ci: Option<usize>,
        dst: ValueId,
        src: ValueId,
    },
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

#[allow(clippy::too_many_arguments)]
fn flatten_agg_node(
    types: &SsaTypeTable,
    target: Option<&TargetSpec>,
    abi_layouts: &BTreeMap<TypeId, TypeLayout>,
    ty: TypeId,
    base_off: Option<u64>,
    depth: usize,
    path: &mut Vec<u32>,
    nodes: &mut Vec<AggNode>,
    leaf_nodes: &mut Vec<usize>,
    flat_fields: &mut Vec<FlatField>,
    layout_ok: &mut bool,
    has_unpreserved_bytes: &mut bool,
) -> Option<usize> {
    if is_scalar(types, ty) {
        if flat_fields.len() >= MAX_SROA_FIELDS {
            return None;
        }
        if let Some(t) = target {
            if types.size_of(t, ty).is_none_or(|sz| sz == 0) {
                *layout_ok = false;
            }
        }
        if matches!(types.get(ty), Some(SsaType::Float(FloatKind::F80)))
            || types
                .int_bits(ty)
                .is_some_and(|b| !matches!(b, 8 | 16 | 32 | 64 | 128))
        {
            *has_unpreserved_bytes = true;
        }
        let leaf_idx = flat_fields.len();
        flat_fields.push(FlatField {
            offset: base_off,
            ty,
            path: path.clone(),
        });
        let node_idx = nodes.len();
        nodes.push(AggNode::Scalar {
            leaf_idx,
            ty,
            offset: base_off,
        });
        leaf_nodes.push(node_idx);
        return Some(node_idx);
    }
    if depth >= MAX_SROA_DEPTH {
        return None;
    }
    match types.get(ty)? {
        SsaType::Struct { fields, .. } => {
            if fields.is_empty() {
                return None;
            }
            let struct_size = target.and_then(|t| types.size_of(t, ty));
            if target.is_some() && struct_size.is_none() {
                return None;
            }
            let abi = abi_layouts.get(&ty);
            if let (Some(sz), Some(l)) = (struct_size, abi) {
                if l.size != sz || l.fields.len() != fields.len() {
                    if depth > 0 {
                        return None;
                    }
                    *layout_ok = false;
                }
            }
            let mut prev_end = 0_u64;
            let mut children = Vec::with_capacity(fields.len());
            for (fi, &fty) in fields.iter().enumerate() {
                let child_off = if let Some(t) = target {
                    let sz = struct_size?;
                    let off = types.field_offset(t, ty, fi)?;
                    let fsz = types.size_of(t, fty)?;
                    let end = off.checked_add(fsz)?;
                    if fsz == 0 || off < prev_end || end > sz {
                        return None;
                    }
                    if off > prev_end {
                        *has_unpreserved_bytes = true;
                    }
                    if let Some(l) = abi {
                        if l.fields.len() != fields.len()
                            || l.fields[fi].offset != off
                            || l.fields[fi].size != fsz
                        {
                            if depth > 0 {
                                return None;
                            }
                            *layout_ok = false;
                        }
                    }
                    prev_end = end;
                    base_off.and_then(|b| b.checked_add(off))
                } else {
                    None
                };
                path.push(fi as u32);
                let child = flatten_agg_node(
                    types,
                    target,
                    abi_layouts,
                    fty,
                    child_off,
                    depth + 1,
                    path,
                    nodes,
                    leaf_nodes,
                    flat_fields,
                    layout_ok,
                    has_unpreserved_bytes,
                )?;
                path.pop();
                children.push(child);
            }
            if let Some(sz) = struct_size {
                if prev_end < sz {
                    *has_unpreserved_bytes = true;
                }
            }
            let node_idx = nodes.len();
            nodes.push(AggNode::Struct {
                ty,
                offset: base_off,
                children,
            });
            Some(node_idx)
        }
        SsaType::Array { elem, len } => {
            if !is_scalar(types, *elem) || !(1..=MAX_SCALAR_ARRAY_LEN).contains(len) {
                return None;
            }
            let elem_sz = if let Some(t) = target {
                let es = types.size_of(t, *elem)?;
                let arr_sz = types.size_of(t, ty)?;
                if es == 0 || es.checked_mul(*len) != Some(arr_sz) {
                    return None;
                }
                if let Some(l) = abi_layouts.get(&ty) {
                    if l.size != arr_sz {
                        return None;
                    }
                }
                Some(es)
            } else {
                None
            };
            let mut children = Vec::with_capacity(*len as usize);
            for i in 0..*len {
                let child_off = elem_sz
                    .and_then(|es| es.checked_mul(i))
                    .and_then(|d| base_off.and_then(|b| b.checked_add(d)));
                path.push(i as u32);
                let child = flatten_agg_node(
                    types,
                    target,
                    abi_layouts,
                    *elem,
                    child_off,
                    depth + 1,
                    path,
                    nodes,
                    leaf_nodes,
                    flat_fields,
                    layout_ok,
                    has_unpreserved_bytes,
                )?;
                path.pop();
                children.push(child);
            }
            let node_idx = nodes.len();
            nodes.push(AggNode::Array {
                ty,
                elem: *elem,
                offset: base_off,
                children,
            });
            Some(node_idx)
        }
        _ => None,
    }
}

fn build_agg_layout(
    types: &SsaTypeTable,
    target: Option<&TargetSpec>,
    abi_layouts: &BTreeMap<TypeId, TypeLayout>,
    root_ty: TypeId,
) -> Option<AggLayout> {
    let eligible_root = match types.get(root_ty)? {
        SsaType::Struct { fields, .. } => !fields.is_empty(),
        SsaType::Array { elem, len } => {
            *elem != SsaTypeTable::I8
                && is_scalar(types, *elem)
                && (1..=MAX_SCALAR_ARRAY_LEN).contains(len)
        }
        _ => false,
    };
    if !eligible_root {
        return None;
    }
    let agg_size = target.and_then(|t| types.size_of(t, root_ty));
    let mut nodes = Vec::new();
    let mut leaf_nodes = Vec::new();
    let mut flat_fields = Vec::new();
    let mut path = Vec::new();
    let mut layout_ok = target.is_some();
    let mut has_unpreserved_bytes = target.is_none();
    let root_node = flatten_agg_node(
        types,
        target,
        abi_layouts,
        root_ty,
        target.map(|_| 0_u64),
        0,
        &mut path,
        &mut nodes,
        &mut leaf_nodes,
        &mut flat_fields,
        &mut layout_ok,
        &mut has_unpreserved_bytes,
    )?;
    if flat_fields.is_empty() {
        return None;
    }
    let offset_to_field = if layout_ok {
        let mut map = BTreeMap::new();
        for (li, ff) in flat_fields.iter().enumerate() {
            let off = ff.offset?;
            map.insert(off, li);
        }
        Some(map)
    } else {
        None
    };
    if let (Some(t), Some(total)) = (target, agg_size) {
        let mut cov = 0_u64;
        for ff in &flat_fields {
            match (ff.offset, types.size_of(t, ff.ty)) {
                (Some(off), Some(fsz)) if off == cov => match off.checked_add(fsz) {
                    Some(end) => cov = end,
                    None => {
                        has_unpreserved_bytes = true;
                        break;
                    }
                },
                _ => {
                    has_unpreserved_bytes = true;
                    break;
                }
            }
        }
        if cov != total {
            has_unpreserved_bytes = true;
        }
    }
    let has_partial_byte_int = flat_fields
        .iter()
        .any(|ff| types.int_bits(ff.ty).is_some_and(|b| b % 8 != 0));
    Some(AggLayout {
        root_ty,
        root_node,
        nodes,
        leaf_nodes,
        flat_fields,
        agg_size,
        offset_to_field,
        has_partial_byte_int,
        has_unpreserved_bytes,
    })
}

fn resolve_agg_gep(
    layout: &AggLayout,
    cur_node: usize,
    base_val: ValueId,
    base_ty: TypeId,
    indices: &[GepIndex],
    consts: &BTreeMap<ValueId, (TypeId, u128)>,
    types: &SsaTypeTable,
) -> Option<usize> {
    if indices.is_empty() {
        return None;
    }
    if base_ty == SsaTypeTable::I8 {
        let [GepIndex::Elem(off_v)] = indices else {
            return None;
        };
        if *off_v == base_val {
            return None;
        }
        let delta = signed_const_int_u64(*off_v, consts, types)?;
        let node_off = layout.nodes[cur_node].offset()?;
        let abs_off = node_off.checked_add(delta)?;
        let leaf_idx = *layout.offset_to_field.as_ref()?.get(&abs_off)?;
        return Some(layout.leaf_nodes[leaf_idx]);
    }
    let mut cur = cur_node;
    let mut idx_pos = 0_usize;
    match &layout.nodes[cur] {
        AggNode::Struct { ty, .. } if base_ty == *ty => {
            if let Some(GepIndex::Elem(zv)) = indices.first() {
                if *zv != base_val && is_const_zero(*zv, consts, types) {
                    idx_pos = 1;
                } else {
                    return None;
                }
            }
        }
        AggNode::Array {
            ty, elem, children, ..
        } => {
            if base_ty == *ty {
                if let Some(GepIndex::Elem(zv)) = indices.first() {
                    if *zv != base_val && is_const_zero(*zv, consts, types) {
                        idx_pos = 1;
                    } else {
                        return None;
                    }
                } else {
                    return None;
                }
            } else if base_ty == *elem {
                let [GepIndex::Elem(iv)] = indices else {
                    return None;
                };
                if *iv == base_val {
                    return None;
                }
                let i = usize::try_from(signed_const_int_u64(*iv, consts, types)?).ok()?;
                return children.get(i).copied();
            } else {
                return None;
            }
        }
        AggNode::Scalar { ty, .. } if base_ty == *ty => {
            let [GepIndex::Elem(zv)] = indices else {
                return None;
            };
            return (*zv != base_val && is_const_zero(*zv, consts, types)).then_some(cur);
        }
        _ => return None,
    }
    for gidx in &indices[idx_pos..] {
        match (gidx, &layout.nodes[cur]) {
            (GepIndex::Field(fi), AggNode::Struct { children, .. }) => {
                cur = *children.get(*fi as usize)?;
            }
            (GepIndex::Elem(iv), AggNode::Array { children, .. }) => {
                if *iv == base_val {
                    return None;
                }
                let i = usize::try_from(signed_const_int_u64(*iv, consts, types)?).ok()?;
                cur = *children.get(i)?;
            }
            _ => return None,
        }
    }
    Some(cur)
}

fn first_leaf_of_node(layout: &AggLayout, node_idx: usize) -> Option<usize> {
    match layout.nodes[node_idx] {
        AggNode::Scalar { leaf_idx, .. } => Some(leaf_idx),
        AggNode::Struct { offset, .. } | AggNode::Array { offset, .. } => {
            let off = offset?;
            let leaf_idx = *layout.offset_to_field.as_ref()?.get(&off)?;
            Some(leaf_idx)
        }
    }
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

fn emit_byte_offset_ptr(
    func: &mut SsaFunction,
    bb: BlockId,
    base: ValueId,
    off: u64,
    node: &InstNode,
    out: &mut Vec<InstNode>,
) -> ValueId {
    if off == 0 {
        return base;
    }
    let off_v = alloc_inst_val(func, SsaTypeTable::I64, bb);
    out.push(InstNode {
        inst: Inst::ConstInt {
            ty: SsaTypeTable::I64,
            value: u128::from(off),
        },
        result: off_v,
        result_ty: SsaTypeTable::I64,
        span: node.span.clone(),
        debug_loc: node.debug_loc.clone(),
    });
    let gep_v = alloc_inst_val(func, SsaTypeTable::PTR, bb);
    out.push(InstNode {
        inst: Inst::Gep {
            base,
            base_ty: SsaTypeTable::I8,
            indices: vec![GepIndex::Elem(off_v)],
        },
        result: gep_v,
        result_ty: SsaTypeTable::PTR,
        span: node.span.clone(),
        debug_loc: node.debug_loc.clone(),
    });
    gep_v
}

#[allow(clippy::too_many_arguments)]
fn emit_memcpy_decomp(
    func: &mut SsaFunction,
    bb: BlockId,
    node: &InstNode,
    flat_fields: &[FlatField],
    dst: ValueId,
    src: ValueId,
    dst_slots: Option<&[(TypeId, ValueId)]>,
    src_slots: Option<&[(TypeId, ValueId)]>,
    out: &mut Vec<InstNode>,
) {
    for (fi, ff) in flat_fields.iter().enumerate() {
        let off = ff.offset.expect("memcpy decomp requires concrete offsets");
        let (src_ptr, src_align) = if let Some(slots) = src_slots {
            (slots[fi].1, 0)
        } else {
            (emit_byte_offset_ptr(func, bb, src, off, node, out), 1)
        };
        let lv = alloc_inst_val(func, ff.ty, bb);
        out.push(InstNode {
            inst: Inst::Load {
                ptr: src_ptr,
                ty: ff.ty,
                align: src_align,
                volatile: false,
                atomic: None,
            },
            result: lv,
            result_ty: ff.ty,
            span: node.span.clone(),
            debug_loc: node.debug_loc.clone(),
        });
        let (dst_ptr, dst_align) = if let Some(slots) = dst_slots {
            (slots[fi].1, 0)
        } else {
            (emit_byte_offset_ptr(func, bb, dst, off, node, out), 1)
        };
        let st_v = alloc_inst_val(func, SsaTypeTable::VOID, bb);
        out.push(InstNode {
            inst: Inst::Store {
                ptr: dst_ptr,
                val: lv,
                align: dst_align,
                volatile: false,
                atomic: None,
            },
            result: st_v,
            result_ty: SsaTypeTable::VOID,
            span: node.span.clone(),
            debug_loc: node.debug_loc.clone(),
        });
    }
}

fn agg_supports_memcpy(
    cand: &SroaCandidate,
    len: ValueId,
    consts: &BTreeMap<ValueId, (TypeId, u128)>,
    types: &SsaTypeTable,
) -> bool {
    let CandKind::Agg(layout) = &cand.kind else {
        return false;
    };
    layout.offset_to_field.is_some()
        && layout
            .agg_size
            .is_some_and(|sz| sz > 0 && const_matches_u64(len, sz, consts, types))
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
        let kind = if let Some(SsaType::Array {
            elem: SsaTypeTable::I8,
            len,
        }) = types.get(ty)
        {
            if target.is_some()
                && (1..=MAX_BYTE_ARRAY_LEN).contains(len)
                && abi_layouts.get(&ty).is_none_or(|l| l.size == *len)
            {
                CandKind::ByteArray {
                    len: *len,
                    slices: BTreeMap::new(),
                }
            } else {
                continue;
            }
        } else if let Some(layout) = build_agg_layout(types, target, abi_layouts, ty) {
            CandKind::Agg(layout)
        } else {
            continue;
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
    let mut memcpy_ops: BTreeMap<(BlockId, usize), MemcpyPlan> = BTreeMap::new();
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
                        CandKind::Agg(layout) => {
                            if let Some(nidx) = resolve_agg_gep(
                                layout,
                                layout.root_node,
                                *base,
                                *base_ty,
                                indices,
                                &consts,
                                types,
                            ) {
                                if matches!(layout.nodes[nidx], AggNode::Scalar { .. }) {
                                    cands[ci].has_use = true;
                                }
                                gep_map.insert(node.result, (ci, AccessSlot::AggNode(nidx)));
                                gep_defs.insert((bb, idx), ci);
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
                            CandKind::Agg(layout) => {
                                if let Some(li) = first_leaf_of_node(layout, layout.root_node) {
                                    if *load_ty == layout.flat_fields[li].ty {
                                        let nidx = layout.leaf_nodes[li];
                                        cands[ci].has_use = true;
                                        direct_ops
                                            .insert((bb, idx), (ci, AccessSlot::AggNode(nidx)));
                                    } else {
                                        cands[ci].eligible = false;
                                    }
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
                            CandKind::Agg(layout) => {
                                if vty == Some(layout.root_ty) {
                                    cands[ci].has_use = true;
                                    whole_stores.insert((bb, idx), ci);
                                } else if let Some(li) =
                                    first_leaf_of_node(layout, layout.root_node)
                                {
                                    if vty == Some(layout.flat_fields[li].ty) {
                                        let nidx = layout.leaf_nodes[li];
                                        cands[ci].has_use = true;
                                        direct_ops
                                            .insert((bb, idx), (ci, AccessSlot::AggNode(nidx)));
                                    } else {
                                        cands[ci].eligible = false;
                                    }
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
                        CandKind::Agg(layout) => {
                            layout.offset_to_field.as_ref().and(layout.agg_size)
                        }
                        CandKind::ByteArray { len, .. } => Some(*len),
                    };
                    let exact_zero_len = expected_size.is_some_and(|sz| {
                        is_const_zero(*val, &consts, types)
                            && const_matches_u64(*len, sz, &consts, types)
                    });
                    if !*volatile && exact_zero_len && val != dst && len != dst {
                        if matches!(cands[ci].kind, CandKind::Agg(_)) {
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
                Inst::Memcpy {
                    dst,
                    src,
                    len,
                    volatile,
                    ..
                } if cand_map.contains_key(dst) || cand_map.contains_key(src) => {
                    let dst_ci = cand_map.get(dst).copied();
                    let src_ci = cand_map.get(src).copied();
                    if let Some(&lci) = cand_map.get(len) {
                        cands[lci].eligible = false;
                    }
                    if dst == src {
                        let ci = dst_ci.expect("dst in cand_map");
                        if !*volatile
                            && len != dst
                            && agg_supports_memcpy(&cands[ci], *len, &consts, types)
                        {
                            cands[ci].has_use = true;
                            memcpy_ops.insert((bb, idx), MemcpyPlan::SelfNoop(ci));
                        } else {
                            cands[ci].eligible = false;
                        }
                    } else {
                        let ok_len_arg = len != dst && len != src && !cand_map.contains_key(len);
                        let ok = !*volatile
                            && ok_len_arg
                            && match (dst_ci, src_ci) {
                                (Some(dci), Some(sci)) => {
                                    if agg_supports_memcpy(&cands[dci], *len, &consts, types)
                                        && agg_supports_memcpy(&cands[sci], *len, &consts, types)
                                    {
                                        let (CandKind::Agg(dl), CandKind::Agg(sl)) =
                                            (&cands[dci].kind, &cands[sci].kind)
                                        else {
                                            unreachable!("agg_supports_memcpy checked Agg");
                                        };
                                        dl.flat_fields.len() == sl.flat_fields.len()
                                            && dl
                                                .flat_fields
                                                .iter()
                                                .zip(&sl.flat_fields)
                                                .all(|(a, b)| a.offset == b.offset && a.ty == b.ty)
                                    } else {
                                        false
                                    }
                                }
                                (Some(dci), None) => {
                                    agg_supports_memcpy(&cands[dci], *len, &consts, types)
                                        && matches!(
                                            &cands[dci].kind,
                                            CandKind::Agg(l)
                                                if !l.has_unpreserved_bytes
                                                    && !l.has_partial_byte_int
                                        )
                                }
                                (None, Some(sci)) => {
                                    agg_supports_memcpy(&cands[sci], *len, &consts, types)
                                        && matches!(
                                            &cands[sci].kind,
                                            CandKind::Agg(l)
                                                if !l.has_unpreserved_bytes
                                                    && !l.has_partial_byte_int
                                        )
                                }
                                (None, None) => false,
                            };
                        if ok {
                            if let Some(dci) = dst_ci {
                                cands[dci].has_use = true;
                            }
                            if let Some(sci) = src_ci {
                                cands[sci].has_use = true;
                            }
                            memcpy_ops.insert(
                                (bb, idx),
                                MemcpyPlan::Decomp {
                                    dst_ci,
                                    src_ci,
                                    dst: *dst,
                                    src: *src,
                                },
                            );
                        } else {
                            if let Some(dci) = dst_ci {
                                cands[dci].eligible = false;
                            }
                            if let Some(sci) = src_ci {
                                cands[sci].eligible = false;
                            }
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

    // Pass B1: propagate chained GEPs through nested aggregates to fixed point.
    if !gep_map.is_empty() {
        for _ in 0..=(MAX_SROA_DEPTH + 4) {
            let mut grew = false;
            for (raw_bb, block) in func.blocks.iter() {
                let bb = BlockId(raw_bb);
                for (idx, node) in block.insts.iter().enumerate() {
                    if gep_defs.contains_key(&(bb, idx)) {
                        continue;
                    }
                    if let Inst::Gep {
                        base,
                        base_ty,
                        indices,
                    } = &node.inst
                    {
                        if let Some(&(ci, slot)) = gep_map.get(base) {
                            match (slot, &cands[ci].kind) {
                                (AccessSlot::AggNode(nidx), CandKind::Agg(layout)) => {
                                    if let Some(child_nidx) = resolve_agg_gep(
                                        layout, nidx, *base, *base_ty, indices, &consts, types,
                                    ) {
                                        if matches!(
                                            layout.nodes[child_nidx],
                                            AggNode::Scalar { .. }
                                        ) {
                                            cands[ci].has_use = true;
                                        }
                                        gep_map.insert(
                                            node.result,
                                            (ci, AccessSlot::AggNode(child_nidx)),
                                        );
                                        gep_defs.insert((bb, idx), ci);
                                        grew = true;
                                    } else {
                                        cands[ci].eligible = false;
                                    }
                                }
                                _ => {
                                    cands[ci].eligible = false;
                                }
                            }
                            for gidx in indices {
                                if let GepIndex::Elem(v) = gidx {
                                    if let Some(&oci) = cand_map.get(v) {
                                        cands[oci].eligible = false;
                                    }
                                    if let Some(&(oci, _)) = gep_map.get(v) {
                                        cands[oci].eligible = false;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if !grew {
                break;
            }
        }

        // Pass B2: validate every non-GEP use of derived GEPs across all blocks & terminators.
        for (raw_bb, block) in func.blocks.iter() {
            let bb = BlockId(raw_bb);
            for (idx, node) in block.insts.iter().enumerate() {
                if gep_defs.contains_key(&(bb, idx)) {
                    continue;
                }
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
                                AccessSlot::AggNode(nidx) => {
                                    let CandKind::Agg(layout) = &cands[ci].kind else {
                                        unreachable!("AggNode slot belongs to Agg");
                                    };
                                    if let Some(li) = first_leaf_of_node(layout, nidx) {
                                        if *load_ty == layout.flat_fields[li].ty {
                                            let leaf_nidx = layout.leaf_nodes[li];
                                            cands[ci].has_use = true;
                                            direct_ops.insert(
                                                (bb, idx),
                                                (ci, AccessSlot::AggNode(leaf_nidx)),
                                            );
                                        } else {
                                            cands[ci].eligible = false;
                                        }
                                    } else {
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
                                AccessSlot::AggNode(nidx) => {
                                    let CandKind::Agg(layout) = &cands[ci].kind else {
                                        unreachable!("AggNode slot belongs to Agg");
                                    };
                                    if let Some(li) = first_leaf_of_node(layout, nidx) {
                                        if vty == Some(layout.flat_fields[li].ty) {
                                            let leaf_nidx = layout.leaf_nodes[li];
                                            cands[ci].has_use = true;
                                            direct_ops.insert(
                                                (bb, idx),
                                                (ci, AccessSlot::AggNode(leaf_nidx)),
                                            );
                                        } else {
                                            cands[ci].eligible = false;
                                        }
                                    } else {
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

    // If a cand<->cand Memcpy becomes one-sided (only one side survives) and holds unpreserved
    // padding/F80/unwritten-padding bytes or partial-byte integers, deactivate the surviving side
    // conservatively so raw byte bits stay exact.
    loop {
        let mut dropped = false;
        for plan in memcpy_ops.values() {
            if let MemcpyPlan::Decomp {
                dst_ci: Some(dci),
                src_ci: Some(sci),
                ..
            } = *plan
            {
                let d_ok = cands[dci].eligible;
                let s_ok = cands[sci].eligible;
                if d_ok != s_ok {
                    let active_ci = if d_ok { dci } else { sci };
                    if matches!(
                        &cands[active_ci].kind,
                        CandKind::Agg(l) if l.has_unpreserved_bytes || l.has_partial_byte_int
                    ) {
                        cands[active_ci].eligible = false;
                        dropped = true;
                    }
                }
            }
        }
        if !dropped {
            break;
        }
    }

    let mut active_allocas: BTreeMap<ValueId, usize> = BTreeMap::new();
    for (ci, cand) in cands.iter().enumerate() {
        if !cand.eligible {
            continue;
        }
        let ok = match &cand.kind {
            CandKind::Agg(_) => cand.has_use,
            CandKind::ByteArray { len, slices } => slices_are_disjoint(*len, slices),
        };
        if ok {
            active_allocas.insert(cand.alloca_val, ci);
        }
    }
    if active_allocas.is_empty() {
        return false;
    }

    // Allocate replacement scalar slot ValueIds deterministically (flat field order or offset order).
    let mut slot_defs: Vec<Vec<(TypeId, ValueId)>> = vec![Vec::new(); cands.len()];
    let mut byte_slot_idx: BTreeMap<(usize, u64), usize> = BTreeMap::new();
    for (ci, cand) in cands.iter().enumerate() {
        if !active_allocas.contains_key(&cand.alloca_val) {
            continue;
        }
        match &cand.kind {
            CandKind::Agg(layout) => {
                let mut slots = Vec::with_capacity(layout.flat_fields.len());
                for ff in &layout.flat_fields {
                    slots.push((ff.ty, alloc_inst_val(func, SsaTypeTable::PTR, entry_bb)));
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
            AccessSlot::AggNode(nidx) => {
                let CandKind::Agg(layout) = &cands[ci].kind else {
                    unreachable!("AggNode slot belongs to Agg");
                };
                let AggNode::Scalar { leaf_idx, .. } = layout.nodes[nidx] else {
                    unreachable!("Load/Store slot must resolve to Scalar node");
                };
                slot_defs[ci][leaf_idx].1
            }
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
                    let CandKind::Agg(layout) = &cands[ci].kind else {
                        unreachable!("whole_stores belongs to Agg");
                    };
                    let agg_ty = layout.root_ty;
                    let slots = slot_defs[ci].clone();
                    for (fi, (fty, slot_ptr)) in slots.into_iter().enumerate() {
                        let ev_val = alloc_inst_val(func, fty, bb);
                        new_insts.push(InstNode {
                            inst: Inst::ExtractValue {
                                agg: val,
                                agg_ty,
                                indices: layout.flat_fields[fi].path.clone(),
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
            if let Some(plan) = memcpy_ops.get(&(bb, idx)) {
                match *plan {
                    MemcpyPlan::SelfNoop(ci) if active_cands.contains(&ci) => continue,
                    MemcpyPlan::Decomp {
                        dst_ci,
                        src_ci,
                        dst,
                        src,
                    } => {
                        let dst_act = dst_ci.filter(|c| active_cands.contains(c));
                        let src_act = src_ci.filter(|c| active_cands.contains(c));
                        if dst_act.is_some() || src_act.is_some() {
                            let layout_ci = dst_act.or(src_act).expect("one side active");
                            let CandKind::Agg(layout) = &cands[layout_ci].kind else {
                                unreachable!("memcpy decomp belongs to Agg");
                            };
                            debug_assert!(
                                (dst_act.is_some() && src_act.is_some())
                                    || (!layout.has_unpreserved_bytes
                                        && !layout.has_partial_byte_int)
                            );
                            let dst_slots = dst_act.map(|c| slot_defs[c].as_slice());
                            let src_slots = src_act.map(|c| slot_defs[c].as_slice());
                            emit_memcpy_decomp(
                                func,
                                bb,
                                &node,
                                &layout.flat_fields,
                                dst,
                                src,
                                dst_slots,
                                src_slots,
                                &mut new_insts,
                            );
                            continue;
                        }
                    }
                    _ => {}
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
