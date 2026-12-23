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

use std::collections::{BTreeMap, BTreeSet};

use super::*;

pub(super) struct ParsedInit {
    pub(super) owned_names: Vec<String>,
    pub(super) mutable_names: Vec<String>,
    pub(super) const_batch: Option<Vec<InstructionV2>>,
}

pub(super) fn parse_bind_all_first(insts: &[InstructionV2]) -> Option<ParsedInit> {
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
    let mut groups: Vec<(String, usize, Vec<InstructionV2>)> = Vec::new();
    let mut i = pos;
    while i < insts.len() {
        if is_delimiter(i) {
            let Some(InstructionV2::GlobalCell { name, .. }) = insts.get(i) else {
                unreachable!("delimiter checked a GlobalCell")
            };
            let Some(InstructionV2::StoreLocal(slot)) = insts.get(i + 1) else {
                unreachable!("delimiter checked a StoreLocal")
            };
            groups.push((name.clone(), *slot, Vec::new()));
            i += 2;
            continue;
        }
        let group = groups.last_mut()?;
        group.2.push(insts[i].clone());
        i += 1;
    }
    let mut const_names: BTreeSet<String> = BTreeSet::new();
    let mut const_groups: Vec<&[InstructionV2]> = Vec::new();
    for (name, _slot, group) in &groups {
        // Legacy parity: a string-literal initializer marks its private
        // backing buffer with MarkReadonly, which classified the whole
        // per-cell run const (a `const char *` cell is never written here).
        // Keep that classification for the delimited layout too; the trailer
        // of a const scalar/array is the same instruction.
        let is_const = group
            .iter()
            .any(|inst| matches!(inst, InstructionV2::MarkReadonly { .. }));
        if is_const {
            const_names.insert(name.clone());
            const_groups.push(group);
        }
    }
    let mutable_names = owned_names
        .iter()
        .filter(|name| !const_names.contains(*name))
        .cloned()
        .collect();
    let const_batch = if const_groups.is_empty() {
        None
    } else {
        let mut batch = Vec::new();
        for triple in &bindings {
            batch.extend(triple.iter().cloned());
        }
        for group in const_groups {
            batch.extend(group.iter().cloned());
        }
        Some(batch)
    };
    Some(ParsedInit {
        owned_names,
        mutable_names,
        const_batch,
    })
}
