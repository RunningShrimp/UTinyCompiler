use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use super::types_state::*;
use crate::v2::inst::*;
use crate::v2::types::*;

struct VerifyCtx<'a> {
    func: &'a FunctionIrV2,
    locals: &'a [Option<TypeId>],
    table: &'a TypeTable,
    functions: &'a [FunctionIrV2],
    itables: &'a [ITableDef],
    imports: Option<&'a [(Vec<TypeId>, Vec<TypeId>)]>,
}

/// Records how many values an instruction consumed and produced, so later
/// analysis passes (ABI lifetime provenance) can replay value origins without
/// re-deriving per-family arity tables.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct StackDelta {
    pub(super) before: usize,
    pub(super) after: usize,
}

pub(super) fn verify_block_with_imports(
    block: &BlockIrV2,
    func: &FunctionIrV2,
    locals: &[Option<TypeId>],
    table: &TypeTable,
    functions: &[FunctionIrV2],
    itables: &[ITableDef],
    imports: Option<&[(Vec<TypeId>, Vec<TypeId>)]>,
) -> DiagnosticResult<LocalEffects> {
    verify_block_inner(
        block, func, locals, table, functions, itables, imports, None,
    )
}

/// Same verification as verify_block_with_imports, additionally returning one
/// StackDelta per instruction in declaration order.
pub(super) fn verify_block_with_trace(
    block: &BlockIrV2,
    func: &FunctionIrV2,
    locals: &[Option<TypeId>],
    table: &TypeTable,
    functions: &[FunctionIrV2],
    itables: &[ITableDef],
    imports: Option<&[(Vec<TypeId>, Vec<TypeId>)]>,
) -> DiagnosticResult<(LocalEffects, Vec<StackDelta>)> {
    let mut trace = Vec::with_capacity(block.instructions.len());
    let effects = verify_block_inner(
        block,
        func,
        locals,
        table,
        functions,
        itables,
        imports,
        Some(&mut trace),
    )?;
    Ok((effects, trace))
}

#[allow(clippy::too_many_arguments)]
fn verify_block_inner(
    block: &BlockIrV2,
    func: &FunctionIrV2,
    locals: &[Option<TypeId>],
    table: &TypeTable,
    functions: &[FunctionIrV2],
    itables: &[ITableDef],
    imports: Option<&[(Vec<TypeId>, Vec<TypeId>)]>,
    mut trace: Option<&mut Vec<StackDelta>>,
) -> DiagnosticResult<LocalEffects> {
    let mut stack: Vec<TypeId> = Vec::new();
    let mut effects = LocalEffects::default();
    let cx = VerifyCtx {
        func,
        locals,
        table,
        functions,
        itables,
        imports,
    };

    for inst in &block.instructions {
        let before = stack.len();
        verify_instruction(inst, &mut stack, &mut effects, &cx)?;
        if let Some(trace) = trace.as_deref_mut() {
            trace.push(StackDelta {
                before,
                after: stack.len(),
            });
        }
    }

    verify_terminator(&block.terminator, &mut stack, func, table)?;
    super::block_asm::verify_asm_goto_pairing(block, func.blocks.len())?;
    if !stack.is_empty() {
        return Err(stack_err());
    }
    if successors(&block.terminator)
        .iter()
        .any(|t| *t >= func.blocks.len())
    {
        return Err(invalid(
            "E-IR-JUMP",
            "jump target does not refer to a block",
        ));
    }
    Ok(effects)
}

fn verify_instruction(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    effects: &mut LocalEffects,
    cx: &VerifyCtx<'_>,
) -> DiagnosticResult<()> {
    if super::block_constants::verify_constants(
        inst,
        stack,
        effects,
        cx.table,
        cx.functions,
        cx.locals,
    )? {
        return Ok(());
    }
    if super::block_aggregate::verify_aggregates(inst, stack, cx.table)? {
        return Ok(());
    }
    if super::block_pointer::verify_pointer_ops(inst, stack, cx.table)? {
        return Ok(());
    }
    if super::block_slice_string::verify_slice_string_ops(inst, stack, cx.table)? {
        return Ok(());
    }
    if super::block_arith::verify_arithmetic_ops(inst, stack, cx.table)? {
        return Ok(());
    }
    if super::block_calls::verify_calls(inst, stack, cx.table, cx.functions, cx.imports)? {
        return Ok(());
    }
    if super::block_va::verify_va(inst, stack, cx.table, cx.func)? {
        return Ok(());
    }
    if super::block_addr::verify_addr_builtin(inst, stack, cx.table)? {
        return Ok(());
    }
    if super::block_map::verify_maps(inst, stack, cx.table)? {
        return Ok(());
    }
    if super::block_interface::verify_interfaces(inst, stack, cx.table, cx.functions, cx.itables)? {
        return Ok(());
    }
    if super::block_chan::verify_channels(inst, stack, cx.table, cx.functions, cx.locals)? {
        return Ok(());
    }
    if super::block_builtin::verify_builtins(inst, stack, cx.table)? {
        return Ok(());
    }
    if super::block_exception::verify_defer_ops(inst, stack, cx.table, cx.func)? {
        return Ok(());
    }
    if super::block_enum_dyn::verify_enum_dyn(inst, stack, cx.table)? {
        return Ok(());
    }
    if super::block_exception::verify_exception_ops(inst, stack, cx.table, cx.func)? {
        return Ok(());
    }
    if super::block_rc::verify_rc_refcell(inst, stack, cx.table)? {
        return Ok(());
    }
    if super::block_asm::verify_asm(inst, stack, cx.table)? {
        return Ok(());
    }
    unreachable!("every InstructionV2 variant is handled by a verification family")
}

fn verify_terminator(
    term: &TerminatorV2,
    stack: &mut Vec<TypeId>,
    func: &FunctionIrV2,
    table: &TypeTable,
) -> DiagnosticResult<()> {
    match term {
        TerminatorV2::Return { count } => {
            if *count != func.results.len() {
                return Err(invalid(
                    "E-IR-SHAPE",
                    "return value count does not match function signature",
                ));
            }
            for &ret_ty in func.results.iter().rev() {
                pop_expect(stack, ret_ty)?;
            }
        }
        TerminatorV2::Branch { .. } => pop_expect(stack, table.bool_id())?,
        TerminatorV2::Jump { .. } => {}
        TerminatorV2::AsmGoto { .. } => {}
    }
    Ok(())
}
