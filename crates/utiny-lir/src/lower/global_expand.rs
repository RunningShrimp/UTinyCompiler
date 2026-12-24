//! Module-global expansion during LIR lowering (N-01c refactor, 2026-12-18,
//! moved out of `program.rs`): the const/mutable init-segment split, the
//! per-function const replay and the mutable-cell policy switch.

use std::collections::{BTreeMap, BTreeSet};

use utiny_core::diagnostic::DiagnosticResult;

use super::global_remap::{max_instruction_slot, max_used_slot, remap_segment};
use super::global_replay_shape::SafeShape;

use super::*;

/// The legacy per-cell run starts with its `Local(slot, cell_ptr_ty)` binding
/// declaration; only the cell's own tail trailer marks it const.
fn legacy_segment_is_const(seg: &[InstructionV2]) -> bool {
    let Some(InstructionV2::Local(slot, ptr_ty)) = seg.first() else {
        return false;
    };
    global_segments::has_const_trailer(seg, *slot, *ptr_ty)
}

/// N-01b (2026-12-18, AC-NATIVE-12): `Module` unlocks mutable file-scope
/// globals for the entry-less per-module emission (one module-level object per
/// name, statically initialized); `WholeProgram` keeps the linked behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalMode {
    WholeProgram,
    Module,
}

