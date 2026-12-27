//! Whole-program verification for IR v2.

use crate::MAX_LOCAL_SLOTS;
use crate::v2::inst::FunctionIrV2;
use crate::v2::inst::InstructionV2;
use crate::v2::inst::*;
use crate::v2::module::ExportFunc;
use crate::v2::module::ModuleIrV2;
use crate::v2::types::*;
use std::collections::BTreeSet;
use std::collections::VecDeque;
use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic::DiagnosticResult;
use utiny_base::diagnostic::SourceSpan;
use utiny_base::numerics::BigInt;
use utiny_base::numerics::DATA_MODEL_VERSION;
use utiny_base::numerics::NUMERIC_SEMANTICS_VERSION;
use utiny_base::numerics::TYPE_RULES_VERSION;
use utiny_base::workspace_model::EntrySignaturePolicy;
use utiny_base::workspace_model::TARGET_NATIVE;
use utiny_base::workspace_model::validate_logical_path;

// --- abi_lifetime ---
// ABI lifetime and allocator-ownership checks for public module exports.
//
// ABI-BOUND-06: a public export must not return a pointer into stack storage
// created by the same call, because that storage dies when the function
// returns. ABI-BOUND-09: allocation and release must stay inside one
// allocator family; statically visible mixing is rejected before codegen.
//
// The analysis replays verified blocks over a small provenance model: every
// stack value and every local slot is Option<Origin>, where None means
// unknown storage, Stack is a StackAllocAt slot, UtinyHeap is utiny runtime
// memory and Malloc is memory from the C allocator. Unknown is contagious:
// block merges keep an origin only when both predecessors agree.
//
// Only public, non-hidden exports are inspected. Internal functions and
// compiler helpers stay utiny-to-utiny and are governed by other passes.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Stack,
    UtinyHeap,
    Malloc,
}

pub(crate) fn check_module_abi_lifetimes(
    module: &ModuleIrV2,
    import_sigs: &[(Vec<TypeId>, Vec<TypeId>)],
) -> DiagnosticResult<()> {
    for exp in &module.exports {
        if !exp.is_public || exp.is_hidden {
            continue;
        }
        let Some(func) = module.functions.get(exp.local_fn_idx) else {
            continue;
        };
        check_export_function(module, import_sigs, exp, func)?;
    }
    Ok(())
}

fn check_export_function(
    module: &ModuleIrV2,
    import_sigs: &[(Vec<TypeId>, Vec<TypeId>)],
    exp: &ExportFunc,
    func: &FunctionIrV2,
) -> DiagnosticResult<()> {
    let table = &module.local_type_table;
    let locals = collect_locals(func, table)?;
    let mut traces: Vec<Vec<StackDelta>> = Vec::with_capacity(func.blocks.len());
    for block in &func.blocks {
        let (_effects, trace) = verify_block_with_trace(
            block,
            func,
            &locals,
            table,
            &module.functions,
            &module.itables,
            Some(import_sigs),
        )
        .map_err(|mut diag| {
            diag.note.push(format!(
                "while checking the ABI lifetime of export {:?}",
                exp.symbol
            ));
            diag
        })?;
        traces.push(trace);
    }
    if func.entry >= func.blocks.len() {
        return Ok(());
    }
    let mut states: Vec<Option<Vec<Option<Origin>>>> = vec![None; func.blocks.len()];
    states[func.entry] = Some(vec![None; locals.len()]);
    let mut queue: VecDeque<usize> = VecDeque::new();
    queue.push_back(func.entry);
    let budget = func
        .blocks
        .len()
        .saturating_mul(locals.len().max(1))
        .saturating_mul(4)
        .saturating_add(16);
    let mut updates = 0usize;
    while let Some(bidx) = queue.pop_front() {
        if updates > budget {
            break;
        }
        let Some(state_in) = states[bidx].clone() else {
            continue;
        };
        let block = &func.blocks[bidx];
        let mut local_origins = state_in;
        let mut stack: Vec<Option<Origin>> = Vec::new();
        for (inst, delta) in block.instructions.iter().zip(traces[bidx].iter()) {
            apply_instruction(
                inst,
                *delta,
                &mut stack,
                &mut local_origins,
                module,
                import_sigs,
                exp,
                func,
            )?;
        }
        if let TerminatorV2::Return { count } = block.terminator {
            let base = stack.len().saturating_sub(count);
            for (offset, origin) in stack[base..].iter().enumerate() {
                if *origin == Some(Origin::Stack) {
                    return Err(lifetime_error(exp, func, offset));
                }
            }
        }
        for succ in successors(block.terminator) {
            if succ >= states.len() {
                continue;
            }
            let merged = match &states[succ] {
                Some(existing) => merge_states(existing, &local_origins),
                None => local_origins.clone(),
            };
            if states[succ].as_ref() != Some(&merged) {
                states[succ] = Some(merged);
                queue.push_back(succ);
                updates += 1;
            }
        }
    }
    Ok(())
}

fn merge_states(existing: &[Option<Origin>], incoming: &[Option<Origin>]) -> Vec<Option<Origin>> {
    existing
        .iter()
        .zip(incoming.iter())
        .map(|(a, b)| if a == b { *a } else { None })
        .collect()
}

// --- errors ---
fn lifetime_error(exp: &ExportFunc, func: &FunctionIrV2, index: usize) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        "E-ABI-LIFETIME-ESCAPE",
        format!(
            "public export {:?} returns a pointer to stack storage (ABI-BOUND-06)",
            exp.symbol
        ),
        format!(
            "return a pointer to heap or caller-owned storage instead; the stack allocation in {:?} dies when the function returns",
            func.name
        ),
    );
    diagnostic.stage = "link".to_owned();
    diagnostic.anchor = Some(format!("link:abi:lifetime:{}:{index}", exp.symbol));
    diagnostic
}

fn ownership_error(exp: &ExportFunc, func: &FunctionIrV2, via: &str) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        "E-ABI-OWNERSHIP-VIOLATION",
        format!(
            "public export {:?} mixes allocator families: memory is released through {via} (ABI-BOUND-09)",
            exp.symbol
        ),
        format!(
            "keep allocation and release in one allocator family in {:?}: pair malloc/calloc/realloc with free, and utiny_rt_* allocation with the utiny runtime",
            func.name
        ),
    );
    diagnostic.stage = "link".to_owned();
    diagnostic.anchor = Some(format!("link:abi:ownership:{}", exp.symbol));
    diagnostic
}

// --- trace ---
// Provenance replay for one verified block.
//
// Each instruction updates an Option<Origin> stack and per-local origin
// slots. The replay is deliberately conservative: anything the model does not
// understand drops provenance instead of guessing.

#[allow(clippy::too_many_arguments)]
fn apply_instruction(
    inst: &InstructionV2,
    delta: StackDelta,
    stack: &mut Vec<Option<Origin>>,
    locals: &mut [Option<Origin>],
    module: &ModuleIrV2,
    import_sigs: &[(Vec<TypeId>, Vec<TypeId>)],
    exp: &ExportFunc,
    func: &FunctionIrV2,
) -> DiagnosticResult<()> {
    match inst {
        InstructionV2::Local(slot, _) => {
            set_local(locals, *slot, None);
        }
        InstructionV2::LoadLocal(slot) => {
            stack.push(locals.get(*slot).copied().flatten());
        }
        InstructionV2::StoreLocal(slot) => {
            let value = pop_origin(stack);
            set_local(locals, *slot, value);
        }
        InstructionV2::StackAllocAt { count_on_stack, .. } => {
            if *count_on_stack {
                pop_origin(stack);
            }
            stack.push(Some(Origin::Stack));
        }
        InstructionV2::HeapAllocAt { count_on_stack, .. } => {
            if *count_on_stack {
                pop_origin(stack);
            }
            stack.push(Some(Origin::UtinyHeap));
        }
        InstructionV2::HeapFreeAt { .. } => {
            if pop_origin(stack) == Some(Origin::Malloc) {
                return Err(ownership_error(exp, func, "utiny-runtime free"));
            }
        }
        InstructionV2::MarkReadonly { .. } => {
            pop_origin(stack);
        }
        InstructionV2::LoadPtrAt { .. } => {
            pop_origin(stack);
            stack.push(None);
        }
        InstructionV2::StorePtrAt { .. } => {
            pop_origin(stack);
            pop_origin(stack);
        }
        InstructionV2::PtrAddAt { .. } => {
            pop_origin(stack);
            let base = pop_origin(stack);
            stack.push(base);
        }
        InstructionV2::PtrDiffAt { .. } => {
            pop_origin(stack);
            pop_origin(stack);
            stack.push(None);
        }
        InstructionV2::FieldPtr { .. }
        | InstructionV2::WrapNamed { .. }
        | InstructionV2::UnwrapNamed { .. } => {
            let base = pop_origin(stack);
            stack.push(base);
        }
        InstructionV2::CallDirect { function } => {
            if let Some(callee) = module.functions.get(*function) {
                for _ in 0..callee.params.len() {
                    pop_origin(stack);
                }
                for _ in 0..callee.results.len() {
                    stack.push(None);
                }
            }
        }
        InstructionV2::CallExtern { import_idx } => {
            let Some((params, results)) = import_sigs.get(*import_idx) else {
                return Ok(());
            };
            let symbol = module
                .imports
                .get(*import_idx)
                .map(|i| i.symbol.as_str())
                .unwrap_or("");
            let mut args = Vec::with_capacity(params.len());
            for _ in 0..params.len() {
                args.push(pop_origin(stack));
            }
            if symbol == "free" && args.contains(&Some(Origin::UtinyHeap)) {
                return Err(ownership_error(exp, func, "C free"));
            }
            let produced = allocation_origin(symbol);
            for _ in 0..results.len() {
                stack.push(produced);
            }
        }
        InstructionV2::CallIndirectAt { func_ty, .. } => {
            if let Some(TypeKind::Func {
                params, results, ..
            }) = module.local_type_table.get(*func_ty)
            {
                for _ in 0..params.len() + 1 {
                    pop_origin(stack);
                }
                for _ in 0..results.len() {
                    stack.push(None);
                }
            }
        }
        _ => generic_effect(delta, stack),
    }
    Ok(())
}

fn generic_effect(delta: StackDelta, stack: &mut Vec<Option<Origin>>) {
    let pushes = delta.after.saturating_sub(delta.before);
    let pops = delta.before.saturating_sub(delta.after);
    for _ in 0..pops {
        stack.pop();
    }
    if pushes == 0 && pops == 0 {
        // Depth-preserving shuffle: provenance can no longer be tracked,
        // so drop it rather than risk a false report.
        for slot in stack.iter_mut() {
            *slot = None;
        }
    } else {
        for _ in 0..pushes {
            stack.push(None);
        }
    }
}

fn pop_origin(stack: &mut Vec<Option<Origin>>) -> Option<Origin> {
    stack.pop().flatten()
}

fn set_local(locals: &mut [Option<Origin>], slot: usize, value: Option<Origin>) {
    if let Some(local) = locals.get_mut(slot) {
        *local = value;
    }
}

fn allocation_origin(symbol: &str) -> Option<Origin> {
    match symbol {
        "malloc" | "calloc" | "realloc" | "aligned_alloc" | "strdup" => Some(Origin::Malloc),
        s if s.starts_with("utiny_rt_") && (s.contains("alloc") || s.contains("new")) => {
            Some(Origin::UtinyHeap)
        }
        s if s.starts_with("utiny_alloc") => Some(Origin::UtinyHeap),
        _ => None,
    }
}

// --- block ---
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
struct StackDelta {
    before: usize,
    after: usize,
}

