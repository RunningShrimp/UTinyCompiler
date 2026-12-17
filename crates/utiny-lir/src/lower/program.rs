use std::collections::BTreeSet;

use super::support::{Lowerer, Slot, TypedReg, unsupported_inst, unsupported_type};

use super::*;

/// Lowers every function of a verified whole program into SSA LIR.
///
/// Route C (design `docs/architecture/py3-route-c-lazy-materialization-design-2026-12-11.md`
/// §3.2): lowering consumes real bodies, so lazy side-table stubs are swapped
/// in and re-verified first. Programs without stubs pass through unchanged.
pub fn lower_program_to_lir(program: &VerifiedIrV2) -> DiagnosticResult<Vec<LirFunction>> {
    let program = utiny_ir::v2::materialize_lazy_functions(program.clone())?;
    let ir = program.program();
    // Whole-program (linked) lowering keeps the historical behavior: a mutable
    // file-scope global still requires the VM or an IR-level backend; the
    // linked entry prologue carries the init calls.
    let mut mutable_cells = BTreeSet::new();
    let functions = expand_module_globals(
        ir.functions.clone(),
        GlobalMode::WholeProgram,
        &mut mutable_cells,
    )?;
    let mut out = Vec::with_capacity(functions.len());
    for f in &functions {
        out.push(lower_function_to_lir(
            f,
            &functions,
            &ir.extern_imports,
            &ir.type_table,
            &ir.itables,
            &mutable_cells,
        )?);
    }
    Ok(out)
}

/// N-01b (2026-12-18, AC-NATIVE-12): `Module` unlocks mutable file-scope
/// globals for the entry-less per-module emission (one module-level object per
/// name, statically initialized); `WholeProgram` keeps the linked behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalMode {
    WholeProgram,
    Module,
}

/// Lowers one verified module's own function table into SSA LIR without
/// building (and verifying) a whole program: the module is already
/// `verify_module_ir_v2`d upstream and the lowered LIR is re-verified by
/// `verify_lir_module` downstream (N-01 2026-12-18, AC-NATIVE-12). A whole
/// program cannot exist without an entry, so `verify_ir_v2` never runs on the
/// entry-less emission path.
pub fn lower_ir_functions(
    functions: &[FunctionIrV2],
    extern_imports: &[ImportFunc],
    type_table: &TypeTable,
    itables: &[ITableDef],
) -> DiagnosticResult<Vec<LirFunction>> {
    let mut mutable_cells = BTreeSet::new();
    let functions =
        expand_module_globals(functions.to_vec(), GlobalMode::Module, &mut mutable_cells)?;
    let mut out = Vec::with_capacity(functions.len());
    for f in &functions {
        out.push(lower_function_to_lir(
            f,
            &functions,
            extern_imports,
            type_table,
            itables,
            &mutable_cells,
        )?);
    }
    Ok(out)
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
fn expand_module_globals(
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
        return Ok(functions);
    }

    // Segment each init body into per-cell instruction runs. A run is
    // const when it contains the MarkReadonly trailer emitted for const
    // globals; mutable runs would need true cross-function sharing.
    let mut segments: Vec<(bool, Vec<InstructionV2>)> = Vec::new();
    for &idx in &init_indices {
        let f = &functions[idx];
        let Some(entry) = f.blocks.first() else {
            continue;
        };
        let mut current: Vec<InstructionV2> = Vec::new();
        let mut current_const = false;
        for inst in &entry.instructions {
            match inst {
                InstructionV2::GlobalCell { .. } => {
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
    if !mutable_names.is_empty() {
        match mode {
            // N-01b (2026-12-18, AC-NATIVE-12): a module-level entry-less
            // emission lowers every mutable GlobalCell reference to `CellAddr`;
            // the emitters define one module-level object per name and the
            // backend translates the init segment into a static initializer.
            GlobalMode::Module => mutable_cells.extend(mutable_names),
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
                let terminator = entry.terminator;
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
        if references_global && !const_segments.is_empty() {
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

/// Lowers a single IR v2 function into an SSA LirFunction.
pub fn lower_function_to_lir(
    f: &FunctionIrV2,
    functions: &[FunctionIrV2],
    imports: &[ImportFunc],
    table: &TypeTable,
    itables: &[ITableDef],
    mutable_cells: &BTreeSet<String>,
) -> DiagnosticResult<LirFunction> {
    let mut lw = Lowerer {
        table,
        functions,
        imports,
        itables,
        next_reg: f.params.len() as u32,
        next_block: f.blocks.len(),
        cur_span: None,
        blocks: Vec::new(),
        cur_id: f.entry,
        cur: Vec::new(),
        slots: BTreeMap::new(),
        traps: BTreeMap::new(),
        cells: BTreeMap::new(),
        mutable_cells: mutable_cells.clone(),
    };
    let params: Vec<LirType> = f
        .params
        .iter()
        .map(|&t| lw.lir_ty(t))
        .collect::<DiagnosticResult<Vec<_>>>()?;
    let results: Vec<LirType> = f
        .results
        .iter()
        .map(|&t| lw.lir_ty(t))
        .collect::<DiagnosticResult<Vec<_>>>()?;
    for &r in &f.results {
        if lw.is_aggregate(r) {
            return Err(unsupported_type(format!(
                "function {} returns an aggregate value, which would point into the callee frame",
                f.name
            )));
        }
    }

    // Entry prologue: one alloca per slot, parameter slots filled from Reg(0..n).
    for (i, &pty) in f.params.iter().enumerate() {
        let addr = lw.alloca_value(pty)?;
        lw.slots.insert(i, Slot { addr, ty: pty });
        lw.store_value(pty, addr, Reg(i as u32))?;
    }
    for inst in f.blocks.iter().flat_map(|b| &b.instructions) {
        if let InstructionV2::Local(slot, ty) = *inst {
            let addr = lw.alloca_value(ty)?;
            lw.slots.insert(slot, Slot { addr, ty });
        }
    }
    let mut prologue = Some(std::mem::take(&mut lw.cur));

    for (bidx, b) in f.blocks.iter().enumerate() {
        lw.cur_id = bidx;
        lw.cur_span = b
            .instructions
            .iter()
            .find_map(|inst| utiny_ir::v2::instruction_span(inst).cloned());
        lw.cur = if bidx == f.entry {
            prologue.take().unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut stack: Vec<TypedReg> = Vec::new();
        for inst in &b.instructions {
            lw.lower_inst(inst, &mut stack)?;
        }
        let terminator = lw.lower_terminator(&b.terminator, &mut stack)?;
        lw.finish_block(terminator);
    }

    Ok(LirFunction {
        name: f.name.clone(),
        params,
        results,
        entry: f.entry,
        blocks: lw.blocks,
    })
}