/// R2-01 rework: the C frontend materializes file-scope globals as named
/// GlobalCell storage initialized once by a synthetic
/// `__utiny_globals_init*` function that the linker prepends to the entry
/// call. The LIR pipeline lowers every function independently, so SSA
/// registers cannot share one cell across functions. Const cells (their
/// init segment ends in MarkReadonly) therefore replay into every
/// referencing function: each function keeps a private copy of an
/// immutable value, which matches the VM's shared-cell meaning. Mutable
/// cells would diverge across functions, so the pipeline rejects them
/// until a module-level global segment exists; the VM and the native
/// backends keep full shared-cell support.
pub(super) fn expand_module_globals(
    mut functions: Vec<FunctionIrV2>,
    mode: GlobalMode,
    mutable_cells: &mut BTreeSet<String>,
    table: &TypeTable,
) -> DiagnosticResult<Vec<FunctionIrV2>> {
    let init_indices: Vec<usize> = functions
        .iter()
        .enumerate()
        .filter(|(_, f)| utiny_ir::v2::is_globals_init_linked(f))
        .map(|(i, _)| i)
        .collect();
    let marker_collision = global_init_marker::collision(&functions);
    if init_indices.is_empty() {
        // W9M-3: a module that owns no cell has no init function, but its
        // functions may still reference interface objects: every one of them
        // is `CellAddr` in Module mode (nothing here owns a run of them).
        if mode == GlobalMode::Module {
            for f in &functions {
                for blk in &f.blocks {
                    for inst in &blk.instructions {
                        if let InstructionV2::GlobalCell { name, .. } = inst {
                            mutable_cells.insert(name.clone());
                        }
                    }
                }
            }
        } else if let Some(name) = marker_collision.as_deref() {
            return Err(global_init_marker::error(name));
        }
        return Ok(functions);
    }

    // r18-c88: one replay batch per init function (its prefix bindings plus
    // its const groups) so slot bases cannot collide across chunks and a
    // forward reference inside a batch resolves to that batch's own slots.
    let mut const_batches: Vec<Vec<InstructionV2>> = Vec::new();
    let mut parsed_inits: Vec<global_segments::ParsedInit> = Vec::new();
    // N-01d: every name that owns an init-segment run. Names referenced by
    // module code but absent here are extern-only declarations — they lower
    // to `CellAddr` in Module mode too, but no emitter may define them.
    let mut segment_names: BTreeSet<String> = BTreeSet::new();
    let mut mutable_names: BTreeSet<String> = BTreeSet::new();
    let mut legacy_consts: Vec<Vec<InstructionV2>> = Vec::new();
    for &idx in &init_indices {
        let f = &functions[idx];
        let Some(entry) = f.blocks.first() else {
            continue;
        };
        if let Some(parsed) = global_segments::parse_bind_all_first(&entry.instructions, table) {
            segment_names.extend(parsed.owned_names.iter().cloned());
            mutable_names.extend(parsed.mutable_names.iter().cloned());
            parsed_inits.push(parsed);
            continue;
        }
        // Legacy per-cell runs: binding triple, initializer, optional
        // MarkReadonly trailer are contiguous per cell.
        let mut f_segments: Vec<(bool, Vec<InstructionV2>)> = Vec::new();
        let mut current: Vec<InstructionV2> = Vec::new();
        for inst in &entry.instructions {
            match inst {
                InstructionV2::GlobalCell { name, .. } => {
                    // The per-cell run carries its own slot declaration: the
                    // frontend emits Local(slot, ty) immediately before
                    // GlobalCell. Keep the declaration inside the run, or the
                    // spliced prelude would StoreLocal into a slot the LIR
                    // slot map never saw declared.
                    let pending_decl = if matches!(current.last(), Some(InstructionV2::Local(..))) {
                        current.pop()
                    } else {
                        None
                    };
                    if pending_decl.is_none() {
                        // W9M-3: a reference to a cell another TU owns is
                        // bound where it is used, with no slot declaration of
                        // its own. It belongs to the run in progress: a split
                        // here would detach a const trailer from its run.
                        current.push(inst.clone());
                        continue;
                    }
                    segment_names.insert(name.clone());
                    if !current.is_empty() {
                        let is_const = legacy_segment_is_const(&current);
                        f_segments.push((is_const, std::mem::take(&mut current)));
                    }
                    if let Some(decl) = pending_decl {
                        current.push(decl);
                    }
                    current.push(inst.clone());
                }
                other => current.push(other.clone()),
            }
        }
        if !current.is_empty() {
            let is_const = legacy_segment_is_const(&current);
            f_segments.push((is_const, current));
        }
        let mut batch = Vec::new();
        for (is_const, seg) in f_segments {
            if is_const {
                legacy_consts.push(seg.clone());
                batch.extend(seg);
                continue;
            }
            for inst in &seg {
                if let InstructionV2::GlobalCell { name, .. } = inst {
                    mutable_names.insert(name.clone());
                }
            }
        }
        if !batch.is_empty() {
            const_batches.push(batch);
        }
    }

    let mut safe_shapes: BTreeMap<String, SafeShape> = BTreeMap::new();
    for parsed in &parsed_inits {
        for (name, shape) in &parsed.safe_shapes {
            safe_shapes.insert(name.clone(), shape.clone());
        }
    }
    if mode == GlobalMode::WholeProgram && !mutable_names.is_empty() {
        // r18-c95 B1: a const initializer that reaches a mutable cell would
        // replay a pointer to this entry's private mutable copy. Reject the
        // mutable replay instead of publishing a dangling address.
        for parsed in &parsed_inits {
            if let Some(name) = parsed.const_mutable_ref(&mutable_names) {
                return Err(global_replay_fn::reject(&name));
            }
        }
        if let Some(name) = global_segments::raw_const_mutable_ref(&legacy_consts, &mutable_names) {
            return Err(global_replay_fn::reject(&name));
        }
    }
    let replay_mutables = if mode == GlobalMode::WholeProgram && !mutable_names.is_empty() {
        global_replay_fn::plan_entry_replay(
            &functions,
            &mutable_names,
            &safe_shapes,
            &init_indices,
            table,
        )?
    } else {
        BTreeSet::new()
    };
    if mode == GlobalMode::WholeProgram
        && let Some(name) = marker_collision.as_deref()
    {
        return Err(global_init_marker::error(name));
    }
    for parsed in &parsed_inits {
        if let Some(batch) = parsed.replay_batch(&replay_mutables) {
            const_batches.push(batch);
        }
    }

    // W9M-3: a module may own no mutable cell and still reference interface
    // objects; without the Module scan below such a reference lowered to a
    // function-private object, so the emitted object lost the reference.
    // N-01b (2026-12-18, AC-NATIVE-12): a module-level entry-less emission
    // lowers every mutable GlobalCell reference to `CellAddr`; the emitters
    // define one module-level object per name and the backend translates the
    // init segment into a static initializer. N-01d: extern-only declarations
    // lower to `CellAddr` as well. r18-c52: entry-less C carries a module-level
    // definition for every owned cell (const included), so every GlobalCell
    // reference lowers to `CellAddr` directly.
    if mode == GlobalMode::Module {
        mutable_cells.extend(segment_names.iter().cloned());
        for f in functions
            .iter()
            .filter(|f| !utiny_ir::v2::is_globals_init_linked(f))
        {
            for blk in &f.blocks {
                for inst in &blk.instructions {
                    if let InstructionV2::GlobalCell { name, .. } = inst {
                        mutable_cells.insert(name.clone());
                    }
                }
            }
        }
    }

    // Replace the init calls with inline const replay in every function
    // that references a global. The init functions stay in place: every
    // CallDirect carries an absolute index into this vec, so removing them
    // would silently shift every later callee by one. They are uncalled
    // after the retain above, so lowering them is dead but harmless.
    for f in functions.iter_mut() {
        if utiny_ir::v2::is_globals_init_linked(f) {
            // The init body keeps VM-only slot usage (StoreLocal into an
            // undeclared working slot), which the LIR slot map rejects. The
            // calls were retained away above, so the body is dead: replace
            // it with an empty entry that keeps the index and terminator.
            if let Some(entry) = f.blocks.get_mut(f.entry) {
                let terminator = entry.terminator.clone();
                *entry = BlockIrV2 {
                    instructions: Vec::new(),
                    terminator,
                };
            }
            continue;
        }
        for blk in f.blocks.iter_mut() {
            blk.instructions.retain(|inst| {
                !matches!(
                    inst,
                    InstructionV2::CallDirect { function } if init_indices.contains(function)
                )
            });
        }
        let references_global = f.blocks.iter().any(|blk| {
            blk.instructions
                .iter()
                .any(|inst| matches!(inst, InstructionV2::GlobalCell { .. }))
        });
        if mode == GlobalMode::WholeProgram && references_global && !const_batches.is_empty() {
            // The replayed batch carries the init function's local slot
            // numbering; shift each batch above this function's own slots and
            // above the previous batch so slots never collide.
            let mut base = max_used_slot(f) + 1;
            let mut prelude = Vec::new();
            for batch in &const_batches {
                prelude.extend(remap_segment(batch, base));
                base += max_instruction_slot(batch) + 1;
            }
            f.blocks[f.entry].instructions.splice(0..0, prelude);
        }
    }
    Ok(functions)
}