fn verify_block_with_imports(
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
fn verify_block_with_trace(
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

    verify_terminator(block.terminator, &mut stack, func, table)?;
    if !stack.is_empty() {
        return Err(stack_err());
    }
    if successors(block.terminator).any(|t| t >= func.blocks.len()) {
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
    if verify_constants(inst, stack, effects, cx.table, cx.functions, cx.locals)? {
        return Ok(());
    }
    if verify_aggregates(inst, stack, cx.table)? {
        return Ok(());
    }
    if verify_pointer_ops(inst, stack, cx.table)? {
        return Ok(());
    }
    if verify_slice_string_ops(inst, stack, cx.table)? {
        return Ok(());
    }
    if verify_arithmetic_ops(inst, stack, cx.table)? {
        return Ok(());
    }
    if verify_calls(inst, stack, cx.table, cx.functions, cx.imports)? {
        return Ok(());
    }
    if verify_maps(inst, stack, cx.table)? {
        return Ok(());
    }
    if verify_interfaces(inst, stack, cx.table, cx.functions, cx.itables)? {
        return Ok(());
    }
    if verify_channels(inst, stack, cx.table, cx.functions, cx.locals)? {
        return Ok(());
    }
    if verify_builtins(inst, stack, cx.table)? {
        return Ok(());
    }
    if verify_defer_ops(inst, stack, cx.table, cx.func)? {
        return Ok(());
    }
    if verify_enum_dyn(inst, stack, cx.table)? {
        return Ok(());
    }
    if verify_exception_ops(inst, stack, cx.table, cx.func)? {
        return Ok(());
    }
    if verify_rc_refcell(inst, stack, cx.table)? {
        return Ok(());
    }
    if verify_asm(inst, stack, cx.table)? {
        return Ok(());
    }
    unreachable!("every InstructionV2 variant is handled by a verification family")
}

fn verify_terminator(
    term: TerminatorV2,
    stack: &mut Vec<TypeId>,
    func: &FunctionIrV2,
    table: &TypeTable,
) -> DiagnosticResult<()> {
    match term {
        TerminatorV2::Return { count } => {
            if count != func.results.len() {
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
    }
    Ok(())
}

// --- block_aggregate ---
fn verify_aggregates(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::MakeArray { ty, len } => {
            let TypeKind::Array {
                elem,
                len: expected_len,
            } = *require_type(table, *ty)?
            else {
                return Err(invalid("E-IR-TYPE", "MakeArray requires an Array TypeId"));
            };
            if *len != expected_len {
                return Err(invalid(
                    "E-IR-SHAPE",
                    "MakeArray element count does not match array length",
                ));
            }
            for _ in 0..*len {
                pop_expect(stack, elem)?;
            }
            stack.push(*ty);
        }
        InstructionV2::MakeStruct { ty } => {
            let TypeKind::Struct { fields, .. } = require_type(table, *ty)? else {
                return Err(invalid("E-IR-TYPE", "MakeStruct requires a Struct TypeId"));
            };
            for field in fields.iter().rev() {
                pop_expect(stack, field.ty)?;
            }
            stack.push(*ty);
        }
        InstructionV2::MakeUnion { ty, field_idx } => {
            let TypeKind::Union { fields, .. } = require_type(table, *ty)? else {
                return Err(invalid("E-IR-TYPE", "MakeUnion requires a Union TypeId"));
            };
            let field = fields
                .get(*field_idx)
                .ok_or_else(|| invalid("E-IR-FIELD", "union field index out of bounds"))?;
            pop_expect(stack, field.ty)?;
            stack.push(*ty);
        }
        InstructionV2::IndexArrayAt { ty, source } => {
            check_span(source)?;
            let TypeKind::Array { elem, .. } = *require_type(table, *ty)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "IndexArrayAt requires an Array TypeId",
                ));
            };
            pop_any_int(stack, table)?;
            pop_expect(stack, *ty)?;
            stack.push(elem);
        }
        InstructionV2::SetArrayElemAt { ty, source } => {
            check_span(source)?;
            let TypeKind::Array { elem, .. } = *require_type(table, *ty)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "SetArrayElemAt requires an Array TypeId",
                ));
            };
            pop_expect(stack, elem)?;
            pop_any_int(stack, table)?;
            pop_expect(stack, *ty)?;
            stack.push(*ty);
        }
        InstructionV2::ProjectField { ty, field_idx } => {
            let TypeKind::Struct { fields, .. } = require_type(table, *ty)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "ProjectField requires a Struct TypeId",
                ));
            };
            let field = fields
                .get(*field_idx)
                .ok_or_else(|| invalid("E-IR-FIELD", "struct field index out of bounds"))?;
            pop_expect(stack, *ty)?;
            stack.push(field.ty);
        }
        InstructionV2::SetField { ty, field_idx } => {
            let TypeKind::Struct { fields, .. } = require_type(table, *ty)? else {
                return Err(invalid("E-IR-TYPE", "SetField requires a Struct TypeId"));
            };
            let field = fields
                .get(*field_idx)
                .ok_or_else(|| invalid("E-IR-FIELD", "struct field index out of bounds"))?;
            pop_expect(stack, field.ty)?;
            pop_expect(stack, *ty)?;
            stack.push(*ty);
        }
        InstructionV2::ReadUnionFieldAt {
            ty,
            field_idx,
            source,
        } => {
            check_span(source)?;
            let TypeKind::Union { fields, .. } = require_type(table, *ty)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "ReadUnionFieldAt requires a Union TypeId",
                ));
            };
            let field = fields
                .get(*field_idx)
                .ok_or_else(|| invalid("E-IR-FIELD", "union field index out of bounds"))?;
            pop_expect(stack, *ty)?;
            stack.push(field.ty);
        }
        InstructionV2::WriteUnionFieldAt {
            ty,
            field_idx,
            source,
        } => {
            check_span(source)?;
            let TypeKind::Union { fields, .. } = require_type(table, *ty)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "WriteUnionFieldAt requires a Union TypeId",
                ));
            };
            let field = fields
                .get(*field_idx)
                .ok_or_else(|| invalid("E-IR-FIELD", "union field index out of bounds"))?;
            pop_expect(stack, field.ty)?;
            pop_expect(stack, *ty)?;
            stack.push(*ty);
        }
        InstructionV2::WrapNamed { from, to } => {
            require_type(table, *from)?;
            match require_type(table, *to)? {
                TypeKind::Named { underlying, .. } | TypeKind::Enum { underlying, .. }
                    if underlying == from => {}
                _ => {
                    return Err(invalid(
                        "E-IR-CAST",
                        "WrapNamed target must be a Named or Enum wrapping source type",
                    ));
                }
            }
            pop_expect(stack, *from)?;
            stack.push(*to);
        }
        InstructionV2::UnwrapNamed { from, to } => {
            require_type(table, *to)?;
            match require_type(table, *from)? {
                TypeKind::Named { underlying, .. } | TypeKind::Enum { underlying, .. }
                    if underlying == to => {}
                _ => {
                    return Err(invalid(
                        "E-IR-CAST",
                        "UnwrapNamed source must be a Named or Enum wrapping target type",
                    ));
                }
            }
            pop_expect(stack, *from)?;
            stack.push(*to);
        }
        InstructionV2::ScopeEnter | InstructionV2::ScopeExit => {}
        _ => return Ok(false),
    }
    Ok(true)
}

