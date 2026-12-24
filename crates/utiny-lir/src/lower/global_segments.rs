//! r18-c88: segmentation of the bind-all-first synthetic global initializer.
//!
//! `global_init_chunk_fn` binds every owned cell up front so cyclic/forward
//! initializers can name a later cell, then emits one idempotent
//! `GlobalCell` + `StoreLocal` pair per cell before that cell's initializer.
//! The legacy layout (binding triple, initializer, optional `MarkReadonly`
//! trailer contiguous per cell) can no longer classify const cells: with all
//! bindings hoisted, every prefix run lacked the trailer and only the last
//! cell looked const. Parse the delimited layout into its owned names and one
//! replay batch: all owned bindings followed by the const initializer runs.
//!
//! r18-c89: constness is the cell's own trailer, not any `MarkReadonly` in
//! its group. A string-literal initializer marks its private backing buffer
//! readonly (`LoadLocal(temp); MarkReadonly { ptr_ty: buffer_ptr }`), which
//! says nothing about whether the `const char *`/`char *` cell itself is
//! const. Only `LoadLocal(cell_slot); MarkReadonly { ptr_ty: cell_ptr_ty }`
//! emitted for `gv.quals.is_const` classifies the cell.
//!
//! r18-c94: a non-const group is a safe literal cell only when it contains a
//! literal `MarkReadonly`, no `GlobalCell`/function/frame address, and the
//! cell's own binding slot is loaded exactly once (the destination pointer).
//! Self-references and initializers naming another global cell are unsafe.
//!
//! r18-c95: safe literal groups reject every stack/frame/return address
//! producer (`StackAllocAt`, `FrameAddr`, `ReturnAddr`) and record bounded
//! literal/array lengths from their `MakeArray` instructions.

use std::collections::{BTreeMap, BTreeSet};

use super::global_replay_shape::{SafeShape, safe_shape};
use super::*;

pub(super) struct ParsedInit {
    pub(super) owned_names: Vec<String>,
    pub(super) mutable_names: Vec<String>,
    pub(super) safe_shapes: BTreeMap<String, SafeShape>,
    bindings: Vec<InstructionV2>,
    slot_names: BTreeMap<usize, String>,
    /// Per cell: name, const-trailer classification, safe-literal replay
    /// classification, initializer group instructions.
    pub(super) groups: Vec<(String, bool, bool, Vec<InstructionV2>)>,
}

impl ParsedInit {
    /// One replay batch: all owned bindings plus every const group and every
    /// mutable group explicitly allowed to replay into the entry function.
    pub(super) fn replay_batch(&self, replay: &BTreeSet<String>) -> Option<Vec<InstructionV2>> {
        let mut batch = Vec::new();
        let mut any = false;
        for (name, is_const, _, group) in &self.groups {
            if *is_const || replay.contains(name) {
                if !any {
                    batch.extend(self.bindings.iter().cloned());
                    any = true;
                }
                batch.extend(group.iter().cloned());
            }
        }
        if any { Some(batch) } else { None }
    }

