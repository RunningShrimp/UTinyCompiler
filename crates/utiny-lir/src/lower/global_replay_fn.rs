//! r18-c89: entry-only read-only replay decision for mutable file-scope cells.
//!
//! A file-scope pointer cell whose C object is not const (`const char *p`)
//! cannot be replayed safely across functions: each replay copy has its own
//! address and writes would be lost. The whole-program c11-emit route still
//! accepts a read-only string-pointer cell when it is referenced only by the
//! entry function and never written or escaped: the entry-only private copy
//! matches the single entry slot the VM uses, and the read-only whitelist
//! excludes stores and calls that could alias it. Every other mutable cell
//! stays rejected with E-LIR-UNSUPPORTED-INST.
//!
//! r18-c94: `global_replay_read_fn` replaces the c90-c92 taint analysis with a
//! narrow body/type-driven entry simulator: only direct scalar content reads
//! from pure-string-literal mutable cells are replayed into the entry.

use std::collections::{BTreeMap, BTreeSet};

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};

use super::global_replay_read_fn::{EntryReject, entry_is_read_only};
use super::global_replay_shape::SafeShape;
use super::support::unsupported_inst;

use super::*;

/// Returns the mutable cell names that may be replayed into the entry
/// function, or the first mutable cell that must stay rejected.
pub(super) fn plan_entry_replay(
    functions: &[FunctionIrV2],
    mutable_names: &BTreeSet<String>,
    safe_shapes: &BTreeMap<String, SafeShape>,
    init_indices: &[usize],
    table: &TypeTable,
) -> DiagnosticResult<BTreeSet<String>> {
    let entry_idx = functions
        .iter()
        .position(|f| f.name == "main")
        .or_else(|| {
            functions
                .iter()
                .enumerate()
                .find(|(idx, _)| !init_indices.contains(idx))
                .map(|(idx, _)| idx)
        })
        .unwrap_or(0);
    let mut entry_refs: BTreeSet<String> = BTreeSet::new();
    for (idx, f) in functions.iter().enumerate() {
        if init_indices.contains(&idx) {
            continue;
        }
        let refs = mutable_refs(f, mutable_names);
        if idx == entry_idx {
            if let Err(reason) =
                entry_is_read_only(f, mutable_names, safe_shapes, init_indices, table)
            {
                let name = match reason {
                    EntryReject::Cell(name) => name,
                    EntryReject::Shape => refs.iter().next().cloned().unwrap_or_default(),
                };
                if !name.is_empty() {
                    return Err(reject(&name));
                }
            }
            entry_refs = refs;
        } else if let Some(name) = refs.iter().next() {
            return Err(reject(name));
        }
    }
    let mut replay = BTreeSet::new();
    for name in entry_refs {
        if !safe_shapes.contains_key(&name) {
            return Err(reject(&name));
        }
        replay.insert(name);
    }
    Ok(replay)
}

pub(super) fn reject(name: &str) -> Box<Diagnostic> {
    unsupported_inst(format!(
        "mutable file-scope global cell \"{name}\" needs cross-function shared storage, which the per-function LIR lowering does not provide yet; the VM and native backends keep supporting it"
    ))
}

pub(super) fn reject_frame_addr(inst: &str) -> Box<Diagnostic> {
    unsupported_inst(format!(
        "const file-scope initializer replays a stack/frame address producer ({inst}) that has no static storage in the whole-program LIR lowering"
    ))
}

fn mutable_refs(f: &FunctionIrV2, mutable_names: &BTreeSet<String>) -> BTreeSet<String> {
    let mut refs = BTreeSet::new();
    for blk in &f.blocks {
        for inst in &blk.instructions {
            if let InstructionV2::GlobalCell { name, .. } = inst {
                if mutable_names.contains(name) {
                    refs.insert(name.clone());
                }
            }
        }
    }
    refs
}

pub(super) fn is_read_only_inst(inst: &InstructionV2, init_indices: &[usize]) -> bool {
    match inst {
        InstructionV2::Local(..)
        | InstructionV2::LoadLocal(..)
        | InstructionV2::StoreLocal(..)
        | InstructionV2::GlobalCell { .. }
        | InstructionV2::LoadPtrAt { .. }
        | InstructionV2::PtrAddAt { .. }
        | InstructionV2::IndexArrayAt { .. }
        | InstructionV2::ConstInt { .. }
        | InstructionV2::ConstFloat { .. }
        | InstructionV2::ConstBool(..)
        | InstructionV2::ConstNull(..)
        | InstructionV2::ConstUnit
        | InstructionV2::CastAt { .. }
        | InstructionV2::CompareAt { .. }
        | InstructionV2::IntOpAt { .. }
        | InstructionV2::FloatOpAt { .. }
        | InstructionV2::Drop => true,
        InstructionV2::CallDirect { function } => init_indices.contains(function),
        _ => false,
    }
}