// --- block_arith ---
fn verify_arithmetic_ops(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::ComplexOpAt { ty, op, source } => {
            check_span(source)?;
            let TypeKind::Complex { elem } = *require_type(table, *ty)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "ComplexOpAt requires a complex TypeId",
                ));
            };
            let elem_ty = table.float_id(elem);
            match op {
                ComplexOp::Add | ComplexOp::Sub | ComplexOp::Mul | ComplexOp::Div => {
                    pop_expect(stack, *ty)?;
                    pop_expect(stack, *ty)?;
                    stack.push(*ty);
                }
                ComplexOp::Neg => {
                    pop_expect(stack, *ty)?;
                    stack.push(*ty);
                }
                ComplexOp::Real | ComplexOp::Imag => {
                    pop_expect(stack, *ty)?;
                    stack.push(elem_ty);
                }
                ComplexOp::Make => {
                    pop_expect(stack, elem_ty)?;
                    pop_expect(stack, elem_ty)?;
                    stack.push(*ty);
                }
            }
        }
        InstructionV2::CompareAt { ty, op, source } => {
            check_span(source)?;
            let kind = require_type(table, table.unwrap_named(*ty))?;
            let ordering_ok = matches!(
                kind,
                TypeKind::Int { .. }
                    | TypeKind::Float { .. }
                    | TypeKind::String
                    | TypeKind::Pointer {
                        allow_arithmetic: true,
                        ..
                    }
            );
            let eq_only_ok = table.is_comparable(*ty)
                || matches!(
                    kind,
                    TypeKind::Slice { .. } | TypeKind::Func { .. } | TypeKind::Map { .. }
                );
            if !ordering_ok && !(eq_only_ok && matches!(op, CompareOpV2::Eq | CompareOpV2::Ne)) {
                if matches!(
                    kind,
                    TypeKind::Pointer {
                        allow_arithmetic: false,
                        ..
                    }
                ) {
                    return Err(invalid(
                        "E-IR-PTR-ARITH",
                        "ordering comparison is disallowed on non-arithmetic pointers",
                    ));
                }
                return Err(invalid(
                    "E-IR-TYPE",
                    "CompareAt operator is not valid for operand type",
                ));
            }
            pop_expect(stack, *ty)?;
            pop_expect(stack, *ty)?;
            stack.push(table.bool_id());
        }
        InstructionV2::Not => {
            pop_expect(stack, table.bool_id())?;
            stack.push(table.bool_id());
        }
        InstructionV2::CastAt {
            from,
            to,
            mode,
            source,
        } => {
            check_span(source)?;
            let from_kind = require_type(table, *from)?;
            let to_kind = require_type(table, *to)?;
            if !cast_is_valid(table, from_kind, to_kind, *mode) {
                return Err(invalid(
                    "E-IR-CAST",
                    &format!(
                        "invalid CastAt source/target type combination for mode {:?} (from {:?}, to {:?})",
                        mode, from_kind, to_kind
                    ),
                ));
            }
            pop_expect(stack, *from)?;
            stack.push(*to);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// --- block_asm ---
/// `AsmAt` consumes one stack slot per operand and produces nothing: output
/// operands carry the pointer written through, input operands carry the value
/// read. The instruction stays an opaque leaf - every mid-end pass treats it
/// as an effect barrier and the VM refuses to execute it (E-VM-ASM).
fn verify_asm(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    let (operands, source) = match inst {
        InstructionV2::AsmAt {
            operands, source, ..
        } => (operands, source),
        _ => return Ok(false),
    };
    check_span(source)?;
    for op in operands.iter().rev() {
        if op.is_output {
            // Output operands carry the pointee TypeId and arrive on the
            // stack as the pointer the asm writes through (parse side
            // interns `lower_addr_of`'s Pointer.target).
            let slot = stack.pop().ok_or_else(stack_err)?;
            match require_type(table, slot)? {
                TypeKind::Pointer { target, .. } if *target == op.ty => {}
                _ => {
                    return Err(invalid(
                        "E-IR-TYPE",
                        "asm output operand must be a pointer to the storage the asm writes through",
                    ));
                }
            }
        } else {
            pop_expect(stack, op.ty)?;
        }
    }
    Ok(true)
}

// --- block_builtin ---
fn verify_builtins(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::BuiltinAt { op, aux_ty, source } => {
            check_span(source)?;
            match op {
                StdlibBuiltinOp::WriteStdoutByte => {
                    pop_expect(stack, table.i32_id())?;
                    stack.push(table.i32_id());
                }
                StdlibBuiltinOp::WriteStdoutStr | StdlibBuiltinOp::WriteStderrStr => {
                    pop_expect(stack, table.string_id())?;
                    stack.push(table.i64_id());
                }
                StdlibBuiltinOp::AllocBytes => {
                    let ptr_ty = aux_ty.ok_or_else(|| {
                        invalid("E-IR-TYPE", "AllocBytes requires pointer aux_ty")
                    })?;
                    if !matches!(require_type(table, ptr_ty)?, TypeKind::Pointer { .. }) {
                        return Err(invalid("E-IR-TYPE", "AllocBytes aux_ty must be Pointer"));
                    }
                    pop_any_int(stack, table)?;
                    stack.push(ptr_ty);
                }
                StdlibBuiltinOp::ReallocBytes => {
                    let ptr_ty = aux_ty.ok_or_else(|| {
                        invalid("E-IR-TYPE", "ReallocBytes requires pointer aux_ty")
                    })?;
                    if !matches!(require_type(table, ptr_ty)?, TypeKind::Pointer { .. }) {
                        return Err(invalid("E-IR-TYPE", "ReallocBytes aux_ty must be Pointer"));
                    }
                    pop_any_int(stack, table)?;
                    pop_expect(stack, ptr_ty)?;
                    stack.push(ptr_ty);
                }
                StdlibBuiltinOp::FreeBytes => {
                    let ptr_ty = aux_ty
                        .ok_or_else(|| invalid("E-IR-TYPE", "FreeBytes requires pointer aux_ty"))?;
                    if !matches!(require_type(table, ptr_ty)?, TypeKind::Pointer { .. }) {
                        return Err(invalid("E-IR-TYPE", "FreeBytes aux_ty must be Pointer"));
                    }
                    pop_expect(stack, ptr_ty)?;
                }
                StdlibBuiltinOp::MemCopy => {
                    let dst_ty = aux_ty
                        .ok_or_else(|| invalid("E-IR-TYPE", "MemCopy requires pointer aux_ty"))?;
                    if !matches!(require_type(table, dst_ty)?, TypeKind::Pointer { .. }) {
                        return Err(invalid("E-IR-TYPE", "MemCopy aux_ty must be Pointer"));
                    }
                    pop_any_int(stack, table)?;
                    let src_ty = stack.pop().ok_or_else(stack_err)?;
                    if !matches!(require_type(table, src_ty)?, TypeKind::Pointer { .. }) {
                        return Err(invalid("E-IR-TYPE", "MemCopy src operand must be Pointer"));
                    }
                    pop_expect(stack, dst_ty)?;
                    stack.push(dst_ty);
                }
                StdlibBuiltinOp::MathSqrt
                | StdlibBuiltinOp::MathFloor
                | StdlibBuiltinOp::MathCeil
                | StdlibBuiltinOp::MathFabs
                | StdlibBuiltinOp::MathSin
                | StdlibBuiltinOp::MathCos
                | StdlibBuiltinOp::MathLog
                | StdlibBuiltinOp::MathExp
                | StdlibBuiltinOp::MathTan
                | StdlibBuiltinOp::MathRound
                | StdlibBuiltinOp::MathTrunc => {
                    pop_expect(stack, table.f64_id())?;
                    stack.push(table.f64_id());
                }
                StdlibBuiltinOp::MathPow
                | StdlibBuiltinOp::MathFmod
                | StdlibBuiltinOp::MathAtan2 => {
                    pop_expect(stack, table.f64_id())?;
                    pop_expect(stack, table.f64_id())?;
                    stack.push(table.f64_id());
                }
                StdlibBuiltinOp::FormatI64 => {
                    pop_expect(stack, table.i64_id())?;
                    stack.push(table.string_id());
                }
                StdlibBuiltinOp::FormatU64 => {
                    pop_expect(stack, table.u64_id())?;
                    stack.push(table.string_id());
                }
                StdlibBuiltinOp::FormatF64 => {
                    pop_expect(stack, table.f64_id())?;
                    stack.push(table.string_id());
                }
                StdlibBuiltinOp::FormatF64Prec => {
                    pop_expect(stack, table.i32_id())?;
                    pop_expect(stack, table.f64_id())?;
                    stack.push(table.string_id());
                }
                StdlibBuiltinOp::ParseI64 => {
                    pop_expect(stack, table.string_id())?;
                    stack.push(table.i64_id());
                    stack.push(table.bool_id());
                }
                StdlibBuiltinOp::ParseF64 => {
                    pop_expect(stack, table.string_id())?;
                    stack.push(table.f64_id());
                    stack.push(table.bool_id());
                }
                StdlibBuiltinOp::Utf8CharLen => {
                    pop_expect(stack, table.string_id())?;
                    stack.push(table.i64_id());
                }
                StdlibBuiltinOp::Utf8DecodeChar => {
                    pop_expect(stack, table.i64_id())?;
                    pop_expect(stack, table.string_id())?;
                    stack.push(table.u32_id());
                    stack.push(table.i64_id());
                }
                StdlibBuiltinOp::Utf8EncodeChar => {
                    pop_expect(stack, table.u32_id())?;
                    stack.push(table.string_id());
                }
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// --- block_calls ---
fn verify_calls(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
    functions: &[FunctionIrV2],
    imports: Option<&[(Vec<TypeId>, Vec<TypeId>)]>,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::CallDirect { function } => {
            let callee = functions
                .get(*function)
                .ok_or_else(|| invalid("E-IR-CALL", "call refers to a missing function"))?;
            for &param_ty in callee.params.iter().rev() {
                pop_expect(stack, param_ty)?;
            }
            for &ret_ty in &callee.results {
                stack.push(ret_ty);
            }
        }
        InstructionV2::CallExtern { import_idx } => {
            let Some(imps) = imports else {
                return Err(invalid(
                    "E-IR-CALL",
                    "unlinked CallExtern is forbidden in whole-program IR v2",
                ));
            };
            let (params, results) = imps
                .get(*import_idx)
                .ok_or_else(|| invalid("E-IR-CALL", "CallExtern import_idx out of bounds"))?;
            for &param_ty in params.iter().rev() {
                pop_expect(stack, param_ty)?;
            }
            for &ret_ty in results {
                stack.push(ret_ty);
            }
        }
        InstructionV2::CallIndirectAt { func_ty, source } => {
            check_span(source)?;
            let TypeKind::Func {
                params, results, ..
            } = require_type(table, *func_ty)?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "CallIndirectAt requires a Func TypeId",
                ));
            };
            for &p in params.iter().rev() {
                pop_expect(stack, p)?;
            }
            pop_expect(stack, *func_ty)?;
            for &r in results {
                stack.push(r);
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// --- block_chan ---
fn verify_channels(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
    functions: &[FunctionIrV2],
    locals: &[Option<TypeId>],
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::ChanMakeAt { chan_ty, source } => {
            check_span(source)?;
            let TypeKind::Chan { dir, .. } = *require_type(table, table.unwrap_named(*chan_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "ChanMakeAt requires a Chan TypeId"));
            };
            if dir != ChanDir::Both {
                return Err(invalid(
                    "E-IR-CHAN-DIR",
                    "ChanMakeAt requires a bidirectional Chan TypeId",
                ));
            }
            pop_any_int(stack, table)?;
            stack.push(*chan_ty);
        }
        InstructionV2::ChanSendAt { chan_ty, source } => {
            check_span(source)?;
            let TypeKind::Chan { elem, dir } = *require_type(table, table.unwrap_named(*chan_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "ChanSendAt requires a Chan TypeId"));
            };
            if dir == ChanDir::RecvOnly {
                return Err(invalid(
                    "E-IR-CHAN-DIR",
                    "cannot send on a receive-only channel",
                ));
            }
            pop_expect(stack, elem)?;
            pop_expect(stack, *chan_ty)?;
        }
        InstructionV2::ChanRecvAt {
            chan_ty,
            checked,
            source,
        } => {
            check_span(source)?;
            let TypeKind::Chan { elem, dir } = *require_type(table, table.unwrap_named(*chan_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "ChanRecvAt requires a Chan TypeId"));
            };
            if dir == ChanDir::SendOnly {
                return Err(invalid(
                    "E-IR-CHAN-DIR",
                    "cannot receive from a send-only channel",
                ));
            }
            pop_expect(stack, *chan_ty)?;
            stack.push(elem);
            if *checked {
                stack.push(table.bool_id());
            }
        }
        InstructionV2::ChanCloseAt { chan_ty, source } => {
            check_span(source)?;
            let TypeKind::Chan { dir, .. } = *require_type(table, table.unwrap_named(*chan_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "ChanCloseAt requires a Chan TypeId"));
            };
            if dir == ChanDir::RecvOnly {
                return Err(invalid(
                    "E-IR-CHAN-DIR",
                    "cannot close a receive-only channel",
                ));
            }
            pop_expect(stack, *chan_ty)?;
        }
        InstructionV2::ChanLen(chan_ty) | InstructionV2::ChanCap(chan_ty) => {
            let TypeKind::Chan { .. } = *require_type(table, table.unwrap_named(*chan_ty))? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "ChanLen/ChanCap requires a Chan TypeId",
                ));
            };
            pop_expect(stack, *chan_ty)?;
            stack.push(table.i64_id());
        }
        InstructionV2::SpawnGoroutineDirect { function, source } => {
            check_span(source)?;
            let callee = functions
                .get(*function)
                .ok_or_else(|| invalid("E-IR-CALL", "goroutine refers to a missing function"))?;
            for &param_ty in callee.params.iter().rev() {
                pop_expect(stack, param_ty)?;
            }
        }
        InstructionV2::SpawnGoroutineIndirect { func_ty, source } => {
            check_span(source)?;
            let TypeKind::Func { params, .. } = require_type(table, table.unwrap_named(*func_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "SpawnGoroutineIndirect requires a Func TypeId",
                ));
            };
            for &p in params.iter().rev() {
                pop_expect(stack, p)?;
            }
            pop_expect(stack, *func_ty)?;
        }
        InstructionV2::SelectAt { cases, source, .. } => {
            check_span(source)?;
            for c in cases.iter().rev() {
                match c {
                    SelectCaseOp::Send { chan_ty } => {
                        let TypeKind::Chan { elem, dir } =
                            *require_type(table, table.unwrap_named(*chan_ty))?
                        else {
                            return Err(invalid(
                                "E-IR-TYPE",
                                "SelectAt Send requires a Chan TypeId",
                            ));
                        };
                        if dir == ChanDir::RecvOnly {
                            return Err(invalid(
                                "E-IR-CHAN-DIR",
                                "SelectAt cannot send on a receive-only channel",
                            ));
                        }
                        pop_expect(stack, elem)?;
                        pop_expect(stack, *chan_ty)?;
                    }
                    SelectCaseOp::Recv {
                        chan_ty,
                        dst_slot,
                        ok_slot,
                    } => {
                        let TypeKind::Chan { elem, dir } =
                            *require_type(table, table.unwrap_named(*chan_ty))?
                        else {
                            return Err(invalid(
                                "E-IR-TYPE",
                                "SelectAt Recv requires a Chan TypeId",
                            ));
                        };
                        if dir == ChanDir::SendOnly {
                            return Err(invalid(
                                "E-IR-CHAN-DIR",
                                "SelectAt cannot receive from a send-only channel",
                            ));
                        }
                        if let Some(ds) = dst_slot {
                            if local_type(locals, *ds)? != elem {
                                return Err(invalid(
                                    "E-IR-TYPE",
                                    "SelectAt dst_slot type does not match channel elem type",
                                ));
                            }
                        }
                        if let Some(os) = ok_slot {
                            if local_type(locals, *os)? != table.bool_id() {
                                return Err(invalid(
                                    "E-IR-TYPE",
                                    "SelectAt ok_slot type must be bool",
                                ));
                            }
                        }
                        pop_expect(stack, *chan_ty)?;
                    }
                }
            }
            stack.push(table.i64_id());
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// --- block_constants ---
fn verify_constants(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    effects: &mut LocalEffects,
    table: &TypeTable,
    functions: &[FunctionIrV2],
    locals: &[Option<TypeId>],
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::ConstUnit => {}
        InstructionV2::ConstBool(_) => stack.push(table.bool_id()),
        InstructionV2::ConstInt { ty, .. } => {
            if !matches!(require_type(table, *ty)?, TypeKind::Int { .. }) {
                return Err(invalid("E-IR-TYPE", "ConstInt requires an integer TypeId"));
            }
            stack.push(*ty);
        }
        InstructionV2::ConstFloat { ty, .. } => {
            if !matches!(require_type(table, *ty)?, TypeKind::Float { .. }) {
                return Err(invalid("E-IR-TYPE", "ConstFloat requires a float TypeId"));
            }
            stack.push(*ty);
        }
        InstructionV2::ConstComplex { ty, .. } => {
            if !matches!(require_type(table, *ty)?, TypeKind::Complex { .. }) {
                return Err(invalid(
                    "E-IR-TYPE",
                    "ConstComplex requires a complex TypeId",
                ));
            }
            stack.push(*ty);
        }
        InstructionV2::ConstString(_) => {
            stack.push(table.string_id());
        }
        InstructionV2::ConstNull(ty) => {
            match require_type(table, table.unwrap_named(*ty))? {
                TypeKind::Pointer { .. }
                | TypeKind::Slice { .. }
                | TypeKind::Func { .. }
                | TypeKind::Map { .. }
                | TypeKind::Interface { .. }
                | TypeKind::Chan { .. } => {}
                _ => {
                    return Err(invalid(
                        "E-IR-TYPE",
                        "ConstNull requires Pointer, Slice, Func, Map or Interface TypeId",
                    ));
                }
            }
            stack.push(*ty);
        }
        InstructionV2::ConstFunc { ty, function } => {
            let TypeKind::Func {
                params,
                results,
                is_closure,
            } = require_type(table, *ty)?
            else {
                return Err(invalid("E-IR-TYPE", "ConstFunc requires Func TypeId"));
            };
            if *is_closure {
                return Err(invalid(
                    "E-IR-TYPE",
                    "ConstFunc cannot construct a closure-capable Func TypeId; use MakeClosure",
                ));
            }
            let callee = functions
                .get(*function)
                .ok_or_else(|| invalid("E-IR-CALL", "ConstFunc refers to missing function"))?;
            if callee.params != *params || callee.results != *results {
                return Err(invalid(
                    "E-IR-TYPE",
                    "ConstFunc signature does not match target function",
                ));
            }
            stack.push(*ty);
        }
        InstructionV2::ZeroInit(ty) => {
            require_non_unit_type(table, *ty)?;
            stack.push(*ty);
        }
        InstructionV2::Local(slot, _) => effects.write(*slot, false),
        InstructionV2::LoadLocal(slot) => stack.push(local_type(locals, *slot)?),
        InstructionV2::StoreLocal(slot) => {
            let ty = local_type(locals, *slot)?;
            pop_expect(stack, ty)?;
            effects.write(*slot, true);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// --- block_enum_dyn ---
const MAX_BIGINT_BITS: usize = 65_536;

fn verify_enum_dyn(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::SliceFromArrayPtr {
            slice_ty,
            array_ptr_ty,
        } => {
            let TypeKind::Slice { elem: s_elem } =
                *require_type(table, table.unwrap_named(*slice_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "SliceFromArrayPtr requires Slice TypeId",
                ));
            };
            let TypeKind::Pointer { target, .. } =
                *require_type(table, table.unwrap_named(*array_ptr_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "SliceFromArrayPtr requires Pointer TypeId",
                ));
            };
            let TypeKind::Array { elem: a_elem, .. } =
                *require_type(table, table.unwrap_named(target))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "SliceFromArrayPtr pointer must point to Array TypeId",
                ));
            };
            if s_elem != a_elem {
                return Err(invalid(
                    "E-IR-TYPE",
                    "SliceFromArrayPtr slice and array element types must match",
                ));
            }
            pop_expect(stack, *array_ptr_ty)?;
            stack.push(*slice_ty);
        }
        InstructionV2::MakeTaggedEnum { ty, variant_idx } => {
            let resolved = table.unwrap_named(*ty);
            let TypeKind::TaggedEnum { variants, .. } = require_type(table, resolved)? else {
                return Err(invalid(
                    "E-IR-TAGGED-ENUM",
                    "MakeTaggedEnum requires TaggedEnum TypeId",
                ));
            };
            let variant = variants.get(*variant_idx).ok_or_else(|| {
                invalid(
                    "E-IR-TAGGED-ENUM",
                    "MakeTaggedEnum variant_idx out of bounds",
                )
            })?;
            for &pty in variant.payload.iter().rev() {
                pop_expect(stack, pty)?;
            }
            stack.push(*ty);
        }
        InstructionV2::TaggedEnumTag { ty } => {
            let resolved = table.unwrap_named(*ty);
            if !matches!(require_type(table, resolved)?, TypeKind::TaggedEnum { .. }) {
                return Err(invalid(
                    "E-IR-TAGGED-ENUM",
                    "TaggedEnumTag requires TaggedEnum TypeId",
                ));
            }
            pop_expect(stack, *ty)?;
            stack.push(table.u32_id());
        }
        InstructionV2::TaggedEnumPayloadAt {
            ty,
            variant_idx,
            field_idx,
            source,
        } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*ty);
            let TypeKind::TaggedEnum { variants, .. } = require_type(table, resolved)? else {
                return Err(invalid(
                    "E-IR-TAGGED-ENUM",
                    "TaggedEnumPayloadAt requires TaggedEnum TypeId",
                ));
            };
            let variant = variants.get(*variant_idx).ok_or_else(|| {
                invalid(
                    "E-IR-TAGGED-ENUM",
                    "TaggedEnumPayloadAt variant_idx out of bounds",
                )
            })?;
            let field_ty = *variant.payload.get(*field_idx).ok_or_else(|| {
                invalid(
                    "E-IR-TAGGED-ENUM",
                    "TaggedEnumPayloadAt field_idx out of bounds",
                )
            })?;
            pop_expect(stack, *ty)?;
            stack.push(field_ty);
        }
        InstructionV2::DynBox { from_ty } => {
            let dyn_ty = find_dyn_type_id(table)?;
            let resolved = table.unwrap_named(*from_ty);
            let kind = require_type(table, resolved)?;
            if !matches!(
                kind,
                TypeKind::Bool
                    | TypeKind::Int { .. }
                    | TypeKind::Float { .. }
                    | TypeKind::Complex { .. }
                    | TypeKind::String
                    | TypeKind::Func { .. }
                    | TypeKind::DynValue
            ) {
                return Err(invalid(
                    "E-IR-DYN",
                    "DynBox does not support boxing this TypeId",
                ));
            }
            pop_expect(stack, *from_ty)?;
            stack.push(dyn_ty);
        }
        InstructionV2::DynUnboxAt { to_ty, source } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*to_ty);
            let kind = require_type(table, resolved)?;
            if !matches!(
                kind,
                TypeKind::Bool
                    | TypeKind::Int { .. }
                    | TypeKind::Float { .. }
                    | TypeKind::Complex { .. }
                    | TypeKind::String
                    | TypeKind::Func { .. }
            ) {
                return Err(invalid(
                    "E-IR-DYN",
                    "DynUnboxAt does not support unboxing to this TypeId",
                ));
            }
            pop_dyn(stack, table)?;
            stack.push(*to_ty);
        }
        InstructionV2::DynConst { lit } => {
            let dyn_ty = find_dyn_type_id(table)?;
            if let DynLiteral::BigInt(ref dec) = *lit {
                if BigInt::parse_decimal_checked(dec, MAX_BIGINT_BITS).is_none() {
                    return Err(invalid(
                        "E-IR-DYN",
                        "DynConst BigInt literal is not a valid decimal integer or exceeds bit budget",
                    ));
                }
            }
            stack.push(dyn_ty);
        }
        InstructionV2::DynUnaryAt { op, source } => {
            check_span(source)?;
            let dyn_ty = find_dyn_type_id(table)?;
            pop_dyn(stack, table)?;
            match op {
                DynUnaryOp::Neg
                | DynUnaryOp::Pos
                | DynUnaryOp::BitNot
                | DynUnaryOp::Not
                | DynUnaryOp::Clone => stack.push(dyn_ty),
                DynUnaryOp::Truthy => stack.push(table.bool_id()),
                DynUnaryOp::TypeTag => stack.push(table.i32_id()),
                DynUnaryOp::Len => stack.push(table.i64_id()),
                DynUnaryOp::ToStr | DynUnaryOp::Repr => stack.push(table.string_id()),
            }
        }
        InstructionV2::DynBinaryAt { op, source } => {
            check_span(source)?;
            let dyn_ty = find_dyn_type_id(table)?;
            pop_dyn(stack, table)?;
            pop_dyn(stack, table)?;
            match op {
                DynBinaryOp::Eq
                | DynBinaryOp::Ne
                | DynBinaryOp::Lt
                | DynBinaryOp::Le
                | DynBinaryOp::Gt
                | DynBinaryOp::Ge
                | DynBinaryOp::Is
                | DynBinaryOp::Contains => stack.push(table.bool_id()),
                _ => stack.push(dyn_ty),
            }
        }
        InstructionV2::DynContainerAt { op, arity, source } => {
            check_span(source)?;
            let dyn_ty = find_dyn_type_id(table)?;
            let (pop_count, push_ty): (usize, Option<TypeId>) = match op {
                DynContainerOp::MakeTuple | DynContainerOp::MakeList | DynContainerOp::MakeSet => {
                    (*arity, Some(dyn_ty))
                }
                DynContainerOp::MakeDict => {
                    let pops = arity
                        .checked_mul(2)
                        .ok_or_else(|| invalid("E-IR-DYN", "MakeDict arity overflow"))?;
                    (pops, Some(dyn_ty))
                }
                DynContainerOp::MakeObject { .. } => {
                    if *arity != 0 {
                        return Err(invalid("E-IR-DYN", "MakeObject requires arity 0"));
                    }
                    (0, Some(dyn_ty))
                }
                DynContainerOp::ListPush
                | DynContainerOp::ListExtend
                | DynContainerOp::ListRemove
                | DynContainerOp::DelItem
                | DynContainerOp::DictUpdate
                | DynContainerOp::SetAdd
                | DynContainerOp::SetDiscard
                | DynContainerOp::ObjDelAttr => (2, None),
                DynContainerOp::ListPop
                | DynContainerOp::DictKeys
                | DynContainerOp::DictValues
                | DynContainerOp::DictItems
                | DynContainerOp::ObjAttrsDict => (1, Some(dyn_ty)),
                DynContainerOp::ListInsert
                | DynContainerOp::SetItem
                | DynContainerOp::ObjSetAttr => (3, None),
                DynContainerOp::ListReverse | DynContainerOp::ListSort => (1, None),
                DynContainerOp::SliceGet => (4, Some(dyn_ty)),
                DynContainerOp::SliceSet => (5, None),
                DynContainerOp::DictGetDefault | DynContainerOp::DictPop => (3, Some(dyn_ty)),
                DynContainerOp::SetUnion
                | DynContainerOp::SetInter
                | DynContainerOp::SetDiff
                | DynContainerOp::ObjGetAttr => (2, Some(dyn_ty)),
                DynContainerOp::ObjClassId => (1, Some(table.i64_id())),
                DynContainerOp::ObjHasAttr => (2, Some(table.bool_id())),
                DynContainerOp::CallDyn => {
                    let pops = arity
                        .checked_add(1)
                        .ok_or_else(|| invalid("E-IR-DYN", "CallDyn arity overflow"))?;
                    (pops, Some(dyn_ty))
                }
            };
            for _ in 0..pop_count {
                pop_dyn(stack, table)?;
            }
            if let Some(out_ty) = push_ty {
                stack.push(out_ty);
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// --- block_exception ---
fn verify_defer_ops(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
    func: &FunctionIrV2,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::DeferPush {
            func_ty,
            recover_block,
        } => {
            let resolved = table.unwrap_named(*func_ty);
            let TypeKind::Func {
                params, results, ..
            } = require_type(table, resolved)?
            else {
                return Err(invalid("E-IR-TYPE", "DeferPush requires Func TypeId"));
            };
            if !params.is_empty() || !results.is_empty() {
                return Err(invalid(
                    "E-IR-TYPE",
                    "DeferPush requires a zero-parameter, zero-result thunk Func TypeId",
                ));
            }
            if let Some(rb) = recover_block {
                if *rb >= func.blocks.len() {
                    return Err(invalid(
                        "E-IR-JUMP",
                        "DeferPush recover_block does not refer to a valid block",
                    ));
                }
            }
            pop_expect(stack, *func_ty)?;
        }
        InstructionV2::DeferRun { source } => {
            check_span(source)?;
        }
        InstructionV2::PanicAt { any_ty, source } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*any_ty);
            if !matches!(require_type(table, resolved)?, TypeKind::Interface { .. }) {
                return Err(invalid("E-IR-TYPE", "PanicAt requires Interface TypeId"));
            }
            pop_expect(stack, *any_ty)?;
        }
        InstructionV2::Recover { any_ty } => {
            let resolved = table.unwrap_named(*any_ty);
            if !matches!(require_type(table, resolved)?, TypeKind::Interface { .. }) {
                return Err(invalid("E-IR-TYPE", "Recover requires Interface TypeId"));
            }
            stack.push(*any_ty);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn verify_exception_ops(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
    func: &FunctionIrV2,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::CleanupPush { func_ty } => {
            let resolved = table.unwrap_named(*func_ty);
            let TypeKind::Func {
                params, results, ..
            } = require_type(table, resolved)?
            else {
                return Err(invalid("E-IR-CLEANUP", "CleanupPush requires Func TypeId"));
            };
            if !params.is_empty() || !results.is_empty() {
                return Err(invalid(
                    "E-IR-CLEANUP",
                    "CleanupPush requires a zero-parameter, zero-result Func TypeId",
                ));
            }
            pop_expect(stack, *func_ty)?;
        }
        InstructionV2::TryPush {
            catch_block,
            exc_ty,
        } => {
            if *catch_block >= func.blocks.len() {
                return Err(invalid(
                    "E-IR-EXCEPTION",
                    "TryPush catch_block index out of bounds",
                ));
            }
            if require_type(table, *exc_ty).is_err()
                || matches!(table.get(*exc_ty), Some(TypeKind::Unit))
            {
                return Err(invalid(
                    "E-IR-EXCEPTION",
                    "TryPush exc_ty must be a valid non-unit TypeId",
                ));
            }
            if !stack.is_empty() {
                return Err(invalid(
                    "E-IR-EXCEPTION",
                    "TryPush must be executed at operand stack depth 0",
                ));
            }
        }
        InstructionV2::TryPop => {}
        InstructionV2::ThrowAt { exc_ty, source } => {
            check_span(source)?;
            if require_type(table, *exc_ty).is_err()
                || matches!(table.get(*exc_ty), Some(TypeKind::Unit))
            {
                return Err(invalid(
                    "E-IR-EXCEPTION",
                    "ThrowAt exc_ty must be a valid non-unit TypeId",
                ));
            }
            pop_expect(stack, *exc_ty)?;
        }
        InstructionV2::CatchValue { exc_ty } => {
            if require_type(table, *exc_ty).is_err()
                || matches!(table.get(*exc_ty), Some(TypeKind::Unit))
            {
                return Err(invalid(
                    "E-IR-EXCEPTION",
                    "CatchValue exc_ty must be a valid non-unit TypeId",
                ));
            }
            stack.push(*exc_ty);
        }
        InstructionV2::RethrowAt { source } => {
            check_span(source)?;
        }
        InstructionV2::ClearException => {}
        _ => return Ok(false),
    }
    Ok(true)
}

// --- block_interface ---
fn verify_interfaces(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
    functions: &[FunctionIrV2],
    itables: &[ITableDef],
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::MakeClosure {
            func_ty,
            function,
            env_ptr_ty,
        } => {
            let TypeKind::Func {
                params,
                results,
                is_closure,
            } = require_type(table, table.unwrap_named(*func_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "MakeClosure requires a Func TypeId"));
            };
            if !*is_closure {
                return Err(invalid(
                    "E-IR-TYPE",
                    "MakeClosure requires a closure-capable Func TypeId",
                ));
            }
            let callee = functions
                .get(*function)
                .ok_or_else(|| invalid("E-IR-CALL", "MakeClosure target function missing"))?;
            if let Some(ept) = *env_ptr_ty {
                if !matches!(require_type(table, ept)?, TypeKind::Pointer { .. }) {
                    return Err(invalid(
                        "E-IR-TYPE",
                        "MakeClosure env_ptr_ty must be a Pointer TypeId",
                    ));
                }
                if callee.params.len() != params.len() + 1
                    || callee.params[0] != ept
                    || callee.params[1..] != params[..]
                    || callee.results != *results
                {
                    return Err(invalid(
                        "E-IR-TYPE",
                        "MakeClosure target signature does not match (env_ptr, params...) -> results",
                    ));
                }
                pop_expect(stack, ept)?;
            } else if callee.params != *params || callee.results != *results {
                return Err(invalid(
                    "E-IR-TYPE",
                    "MakeClosure target signature does not match func_ty",
                ));
            }
            stack.push(*func_ty);
        }
        InstructionV2::MakeInterface {
            iface_ty,
            concrete_ty,
            itable_idx,
        } => {
            let iface_resolved = table.unwrap_named(*iface_ty);
            let TypeKind::Interface { methods, .. } = require_type(table, iface_resolved)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "MakeInterface requires an Interface TypeId",
                ));
            };
            let ckind = require_non_unit_type(table, *concrete_ty)?;
            if matches!(ckind, TypeKind::Interface { .. }) {
                return Err(invalid(
                    "E-IR-TYPE",
                    "MakeInterface concrete_ty cannot be an Interface; use WidenInterface",
                ));
            }
            if methods.is_empty() {
                if itable_idx.is_some() {
                    return Err(invalid(
                        "E-IR-ITABLE",
                        "empty interface MakeInterface must not specify itable_idx",
                    ));
                }
            } else {
                let Some(idx) = *itable_idx else {
                    return Err(invalid(
                        "E-IR-ITABLE",
                        "non-empty interface MakeInterface requires itable_idx",
                    ));
                };
                let it = itables
                    .get(idx)
                    .ok_or_else(|| invalid("E-IR-ITABLE", "itable_idx out of bounds"))?;
                if table.unwrap_named(it.interface_ty) != iface_resolved
                    || it.concrete_ty != *concrete_ty
                {
                    return Err(invalid(
                        "E-IR-ITABLE",
                        "MakeInterface itable_idx does not match (iface_ty, concrete_ty)",
                    ));
                }
            }
            pop_expect(stack, *concrete_ty)?;
            stack.push(*iface_ty);
        }
        InstructionV2::WidenInterface {
            src_iface_ty,
            dst_iface_ty,
        } => {
            let TypeKind::Interface {
                methods: src_methods,
                ..
            } = require_type(table, table.unwrap_named(*src_iface_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "WidenInterface src_iface_ty must be Interface",
                ));
            };
            let TypeKind::Interface {
                methods: dst_methods,
                ..
            } = require_type(table, table.unwrap_named(*dst_iface_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "WidenInterface dst_iface_ty must be Interface",
                ));
            };
            for dm in dst_methods {
                if !src_methods.iter().any(|sm| sm == dm) {
                    return Err(invalid(
                        "E-IR-ITABLE",
                        "WidenInterface destination methods must be a subset of source methods",
                    ));
                }
            }
            pop_expect(stack, *src_iface_ty)?;
            stack.push(*dst_iface_ty);
        }
        InstructionV2::CallInterfaceAt {
            iface_ty,
            method_idx,
            source,
        } => {
            check_span(source)?;
            let TypeKind::Interface { methods, .. } =
                require_type(table, table.unwrap_named(*iface_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "CallInterfaceAt requires an Interface TypeId",
                ));
            };
            let sig = methods
                .get(*method_idx)
                .ok_or_else(|| invalid("E-IR-ITABLE", "interface method_idx out of bounds"))?;
            for &p in sig.params.iter().rev() {
                pop_expect(stack, p)?;
            }
            pop_expect(stack, *iface_ty)?;
            for &r in &sig.results {
                stack.push(r);
            }
        }
        InstructionV2::TypeAssertAt {
            src_iface_ty,
            target_ty,
            checked,
            source,
        } => {
            check_span(source)?;
            let TypeKind::Interface { .. } =
                require_type(table, table.unwrap_named(*src_iface_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "TypeAssertAt src_iface_ty must be Interface",
                ));
            };
            require_non_unit_type(table, *target_ty)?;
            pop_expect(stack, *src_iface_ty)?;
            stack.push(*target_ty);
            if *checked {
                stack.push(table.bool_id());
            }
        }
        InstructionV2::InterfaceTypeId(iface_ty) => {
            let TypeKind::Interface { .. } = require_type(table, table.unwrap_named(*iface_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "InterfaceTypeId requires an Interface TypeId",
                ));
            };
            pop_expect(stack, *iface_ty)?;
            stack.push(table.i64_id());
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// --- block_map ---
fn verify_maps(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::MapMake { map_ty } => {
            let TypeKind::Map { .. } = require_type(table, table.unwrap_named(*map_ty))? else {
                return Err(invalid("E-IR-TYPE", "MapMake requires a Map TypeId"));
            };
            stack.push(*map_ty);
        }
        InstructionV2::MapGetAt { map_ty, source } => {
            check_span(source)?;
            let TypeKind::Map { key, value } = *require_type(table, table.unwrap_named(*map_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "MapGetAt requires a Map TypeId"));
            };
            pop_expect(stack, key)?;
            pop_expect(stack, *map_ty)?;
            stack.push(value);
            stack.push(table.bool_id());
        }
        InstructionV2::MapSetAt { map_ty, source } => {
            check_span(source)?;
            let TypeKind::Map { key, value } = *require_type(table, table.unwrap_named(*map_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "MapSetAt requires a Map TypeId"));
            };
            pop_expect(stack, value)?;
            pop_expect(stack, key)?;
            pop_expect(stack, *map_ty)?;
        }
        InstructionV2::MapDeleteAt { map_ty, source } => {
            check_span(source)?;
            let TypeKind::Map { key, .. } = *require_type(table, table.unwrap_named(*map_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "MapDeleteAt requires a Map TypeId"));
            };
            pop_expect(stack, key)?;
            pop_expect(stack, *map_ty)?;
        }
        InstructionV2::MapLen(map_ty) => {
            let TypeKind::Map { .. } = require_type(table, table.unwrap_named(*map_ty))? else {
                return Err(invalid("E-IR-TYPE", "MapLen requires a Map TypeId"));
            };
            pop_expect(stack, *map_ty)?;
            stack.push(table.i64_id());
        }
        InstructionV2::MapEntriesAt {
            map_ty,
            keys_slice_ty,
            vals_slice_ty,
            source,
        } => {
            check_span(source)?;
            let TypeKind::Map { key, value } = *require_type(table, table.unwrap_named(*map_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "MapEntriesAt requires a Map TypeId"));
            };
            let TypeKind::Slice { elem: ke } = *require_type(table, *keys_slice_ty)? else {
                return Err(invalid("E-IR-TYPE", "MapEntriesAt keys must be Slice"));
            };
            let TypeKind::Slice { elem: ve } = *require_type(table, *vals_slice_ty)? else {
                return Err(invalid("E-IR-TYPE", "MapEntriesAt vals must be Slice"));
            };
            if ke != key || ve != value {
                return Err(invalid(
                    "E-IR-TYPE",
                    "MapEntriesAt slice element types do not match map key/value",
                ));
            }
            pop_expect(stack, *map_ty)?;
            stack.push(*keys_slice_ty);
            stack.push(*vals_slice_ty);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// --- block_pointer ---