    /// First stack/frame/return address producer among the const groups.
    pub(super) fn const_frame_addr(&self) -> Option<&'static str> {
        self.groups.iter().find_map(|group| {
            let (_, is_const, _, insts) = group;
            if *is_const {
                frame_addr_producer(insts)
            } else {
                None
            }
        })
    }

    /// First mutable cell named by any const group's initializer, directly
    /// (binding-slot load / `GlobalCell`) or through another cell's group.
    pub(super) fn const_mutable_ref(&self, mutable: &BTreeSet<String>) -> Option<String> {
        for (_, is_const, _, group) in &self.groups {
            if !*is_const {
                continue;
            }
            for inst in group {
                match inst {
                    InstructionV2::GlobalCell { name, .. } if mutable.contains(name) => {
                        return Some(name.clone());
                    }
                    InstructionV2::LoadLocal(slot) => {
                        if let Some(name) = self.slot_names.get(slot)
                            && mutable.contains(name)
                        {
                            return Some(name.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
        None
    }
}

/// True when `insts` carries the cell's own const trailer immediately before
/// its group ends: `LoadLocal(slot)` followed by `MarkReadonly` for the exact
/// cell pointer type. Trailing `Local` declarations cannot separate the two.
pub(super) fn has_const_trailer(insts: &[InstructionV2], slot: usize, cell_ptr_ty: TypeId) -> bool {
    let mut tail = insts;
    while let Some(InstructionV2::Local(..)) = tail.last() {
        tail = &tail[..tail.len() - 1];
    }
    let Some((last, before)) = tail.split_last() else {
        return false;
    };
    matches!(before.last(), Some(InstructionV2::LoadLocal(s)) if *s == slot)
        && matches!(last, InstructionV2::MarkReadonly { ptr_ty } if *ptr_ty == cell_ptr_ty)
}

/// A pure string-literal initializer group for `own_slot`: it contains a
/// literal `MarkReadonly`, no global/function/frame address producer, and the
/// only binding-slot access is the single destination `LoadLocal(own_slot)`.
/// A self-reference (second own-slot load or any binding-slot store) or a
/// reference to another global's binding slot rejects the group.
fn group_is_safe_literal(
    group: &[InstructionV2],
    own_slot: usize,
    slot_names: &BTreeMap<usize, String>,
) -> bool {
    if !group
        .iter()
        .any(|inst| matches!(inst, InstructionV2::MarkReadonly { .. }))
    {
        return false;
    }
    let mut own_loads = 0usize;
    for inst in group {
        match inst {
            InstructionV2::GlobalCell { .. }
            | InstructionV2::ConstFunc { .. }
            | InstructionV2::StackAllocAt { .. }
            | InstructionV2::FrameAddr { .. }
            | InstructionV2::ReturnAddr { .. } => return false,
            InstructionV2::LoadLocal(slot) if slot_names.contains_key(slot) => {
                if *slot != own_slot {
                    return false;
                }
                own_loads += 1;
            }
            InstructionV2::StoreLocal(slot) if slot_names.contains_key(slot) => return false,
            _ => {}
        }
    }
    own_loads == 1
}

pub(super) fn parse_bind_all_first(
    insts: &[InstructionV2],
    table: &TypeTable,
) -> Option<ParsedInit> {
    let mut bindings: Vec<Vec<InstructionV2>> = Vec::new();
    let mut owned_names: Vec<String> = Vec::new();
    let mut slot_names: BTreeMap<usize, String> = BTreeMap::new();
    let mut pos = 0usize;
    while let (
        Some(InstructionV2::Local(slot, _)),
        Some(InstructionV2::GlobalCell { name, .. }),
        Some(InstructionV2::StoreLocal(store)),
    ) = (insts.get(pos), insts.get(pos + 1), insts.get(pos + 2))
    {
        if slot != store {
            break;
        }
        bindings.push(insts[pos..pos + 3].to_vec());
        owned_names.push(name.clone());
        slot_names.insert(*slot, name.clone());
        pos += 3;
    }
    if bindings.is_empty() {
        return None;
    }
    let is_delimiter = |i: usize| {
        matches!(
            (insts.get(i), insts.get(i + 1)),
            (Some(InstructionV2::GlobalCell { name, .. }), Some(InstructionV2::StoreLocal(s)))
                if slot_names.get(s) == Some(name)
        )
    };
    if !is_delimiter(pos) {
        return None;
    }
    let mut groups: Vec<(String, usize, TypeId, Vec<InstructionV2>)> = Vec::new();
    let mut i = pos;
    while i < insts.len() {
        if is_delimiter(i) {
            let Some(InstructionV2::GlobalCell { name, ptr_ty, .. }) = insts.get(i) else {
                unreachable!("delimiter checked a GlobalCell")
            };
            let Some(InstructionV2::StoreLocal(slot)) = insts.get(i + 1) else {
                unreachable!("delimiter checked a StoreLocal")
            };
            groups.push((name.clone(), *slot, *ptr_ty, Vec::new()));
            i += 2;
            continue;
        }
        let group = groups.last_mut()?;
        group.3.push(insts[i].clone());
        i += 1;
    }
    let mut group_entries: Vec<(String, bool, bool, Vec<InstructionV2>)> = Vec::new();
    let mut mutable_names: Vec<String> = Vec::new();
    let mut safe_shapes: BTreeMap<String, SafeShape> = BTreeMap::new();
    for (name, slot, ptr_ty, group) in groups {
        let is_const = has_const_trailer(&group, slot, ptr_ty);
        let shape = if !is_const && group_is_safe_literal(&group, slot, &slot_names) {
            safe_shape(&group, ptr_ty, table)
        } else {
            None
        };
        let safe_literal = shape.is_some();
        if let Some(shape) = shape {
            safe_shapes.insert(name.clone(), shape);
        }
        if !is_const {
            mutable_names.push(name.clone());
        }
        group_entries.push((name, is_const, safe_literal, group));
    }
    let mut flat_bindings = Vec::new();
    for triple in &bindings {
        flat_bindings.extend(triple.iter().cloned());
    }
    Some(ParsedInit {
        owned_names,
        mutable_names,
        safe_shapes,
        bindings: flat_bindings,
        slot_names,
        groups: group_entries,
    })
}

pub(super) fn frame_addr_producer(insts: &[InstructionV2]) -> Option<&'static str> {
    insts.iter().find_map(|inst| match inst {
        InstructionV2::StackAllocAt { .. } => Some("StackAllocAt"),
        InstructionV2::FrameAddr { .. } => Some("FrameAddr"),
        InstructionV2::ReturnAddr { .. } => Some("ReturnAddr"),
        _ => None,
    })
}

/// First stack/frame/return address producer in a legacy const segment.
pub(super) fn raw_const_frame_addr(segments: &[Vec<InstructionV2>]) -> Option<&'static str> {
    segments.iter().find_map(|seg| frame_addr_producer(seg))
}

/// First mutable cell named by a legacy const segment's `GlobalCell` or by a
/// `LoadLocal` of the segment's own binding slot (declared by the leading
/// `Local`/`GlobalCell`/`StoreLocal` triple).
pub(super) fn raw_const_mutable_ref(
    segments: &[Vec<InstructionV2>],
    mutable: &BTreeSet<String>,
) -> Option<String> {
    for seg in segments {
        let own = match (seg.first(), seg.get(1), seg.get(2)) {
            (
                Some(InstructionV2::Local(slot, _)),
                Some(InstructionV2::GlobalCell { name, .. }),
                Some(InstructionV2::StoreLocal(store)),
            ) if slot == store => Some((*slot, name.as_str())),
            _ => None,
        };
        for inst in seg {
            if let InstructionV2::GlobalCell { name, .. } = inst
                && mutable.contains(name)
            {
                return Some(name.clone());
            }
            if let InstructionV2::LoadLocal(slot) = inst
                && let Some((own_slot, name)) = own
                && own_slot == *slot
                && mutable.contains(name)
            {
                return Some(name.to_owned());
            }
        }
    }
    None
}
