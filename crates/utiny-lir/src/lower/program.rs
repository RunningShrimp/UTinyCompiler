use std::collections::BTreeSet;

use super::global_expand::{GlobalMode, expand_module_globals};
use super::support::{Lowerer, Slot, TypedReg};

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
        &ir.type_table,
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

/// r18-c96 B2-R1: whole-program backends that consume verified IR v2 directly
/// (llvm-ir) share the const-group frame-address guard with the LIR route:
/// a replayed stack/frame address has no static storage.
pub fn reject_const_frame_addr_in_globals(program: &VerifiedIrV2) -> DiagnosticResult<()> {
    let ir = program.program();
    for f in &ir.functions {
        if !utiny_ir::v2::is_globals_init_linked(f) {
            continue;
        }
        let Some(entry) = f.blocks.first() else {
            continue;
        };
        if let Some(inst) =
            global_const_frame::init_const_frame_addr(&entry.instructions, &ir.type_table)
        {
            return Err(global_replay_fn::reject_frame_addr(inst));
        }
    }
    Ok(())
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
    let functions = expand_module_globals(
        functions.to_vec(),
        GlobalMode::Module,
        &mut mutable_cells,
        type_table,
    )?;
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
        next_reg: 0,
        next_block: f.blocks.len(),
        cur_span: None,
        blocks: Vec::new(),
        cur_id: f.entry,
        cur: Vec::new(),
        slots: BTreeMap::new(),
        traps: BTreeMap::new(),
        cells: BTreeMap::new(),
        mutable_cells: mutable_cells.clone(),
        sret: None,
    };
    // Aggregate-returning functions take a hidden out-pointer in register 0
    // and copy their returned aggregate into it on every return.
    let sret = match f.results.as_slice() {
        [r] if lw.is_aggregate(*r) => Some(*r),
        _ => None,
    };
    lw.sret = sret;
    let mut params = Vec::with_capacity(f.params.len() + usize::from(sret.is_some()));
    if sret.is_some() {
        params.push(LirType::Ptr);
    }
    for &t in &f.params {
        params.push(lw.lir_ty(t)?);
    }
    let results: Vec<LirType> = if sret.is_some() {
        Vec::new()
    } else {
        f.results
            .iter()
            .map(|&t| lw.lir_ty(t))
            .collect::<DiagnosticResult<Vec<_>>>()?
    };
    lw.next_reg = params.len() as u32;

    // Entry prologue: one alloca per slot, parameter slots filled from their
    // LIR argument registers (shifted by the hidden sret pointer).
    let input_base = usize::from(sret.is_some());
    for (i, &pty) in f.params.iter().enumerate() {
        let addr = lw.alloca_value(pty)?;
        lw.slots.insert(i, Slot { addr, ty: pty });
        lw.store_value(pty, addr, Reg((i + input_base) as u32))?;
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