fn verify_pointer_ops(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::GlobalCell { ptr_ty, source, .. } => {
            check_span(source)?;
            let TypeKind::Pointer { target, .. } = *require_type(table, *ptr_ty)? else {
                return Err(invalid("E-IR-TYPE", "GlobalCell requires a Pointer TypeId"));
            };
            require_non_unit_type(table, target)?;
            stack.push(*ptr_ty);
        }
        InstructionV2::StackAllocAt {
            ptr_ty,
            count_on_stack,
            source,
            ..
        }
        | InstructionV2::HeapAllocAt {
            ptr_ty,
            count_on_stack,
            source,
        } => {
            check_span(source)?;
            let TypeKind::Pointer { target, .. } = *require_type(table, *ptr_ty)? else {
                return Err(invalid("E-IR-TYPE", "Alloc requires a Pointer TypeId"));
            };
            require_non_unit_type(table, target)?;
            if *count_on_stack {
                pop_any_int(stack, table)?;
            }
            stack.push(*ptr_ty);
        }
        InstructionV2::HeapFreeAt { ptr_ty, source } => {
            check_span(source)?;
            if !matches!(require_type(table, *ptr_ty)?, TypeKind::Pointer { .. }) {
                return Err(invalid("E-IR-TYPE", "HeapFreeAt requires a Pointer TypeId"));
            }
            pop_expect(stack, *ptr_ty)?;
        }
        InstructionV2::MarkReadonly { ptr_ty } => {
            if !matches!(require_type(table, *ptr_ty)?, TypeKind::Pointer { .. }) {
                return Err(invalid(
                    "E-IR-TYPE",
                    "MarkReadonly requires a Pointer TypeId",
                ));
            }
            pop_expect(stack, *ptr_ty)?;
        }
        InstructionV2::LoadPtrAt { ptr_ty, source, .. } => {
            check_span(source)?;
            let TypeKind::Pointer { target, .. } = *require_type(table, *ptr_ty)? else {
                return Err(invalid("E-IR-TYPE", "LoadPtrAt requires a Pointer TypeId"));
            };
            require_non_unit_type(table, target)?;
            pop_expect(stack, *ptr_ty)?;
            stack.push(target);
        }
        InstructionV2::StorePtrAt { ptr_ty, source, .. } => {
            check_span(source)?;
            let TypeKind::Pointer { target, .. } = *require_type(table, *ptr_ty)? else {
                return Err(invalid("E-IR-TYPE", "StorePtrAt requires a Pointer TypeId"));
            };
            require_non_unit_type(table, target)?;
            pop_expect(stack, target)?;
            pop_expect(stack, *ptr_ty)?;
        }
        InstructionV2::PtrAddAt { ptr_ty, source } => {
            check_span(source)?;
            let TypeKind::Pointer {
                target,
                allow_arithmetic,
                ..
            } = *require_type(table, *ptr_ty)?
            else {
                return Err(invalid("E-IR-TYPE", "PtrAddAt requires a Pointer TypeId"));
            };
            if !allow_arithmetic {
                return Err(invalid(
                    "E-IR-PTR-ARITH",
                    "pointer arithmetic is disallowed on this pointer type",
                ));
            }
            require_non_unit_type(table, target)?;
            pop_any_int(stack, table)?;
            pop_expect(stack, *ptr_ty)?;
            stack.push(*ptr_ty);
        }
        InstructionV2::PtrDiffAt { ptr_ty, source } => {
            check_span(source)?;
            let TypeKind::Pointer {
                target,
                allow_arithmetic,
                ..
            } = *require_type(table, *ptr_ty)?
            else {
                return Err(invalid("E-IR-TYPE", "PtrDiffAt requires a Pointer TypeId"));
            };
            if !allow_arithmetic {
                return Err(invalid(
                    "E-IR-PTR-ARITH",
                    "pointer subtraction is disallowed on this pointer type",
                ));
            }
            require_non_unit_type(table, target)?;
            pop_expect(stack, *ptr_ty)?;
            pop_expect(stack, *ptr_ty)?;
            stack.push(table.i64_id());
        }
        InstructionV2::FieldPtr {
            ptr_ty,
            field_idx,
            out_ptr_ty,
        } => {
            let TypeKind::Pointer { target, .. } = *require_type(table, *ptr_ty)? else {
                return Err(invalid("E-IR-TYPE", "FieldPtr requires a Pointer TypeId"));
            };
            let TypeKind::Pointer {
                target: out_target, ..
            } = *require_type(table, *out_ptr_ty)?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "FieldPtr output must be a Pointer TypeId",
                ));
            };
            let resolved_target = table.unwrap_named(target);
            let field_ty = match require_type(table, resolved_target)? {
                TypeKind::Struct { fields, .. } => {
                    fields
                        .get(*field_idx)
                        .ok_or_else(|| invalid("E-IR-FIELD", "FieldPtr field_idx out of bounds"))?
                        .ty
                }
                TypeKind::Union { fields, .. } => {
                    fields
                        .get(*field_idx)
                        .ok_or_else(|| invalid("E-IR-FIELD", "FieldPtr union field out of bounds"))?
                        .ty
                }
                _ => {
                    return Err(invalid(
                        "E-IR-TYPE",
                        "FieldPtr target must be pointer to struct or union",
                    ));
                }
            };
            if field_ty != out_target {
                return Err(invalid(
                    "E-IR-TYPE",
                    "FieldPtr output pointer target does not match field type",
                ));
            }
            pop_expect(stack, *ptr_ty)?;
            stack.push(*out_ptr_ty);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// --- block_rc ---
