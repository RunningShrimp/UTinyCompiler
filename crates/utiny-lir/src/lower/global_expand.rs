//! Module-global expansion during LIR lowering (N-01c refactor, 2026-12-18,
//! moved out of `program.rs`): the const/mutable init-segment split, the
//! per-function const replay and the mutable-cell policy switch.

use std::collections::BTreeSet;

use utiny_core::diagnostic::DiagnosticResult;

use super::support::unsupported_inst;

use super::*;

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
) -> DiagnosticResult<Vec<FunctionIrV2>> {
    const INIT_MARKER: &str = "__utiny_globals_init";
    let init_indices: Vec<usize> = functions
        .iter()
        .enumerate()
        .filter(|(_, f)| f.name.contains(INIT_MARKER))
        .map(|(i, _)| i)
        .collect();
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
        }
        return Ok(functions);
    }

    // Segment each init body into per-cell instruction runs. A run is
    // const when it contains the MarkReadonly trailer emitted for const
    // globals; mutable runs would need true cross-function sharing.
    let mut segments: Vec<(bool, Vec<InstructionV2>)> = Vec::new();
    // N-01d: every name that owns an init-segment run (a `GlobalCell` that
    // starts one — a reference inside another run does not count, W9M-3).
    // Names referenced by module code but absent here are extern-only
    // declarations — they lower to `CellAddr` in Module mode too, but no
    // emitter may define them.
    let mut segment_names: BTreeSet<String> = BTreeSet::new();
    for &idx in &init_indices {
        let f = &functions[idx];
        let Some(entry) = f.blocks.first() else {
            continue;
        };
        let mut current: Vec<InstructionV2> = Vec::new();
        let mut current_const = false;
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
                        segments.push((current_const, std::mem::take(&mut current)));
                        current_const = false;
                    }
                    if let Some(decl) = pending_decl {
                        current.push(decl);
                    }
                    current.push(inst.clone());
                }
                InstructionV2::MarkReadonly { .. } => {
                    current_const = true;
                    current.push(inst.clone());
                }
                other => current.push(other.clone()),
            }
        }
        if !current.is_empty() {
            segments.push((current_const, current));
        }
    }

    let mut const_segments: Vec<Vec<InstructionV2>> = Vec::new();
    let mut mutable_names: BTreeSet<String> = BTreeSet::new();
    for (is_const, seg) in segments {
        if is_const {
            const_segments.push(seg);
            continue;
        }
        for inst in &seg {
            if let InstructionV2::GlobalCell { name, .. } = inst {
                mutable_names.insert(name.clone());
            }
        }
    }
    // W9M-3: a module may own no mutable cell and still reference interface
    // objects; without the Module scan below such a reference lowered to a
    // function-private object, so the emitted object lost the reference.
    if !mutable_names.is_empty() || mode == GlobalMode::Module {
        match mode {
            // N-01b (2026-12-18, AC-NATIVE-12): a module-level entry-less
            // emission lowers every mutable GlobalCell reference to `CellAddr`;
            // the emitters define one module-level object per name and the
            // backend translates the init segment into a static initializer.
            // N-01d: extern-only declarations (referenced, but no init-segment
            // run of their own) lower to `CellAddr` as well — the cell model
            // gives every reference one address per name, and whether the
            // emitted object *defines* the symbol stays an emission-boundary
            // decision driven by the init segments.
            GlobalMode::Module => {
                // r18-c52: entry-less C carries a module-level definition for
                // every owned cell (const included), so every GlobalCell
                // reference lowers to `CellAddr` directly. Replaying const
                // init segments into functions is unnecessary here and its
                // per-cell segmentation cannot represent the chunked init
                // body (all bindings precede all initializers).
                mutable_cells.extend(segment_names.iter().cloned());
                for f in functions.iter().filter(|f| !f.name.contains(INIT_MARKER)) {
                    for blk in &f.blocks {
                        for inst in &blk.instructions {
                            if let InstructionV2::GlobalCell { name, .. } = inst {
                                mutable_cells.insert(name.clone());
                            }
                        }
                    }
                }
            }
            GlobalMode::WholeProgram => {
                for f in functions.iter().filter(|f| !f.name.contains(INIT_MARKER)) {
                    for blk in &f.blocks {
                        for inst in &blk.instructions {
                            if let InstructionV2::GlobalCell { name, .. } = inst {
                                if mutable_names.contains(name) {
                                    return Err(unsupported_inst(format!(
                                        "mutable file-scope global cell \"{name}\" needs cross-function shared storage, which the per-function LIR lowering does not provide yet; the VM and native backends keep supporting it"
                                    )));
                                }
                            }
                        }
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
        if f.name.contains(INIT_MARKER) {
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
        if mode == GlobalMode::WholeProgram && references_global && !const_segments.is_empty() {
            // The replayed segments carry the init function's local slot
            // numbering; shift them above this function's own slots so the
            // lowerer's slot map cannot collide.
            let base = max_local_slot(f) + 1;
            let mut prelude = Vec::new();
            for seg in &const_segments {
                prelude.extend(remap_segment(seg, base));
            }
            f.blocks[f.entry].instructions.splice(0..0, prelude);
        }
    }
    Ok(functions)
}

fn max_local_slot(f: &FunctionIrV2) -> usize {
    let mut max = 0usize;
    for blk in &f.blocks {
        for inst in &blk.instructions {
            if let InstructionV2::LoadLocal(slot) | InstructionV2::StoreLocal(slot) = inst {
                max = max.max(*slot);
            }
        }
    }
    max
}

fn remap_segment(seg: &[InstructionV2], base: usize) -> Vec<InstructionV2> {
    seg.iter()
        .map(|inst| match inst {
            InstructionV2::Local(slot, ty) => InstructionV2::Local(slot + base, *ty),
            InstructionV2::LoadLocal(slot) => InstructionV2::LoadLocal(slot + base),
            InstructionV2::StoreLocal(slot) => InstructionV2::StoreLocal(slot + base),
            other => other.clone(),
        })
        .collect()
}
