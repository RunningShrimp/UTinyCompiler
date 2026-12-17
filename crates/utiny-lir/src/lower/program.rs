use std::collections::BTreeSet;

use super::global_expand::{GlobalMode, expand_module_globals};
use super::support::{Lowerer, Slot, TypedReg, unsupported_type};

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