fn verify_rc_refcell(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::RcNewAt { rc_ty, source, .. } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*rc_ty);
            let TypeKind::Rc { elem } = *require_type(table, resolved)? else {
                return Err(invalid("E-IR-RC", "RcNewAt requires Rc TypeId"));
            };
            pop_expect(stack, elem)?;
            stack.push(*rc_ty);
        }
        InstructionV2::RcClone { rc_ty } => {
            let resolved = table.unwrap_named(*rc_ty);
            if !matches!(require_type(table, resolved)?, TypeKind::Rc { .. }) {
                return Err(invalid("E-IR-RC", "RcClone requires Rc TypeId"));
            }
            pop_expect(stack, *rc_ty)?;
            stack.push(*rc_ty);
        }
        InstructionV2::RcDropAt { rc_ty, source } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*rc_ty);
            if !matches!(require_type(table, resolved)?, TypeKind::Rc { .. }) {
                return Err(invalid("E-IR-RC", "RcDropAt requires Rc TypeId"));
            }
            pop_expect(stack, *rc_ty)?;
        }
        InstructionV2::RcDerefAt { rc_ty, source } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*rc_ty);
            let TypeKind::Rc { elem } = *require_type(table, resolved)? else {
                return Err(invalid("E-IR-RC", "RcDerefAt requires Rc TypeId"));
            };
            pop_expect(stack, *rc_ty)?;
            stack.push(elem);
        }
        InstructionV2::RcAsPtrAt {
            rc_ty,
            out_ptr_ty,
            source,
        } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*rc_ty);
            let TypeKind::Rc { elem } = *require_type(table, resolved)? else {
                return Err(invalid("E-IR-RC", "RcAsPtrAt requires Rc TypeId"));
            };
            let TypeKind::Pointer { target, .. } =
                *require_type(table, table.unwrap_named(*out_ptr_ty))?
            else {
                return Err(invalid("E-IR-RC", "RcAsPtrAt out_ptr_ty must be Pointer"));
            };
            if target != elem {
                return Err(invalid(
                    "E-IR-RC",
                    "RcAsPtrAt pointer target must match Rc element type",
                ));
            }
            pop_expect(stack, *rc_ty)?;
            stack.push(*out_ptr_ty);
        }
        InstructionV2::RcStrongCount { rc_ty } => {
            let resolved = table.unwrap_named(*rc_ty);
            if !matches!(require_type(table, resolved)?, TypeKind::Rc { .. }) {
                return Err(invalid("E-IR-RC", "RcStrongCount requires Rc TypeId"));
            }
            pop_expect(stack, *rc_ty)?;
            stack.push(table.u64_id());
        }
        InstructionV2::RefCellNewAt { cell_ty, source } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*cell_ty);
            let TypeKind::RefCell { elem } = *require_type(table, resolved)? else {
                return Err(invalid(
                    "E-IR-REFCELL",
                    "RefCellNewAt requires RefCell TypeId",
                ));
            };
            pop_expect(stack, elem)?;
            stack.push(*cell_ty);
        }
        InstructionV2::RefCellBorrowAt {
            cell_ty,
            ptr_ty,
            mutable,
            source,
        } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*cell_ty);
            let TypeKind::RefCell { elem } = *require_type(table, resolved)? else {
                return Err(invalid(
                    "E-IR-REFCELL",
                    "RefCellBorrowAt requires RefCell TypeId",
                ));
            };
            let TypeKind::Pointer {
                target, qualifiers, ..
            } = *require_type(table, table.unwrap_named(*ptr_ty))?
            else {
                return Err(invalid(
                    "E-IR-REFCELL",
                    "RefCellBorrowAt ptr_ty must be Pointer",
                ));
            };
            if target != elem {
                return Err(invalid(
                    "E-IR-REFCELL",
                    "RefCellBorrowAt pointer target must match RefCell element type",
                ));
            }
            if *mutable && qualifiers.is_const {
                return Err(invalid(
                    "E-IR-REFCELL",
                    "mutable RefCell borrow cannot return a const pointer",
                ));
            }
            pop_expect(stack, *cell_ty)?;
            stack.push(*ptr_ty);
        }
        InstructionV2::RefCellReleaseAt {
            cell_ty, source, ..
        } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*cell_ty);
            if !matches!(require_type(table, resolved)?, TypeKind::RefCell { .. }) {
                return Err(invalid(
                    "E-IR-REFCELL",
                    "RefCellReleaseAt requires RefCell TypeId",
                ));
            }
            pop_expect(stack, *cell_ty)?;
        }
        InstructionV2::Drop => {
            stack.pop().ok_or_else(stack_err)?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// --- block_slice_string ---
fn verify_slice_string_ops(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::SliceMakeAt {
            slice_ty,
            has_cap,
            source,
        } => {
            check_span(source)?;
            if !matches!(require_type(table, *slice_ty)?, TypeKind::Slice { .. }) {
                return Err(invalid("E-IR-TYPE", "SliceMakeAt requires a Slice TypeId"));
            }
            if *has_cap {
                pop_any_int(stack, table)?;
            }
            pop_any_int(stack, table)?;
            stack.push(*slice_ty);
        }
        InstructionV2::SliceSubAt {
            slice_ty,
            has_max,
            source,
        } => {
            check_span(source)?;
            if !matches!(require_type(table, *slice_ty)?, TypeKind::Slice { .. }) {
                return Err(invalid("E-IR-TYPE", "SliceSubAt requires a Slice TypeId"));
            }
            if *has_max {
                pop_any_int(stack, table)?;
            }
            pop_any_int(stack, table)?;
            pop_any_int(stack, table)?;
            pop_expect(stack, *slice_ty)?;
            stack.push(*slice_ty);
        }
        InstructionV2::SliceLen(slice_ty) | InstructionV2::SliceCap(slice_ty) => {
            if !matches!(require_type(table, *slice_ty)?, TypeKind::Slice { .. }) {
                return Err(invalid("E-IR-TYPE", "SliceLen/Cap requires a Slice TypeId"));
            }
            pop_expect(stack, *slice_ty)?;
            stack.push(table.i64_id());
        }
        InstructionV2::SliceGetAt { slice_ty, source } => {
            check_span(source)?;
            let TypeKind::Slice { elem } = *require_type(table, *slice_ty)? else {
                return Err(invalid("E-IR-TYPE", "SliceGetAt requires a Slice TypeId"));
            };
            pop_any_int(stack, table)?;
            pop_expect(stack, *slice_ty)?;
            stack.push(elem);
        }
        InstructionV2::SliceSetAt { slice_ty, source } => {
            check_span(source)?;
            let TypeKind::Slice { elem } = *require_type(table, *slice_ty)? else {
                return Err(invalid("E-IR-TYPE", "SliceSetAt requires a Slice TypeId"));
            };
            pop_expect(stack, elem)?;
            pop_any_int(stack, table)?;
            pop_expect(stack, *slice_ty)?;
        }
        InstructionV2::SliceAppendAt { slice_ty, source } => {
            check_span(source)?;
            let TypeKind::Slice { elem } = *require_type(table, *slice_ty)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "SliceAppendAt requires a Slice TypeId",
                ));
            };
            pop_expect(stack, elem)?;
            pop_expect(stack, *slice_ty)?;
            stack.push(*slice_ty);
        }
        InstructionV2::SliceCopyAt { slice_ty, source } => {
            check_span(source)?;
            if !matches!(require_type(table, *slice_ty)?, TypeKind::Slice { .. }) {
                return Err(invalid("E-IR-TYPE", "SliceCopyAt requires a Slice TypeId"));
            }
            pop_expect(stack, *slice_ty)?;
            pop_expect(stack, *slice_ty)?;
            stack.push(table.i64_id());
        }
        InstructionV2::StringLen => {
            pop_expect(stack, table.string_id())?;
            stack.push(table.i64_id());
        }
        InstructionV2::StringIndexAt { source } => {
            check_span(source)?;
            pop_any_int(stack, table)?;
            pop_expect(stack, table.string_id())?;
            stack.push(table.u8_id());
        }
        InstructionV2::StringSliceAt { source } => {
            check_span(source)?;
            pop_any_int(stack, table)?;
            pop_any_int(stack, table)?;
            pop_expect(stack, table.string_id())?;
            stack.push(table.string_id());
        }
        InstructionV2::StringConcatAt { source } => {
            check_span(source)?;
            pop_expect(stack, table.string_id())?;
            pop_expect(stack, table.string_id())?;
            stack.push(table.string_id());
        }
        InstructionV2::IntOpAt { ty, op, source, .. } => {
            check_span(source)?;
            if !matches!(require_type(table, *ty)?, TypeKind::Int { .. }) {
                return Err(invalid("E-IR-TYPE", "IntOpAt requires an integer TypeId"));
            }
            match op {
                IntOp::Neg | IntOp::BitNot => pop_expect(stack, *ty)?,
                IntOp::Shl | IntOp::Shr => {
                    pop_any_int(stack, table)?;
                    pop_expect(stack, *ty)?;
                }
                _ => {
                    pop_expect(stack, *ty)?;
                    pop_expect(stack, *ty)?;
                }
            }
            stack.push(*ty);
        }
        InstructionV2::FloatOpAt { ty, op, source } => {
            check_span(source)?;
            if !matches!(require_type(table, *ty)?, TypeKind::Float { .. }) {
                return Err(invalid("E-IR-TYPE", "FloatOpAt requires a float TypeId"));
            }
            pop_expect(stack, *ty)?;
            if *op != FloatOp::Neg {
                pop_expect(stack, *ty)?;
            }
            stack.push(*ty);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// --- function ---
fn collect_locals(func: &FunctionIrV2, table: &TypeTable) -> DiagnosticResult<Vec<Option<TypeId>>> {
    if func.params.len() > MAX_LOCAL_SLOTS {
        return Err(invalid("E-IR-PARAMETERS", "parameter count exceeds limit"));
    }
    for &p in &func.params {
        require_non_unit_type(table, p)?;
    }
    let mut locals: Vec<Option<TypeId>> = func.params.iter().copied().map(Some).collect();
    for inst in func.blocks.iter().flat_map(|b| &b.instructions) {
        if let InstructionV2::Local(slot, ty) = *inst {
            if slot >= MAX_LOCAL_SLOTS {
                return Err(invalid("E-IR-LOCAL", "local slot index exceeds limit"));
            }
            require_non_unit_type(table, ty)?;
            if slot >= locals.len() {
                locals.resize(slot + 1, None);
            }
            if locals[slot].replace(ty).is_some() {
                return Err(invalid("E-IR-LOCAL", "local slot declared multiple times"));
            }
        }
    }
    Ok(locals)
}

fn verify_itables(
    itables: &[ITableDef],
    table: &TypeTable,
    functions: &[FunctionIrV2],
) -> DiagnosticResult<()> {
    for it in itables {
        let iface_resolved = table.unwrap_named(it.interface_ty);
        let TypeKind::Interface { methods, .. } = require_type(table, iface_resolved)? else {
            return Err(invalid(
                "E-IR-ITABLE",
                "ITable interface_ty must refer to an Interface TypeId",
            ));
        };
        let concrete_kind = require_non_unit_type(table, it.concrete_ty)?;
        if matches!(concrete_kind, TypeKind::Interface { .. }) {
            return Err(invalid(
                "E-IR-ITABLE",
                "ITable concrete_ty cannot be an Interface",
            ));
        }
        if it.methods.len() != methods.len() {
            return Err(invalid(
                "E-IR-ITABLE",
                "ITable method count does not match interface method set",
            ));
        }
        for (sig, &fn_idx) in methods.iter().zip(&it.methods) {
            let func = functions.get(fn_idx).ok_or_else(|| {
                invalid("E-IR-ITABLE", "ITable method function index out of bounds")
            })?;
            if func.params.len() != sig.params.len() + 1
                || func.params[0] != it.concrete_ty
                || func.params[1..] != sig.params[..]
                || func.results != sig.results
            {
                return Err(invalid(
                    "E-IR-ITABLE",
                    "ITable method signature does not match interface method signature",
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn verify_functions_with_imports(
    table: &TypeTable,
    functions: &[FunctionIrV2],
    itables: &[ITableDef],
    imports: Option<&[(Vec<TypeId>, Vec<TypeId>)]>,
) -> DiagnosticResult<()> {
    verify_itables(itables, table, functions)?;
    let mut names = BTreeSet::new();
    for func in functions {
        if !names.insert(func.name.as_str()) {
            return Err(invalid("E-IR-FUNCTIONS", "function names must be unique"));
        }
        for &ret_ty in &func.results {
            require_non_unit_type(table, ret_ty)?;
        }
        if func.entry >= func.blocks.len() {
            return Err(invalid(
                "E-IR-ENTRY-BLOCK",
                "entry does not refer to a block",
            ));
        }
        let locals = collect_locals(func, table)?;
        let mut effects = Vec::with_capacity(func.blocks.len());
        for (bidx, block) in func.blocks.iter().enumerate() {
            effects.push(
                verify_block_with_imports(block, func, &locals, table, functions, itables, imports)
                    .map_err(|mut diag| {
                        diag.note
                            .push(format!("in IR function `{}` block #{bidx}", func.name));
                        diag
                    })?,
            );
        }
        verify_initialization(func, &effects)?;
    }
    Ok(())
}

fn verify_initialization(func: &FunctionIrV2, effects: &[LocalEffects]) -> DiagnosticResult<()> {
    let mut incoming = vec![None; func.blocks.len()];
    let mut catch_reachable = vec![false; func.blocks.len()];
    let mut params = Slots::default();
    for slot in 0..func.params.len() {
        params.set(slot, true);
    }
    incoming[func.entry] = Some(params);
    let mut work = VecDeque::from([func.entry]);
    while let Some(block) = work.pop_front() {
        let inc_slots = incoming[block].expect("reachable block");
        let outgoing = effects[block].apply(inc_slots);
        // Propagate exact mid-block initialization state at each `TryPush` to its `catch_block`
        // so locals initialized only AFTER `TryPush` are NOT considered initialized in `catch_block`.
        let mut cur_slots = inc_slots;
        for inst in &func.blocks[block].instructions {
            match *inst {
                InstructionV2::Local(slot, _) => cur_slots.set(slot, false),
                InstructionV2::StoreLocal(slot) => cur_slots.set(slot, true),
                InstructionV2::TryPush { catch_block, .. } => {
                    if !catch_reachable[catch_block] {
                        catch_reachable[catch_block] = true;
                        work.push_back(catch_block);
                    }
                    match &mut incoming[catch_block] {
                        Some(prev) => {
                            if prev.intersect(cur_slots) {
                                work.push_back(catch_block);
                            }
                        }
                        slot @ None => {
                            *slot = Some(cur_slots);
                            work.push_back(catch_block);
                        }
                    }
                }
                _ => {}
            }
        }
        let recover_targets =
            func.blocks[block]
                .instructions
                .iter()
                .filter_map(|inst| match *inst {
                    InstructionV2::DeferPush {
                        recover_block: Some(rb),
                        ..
                    } => Some(rb),
                    _ => None,
                });
        for target in successors(func.blocks[block].terminator).chain(recover_targets) {
            if catch_reachable[block] && !catch_reachable[target] {
                catch_reachable[target] = true;
                work.push_back(target);
            }
            match &mut incoming[target] {
                Some(prev) => {
                    if prev.intersect(outgoing) {
                        work.push_back(target);
                    }
                }
                slot @ None => {
                    *slot = Some(outgoing);
                    work.push_back(target);
                }
            }
        }
    }
    for (bidx, (block, inc)) in func.blocks.iter().zip(incoming).enumerate() {
        let Some(mut init) = inc else { continue };
        for inst in &block.instructions {
            match *inst {
                InstructionV2::Local(slot, _) => init.set(slot, false),
                InstructionV2::StoreLocal(slot) => init.set(slot, true),
                InstructionV2::LoadLocal(slot) if !init.contains(slot) => {
                    return Err(invalid(
                        "E-IR-UNINITIALIZED",
                        "local must be initialized on every path before it is loaded",
                    ));
                }
                InstructionV2::CatchValue { .. } if !catch_reachable[bidx] => {
                    return Err(invalid(
                        "E-IR-EXCEPTION",
                        "CatchValue is only valid inside a block reachable from TryPush",
                    ));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

// --- helpers ---
fn require_type(table: &TypeTable, ty: TypeId) -> DiagnosticResult<&TypeKind> {
    table.get(ty).ok_or_else(|| {
        invalid(
            "E-IR-TYPE-ID",
            "instruction refers to an out-of-bounds TypeId",
        )
    })
}

fn require_non_unit_type(table: &TypeTable, ty: TypeId) -> DiagnosticResult<&TypeKind> {
    let kind = require_type(table, ty)?;
    if matches!(kind, TypeKind::Unit) {
        return Err(invalid(
            "E-IR-TYPE",
            "value slot or signature cannot be unit",
        ));
    }
    Ok(kind)
}

fn check_span(span: &SourceSpan) -> DiagnosticResult<()> {
    if span.start > span.end || validate_logical_path(&span.file).is_err() {
        return Err(invalid(
            "E-IR-SOURCE-SPAN",
            "source span must use an ordered range and a project-relative file path",
        ));
    }
    Ok(())
}

fn pop_any_int(stack: &mut Vec<TypeId>, table: &TypeTable) -> DiagnosticResult<()> {
    let ty = stack.pop().ok_or_else(stack_err)?;
    if !matches!(require_type(table, ty)?, TypeKind::Int { .. }) {
        return Err(invalid("E-IR-TYPE", "operand must have an integer TypeId"));
    }
    Ok(())
}

fn find_dyn_type_id(table: &TypeTable) -> DiagnosticResult<TypeId> {
    table
        .entries()
        .iter()
        .position(|k| matches!(k, TypeKind::DynValue))
        .map(|i| TypeId(i as u32))
        .ok_or_else(|| {
            invalid(
                "E-IR-DYN",
                "DynValue instruction requires a TypeKind::DynValue entry in TypeTable",
            )
        })
}

fn pop_dyn(stack: &mut Vec<TypeId>, table: &TypeTable) -> DiagnosticResult<()> {
    let ty = stack.pop().ok_or_else(stack_err)?;
    if !matches!(
        require_type(table, table.unwrap_named(ty))?,
        TypeKind::DynValue
    ) {
        return Err(invalid("E-IR-DYN", "operand must have TypeKind::DynValue"));
    }
    Ok(())
}

fn cast_is_valid(table: &TypeTable, from: &TypeKind, to: &TypeKind, mode: CastMode) -> bool {
    match mode {
        CastMode::IntToInt => {
            matches!(from, TypeKind::Int { .. }) && matches!(to, TypeKind::Int { .. })
        }
        CastMode::IntToFloat => {
            matches!(from, TypeKind::Int { .. }) && matches!(to, TypeKind::Float { .. })
        }
        CastMode::FloatToIntC11 | CastMode::FloatToIntGo => {
            matches!(from, TypeKind::Float { .. }) && matches!(to, TypeKind::Int { .. })
        }
        CastMode::FloatToFloat => {
            matches!(from, TypeKind::Float { .. }) && matches!(to, TypeKind::Float { .. })
        }
        CastMode::ScalarToBool => {
            matches!(
                from,
                TypeKind::Bool
                    | TypeKind::Int { .. }
                    | TypeKind::Float { .. }
                    | TypeKind::Complex { .. }
                    | TypeKind::Pointer { .. }
                    | TypeKind::Func { .. }
            ) && matches!(to, TypeKind::Bool)
        }
        CastMode::BoolToInt => matches!(from, TypeKind::Bool) && matches!(to, TypeKind::Int { .. }),
        CastMode::FloatToComplex => {
            matches!(from, TypeKind::Float { .. }) && matches!(to, TypeKind::Complex { .. })
        }
        CastMode::ComplexToComplex => {
            matches!(from, TypeKind::Complex { .. }) && matches!(to, TypeKind::Complex { .. })
        }
        CastMode::PtrToPtr => {
            matches!(to, TypeKind::Pointer { .. })
                && matches!(from, TypeKind::Pointer { .. } | TypeKind::Array { .. })
                // C11 6.3.2.1p3 function-designator decay: a function
                // reference (Func) retypes to a pointer to that function.
                || match (from, to) {
                    (
                        TypeKind::Func { .. },
                        TypeKind::Pointer {
                            target: func_target, ..
                        },
                    ) => matches!(table.get(*func_target), Some(TypeKind::Func { .. })),
                    _ => false,
                }
        }
        CastMode::PtrToInt => {
            matches!(from, TypeKind::Pointer { .. }) && matches!(to, TypeKind::Int { .. })
        }
        CastMode::IntToPtr => {
            matches!(from, TypeKind::Int { .. }) && matches!(to, TypeKind::Pointer { .. })
        }
        CastMode::BytesToString => {
            matches!(from, TypeKind::Slice { elem } if matches!(table.get(*elem), Some(TypeKind::Int { width: IntWidth::I8, signed: false })))
                && matches!(to, TypeKind::String)
        }
        CastMode::StringToBytes => {
            matches!(from, TypeKind::String)
                && matches!(to, TypeKind::Slice { elem } if matches!(table.get(*elem), Some(TypeKind::Int { width: IntWidth::I8, signed: false })))
        }
        CastMode::RunesToString => {
            matches!(from, TypeKind::Slice { elem } if matches!(table.get(*elem), Some(TypeKind::Int { width: IntWidth::I32, signed: true })))
                && matches!(to, TypeKind::String)
        }
        CastMode::StringToRunes => {
            matches!(from, TypeKind::String)
                && matches!(to, TypeKind::Slice { elem } if matches!(table.get(*elem), Some(TypeKind::Int { width: IntWidth::I32, signed: true })))
        }
        CastMode::StrToPtr => {
            matches!(from, TypeKind::String)
                && matches!(to, TypeKind::Pointer { target, .. } if matches!(table.get(*target), Some(TypeKind::Int { width: IntWidth::I8, .. })))
        }
        CastMode::RuneToString => {
            matches!(from, TypeKind::Int { .. }) && matches!(to, TypeKind::String)
        }
        CastMode::ChanToDir => {
            matches!(
                (from, to),
                (
                    TypeKind::Chan {
                        elem: e1,
                        dir: ChanDir::Both
                    },
                    TypeKind::Chan { elem: e2, .. }
                ) if e1 == e2
            )
        }
    }
}

fn local_type(locals: &[Option<TypeId>], slot: usize) -> DiagnosticResult<TypeId> {
    locals.get(slot).copied().flatten().ok_or_else(|| {
        invalid(
            "E-IR-LOCAL",
            "instruction refers to an undeclared local slot",
        )
    })
}

fn pop_expect(stack: &mut Vec<TypeId>, expected: TypeId) -> DiagnosticResult<()> {
    let actual = stack.pop().ok_or_else(stack_err)?;
    if actual != expected {
        return Err(invalid(
            "E-IR-TYPE",
            &format!(
                "operand has the wrong type: expected {:?} actual {:?}",
                expected, actual
            ),
        ));
    }
    Ok(())
}

fn stack_err() -> Box<Diagnostic> {
    invalid(
        "E-IR-SHAPE",
        "operand stack does not match the instructions or terminator",
    )
}

fn invalid(code: &str, message: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(
        code,
        message,
        "rebuild the program with a matching IR v2 compiler",
    )
}

fn successors(term: TerminatorV2) -> impl Iterator<Item = usize> {
    let targets = match term {
        TerminatorV2::Return { .. } => [None, None],
        TerminatorV2::Jump { target } => [Some(target), None],
        TerminatorV2::Branch { if_true, if_false } => [Some(if_true), Some(if_false)],
    };
    targets.into_iter().flatten()
}

// --- ir ---
/// Pure default entry-point signature policy derived from profile family.
pub fn default_entry_policy(language_profile: &str) -> EntrySignaturePolicy {
    if language_profile.starts_with("go")
        || language_profile.starts_with("py")
        || language_profile.starts_with("rust")
    {
        EntrySignaturePolicy::UnitReturn
    } else {
        EntrySignaturePolicy::I32Return
    }
}

pub fn verify_ir_v2(
    program: ProgramIrV2,
    language_profile: &str,
) -> DiagnosticResult<VerifiedIrV2> {
    verify_ir_v2_with_policy(
        program,
        language_profile,
        default_entry_policy(language_profile),
    )
}

pub fn verify_ir_v2_with_policy(
    program: ProgramIrV2,
    language_profile: &str,
    entry_policy: EntrySignaturePolicy,
) -> DiagnosticResult<VerifiedIrV2> {
    verify_ir_v2_inner(program, language_profile, entry_policy, true)
}

/// Verifies an IR v2 program used as a library linked against a V3 (`SsaModule`) entry point.
pub fn verify_ir_v2_library(
    program: ProgramIrV2,
    language_profile: &str,
) -> DiagnosticResult<VerifiedIrV2> {
    verify_ir_v2_inner(
        program,
        language_profile,
        EntrySignaturePolicy::AnyScalarOrUnit,
        false,
    )
}

fn verify_ir_v2_inner(
    program: ProgramIrV2,
    language_profile: &str,
    entry_policy: EntrySignaturePolicy,
    require_main: bool,
) -> DiagnosticResult<VerifiedIrV2> {
    if program.target != TARGET_NATIVE {
        return Err(Diagnostic::target_limitation(
            "E-IR-TARGET",
            "IR v2 target is not supported",
            "build the program for native",
        ));
    }
    if language_profile.is_empty() {
        return Err(invalid(
            "E-IR-PROFILE",
            "IR v2 requires a non-empty language profile",
        ));
    }
    if program.data_model_version != DATA_MODEL_VERSION
        || program.numeric_semantics_version != NUMERIC_SEMANTICS_VERSION
        || program.type_rules_version != TYPE_RULES_VERSION
    {
        return Err(invalid(
            "E-IR-DIGEST",
            "IR v2 metadata versions do not match the supported target model",
        ));
    }
    program.type_table.validate()?;
    if program.type_table_digest != program.type_table.digest()
        || program.aggregate_layout_digest != program.type_table.aggregate_layout_digest()
    {
        return Err(invalid(
            "E-IR-DIGEST",
            "IR v2 type table or aggregate layout digest mismatch",
        ));
    }

    if require_main {
        let entry_fn = program
            .functions
            .first()
            .ok_or_else(|| invalid("E-IR-NO-ENTRY", "program contains no functions"))?;
        if entry_fn.name != "main" {
            return Err(invalid("E-IR-ENTRY", "entry function must be named main"));
        }
        if !entry_fn.params.is_empty() {
            return Err(invalid(
                "E-IR-ENTRY-SIGNATURE",
                "main cannot have parameters",
            ));
        }
        match entry_policy {
            EntrySignaturePolicy::I32Return => {
                if entry_fn.results.len() != 1
                    || !matches!(
                        program.type_table.get(entry_fn.results[0]),
                        Some(TypeKind::Int {
                            width: IntWidth::I32,
                            signed: true
                        })
                    )
                {
                    return Err(invalid(
                        "E-IR-ENTRY",
                        &format!("{language_profile} main must return int (i32)"),
                    ));
                }
            }
            EntrySignaturePolicy::UnitReturn => {
                if !entry_fn.results.is_empty() {
                    return Err(invalid(
                        "E-IR-ENTRY",
                        &format!("{language_profile} main must have no return values"),
                    ));
                }
            }
            EntrySignaturePolicy::AnyScalarOrUnit => {
                if entry_fn.results.len() > 1 {
                    return Err(invalid(
                        "E-IR-ENTRY",
                        &format!("{language_profile} main must return at most one scalar value"),
                    ));
                }
                if let Some(&ret_ty) = entry_fn.results.first() {
                    if !matches!(
                        program.type_table.get(ret_ty),
                        Some(TypeKind::Int { .. } | TypeKind::Float { .. } | TypeKind::Bool)
                    ) {
                        return Err(invalid(
                            "E-IR-ENTRY",
                            &format!("{language_profile} main return type must be scalar or unit"),
                        ));
                    }
                }
            }
        }
    }

    verify_itables(&program.itables, &program.type_table, &program.functions)?;

    let mut names = BTreeSet::new();
    for func in &program.functions {
        if !names.insert(func.name.as_str()) {
            return Err(invalid("E-IR-FUNCTIONS", "function names must be unique"));
        }
        for &ret_ty in &func.results {
            require_non_unit_type(&program.type_table, ret_ty)?;
        }
        if func.entry >= func.blocks.len() {
            return Err(invalid(
                "E-IR-ENTRY-BLOCK",
                "entry does not refer to a block",
            ));
        }
        // Reachability is reported by `v2::analysis::ControlFlowGraph` but is
        // NOT a hard verify gate yet: existing frontends still emit dead blocks
        // (e.g. go1 block 9 in `query symbols` fixtures), so enforcing it here
        // would reject every currently-valid program. Wire it in once frontends
        // clean up unreachable blocks.
        let locals = collect_locals(func, &program.type_table)?;
        let mut effects = Vec::with_capacity(func.blocks.len());
        for (bidx, block) in func.blocks.iter().enumerate() {
            // Whole-program native-external imports (AC-NATIVE-07): when present,
            // `CallExtern` sites resolve against `extern_imports` (native library
            // symbols to be resolved by the downstream native linker) instead of
            // being forbidden as unlinked.
            let extern_imps: Vec<(Vec<TypeId>, Vec<TypeId>)> = program
                .extern_imports
                .iter()
                .map(|i| (i.params.clone(), i.results.clone()))
                .collect();
            let imps_ref = if extern_imps.is_empty() {
                None
            } else {
                Some(extern_imps.as_slice())
            };
            effects.push(
                verify_block_with_imports(
                    block,
                    func,
                    &locals,
                    &program.type_table,
                    &program.functions,
                    &program.itables,
                    imps_ref,
                )
                .map_err(|mut diag| {
                    diag.note.push(format!(
                        "in IR function `{}` block #{bidx} (insts={}, term={:?})",
                        func.name,
                        block.instructions.len(),
                        block.terminator
                    ));
                    diag
                })?,
            );
        }
        verify_initialization(func, &effects)?;
    }

    Ok(VerifiedIrV2 {
        program,
        language_profile: language_profile.to_owned(),
    })
}

// --- types_state ---
const SLOT_WORDS: usize = MAX_LOCAL_SLOTS / 64;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Slots([u64; SLOT_WORDS]);

impl Default for Slots {
    fn default() -> Self {
        Self([0; SLOT_WORDS])
    }
}

impl Slots {
    fn contains(self, slot: usize) -> bool {
        self.0[slot / 64] & (1 << (slot % 64)) != 0
    }

    fn set(&mut self, slot: usize, value: bool) {
        let mask = 1 << (slot % 64);
        let word = &mut self.0[slot / 64];
        if value {
            *word |= mask;
        } else {
            *word &= !mask;
        }
    }

    fn intersect(&mut self, other: Self) -> bool {
        let prev = *self;
        for (w, ow) in self.0.iter_mut().zip(other.0) {
            *w &= ow;
        }
        *self != prev
    }
}

#[derive(Default)]
struct LocalEffects {
    writes: Slots,
    initialized: Slots,
}

impl LocalEffects {
    fn write(&mut self, slot: usize, initialized: bool) {
        self.writes.set(slot, true);
        self.initialized.set(slot, initialized);
    }

    fn apply(&self, mut incoming: Slots) -> Slots {
        for (idx, word) in incoming.0.iter_mut().enumerate() {
            *word = (*word & !self.writes.0[idx]) | self.initialized.0[idx];
        }
        incoming
    }
}
