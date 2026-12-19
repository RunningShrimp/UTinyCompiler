//! Provenance replay for one verified block.
//!
//! Each instruction updates an Option<Origin> stack and per-local origin
//! slots. The replay is deliberately conservative: anything the model does not
//! understand drops provenance instead of guessing.

use super::super::block::StackDelta;
use super::Origin;
use super::errors::ownership_error;
use crate::v2::inst::{FunctionIrV2, InstructionV2};
use crate::v2::module::{ExportFunc, ModuleIrV2};
use crate::v2::types::*;
use utiny_core::diagnostic::DiagnosticResult;

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_instruction(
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
        cur @ (InstructionV2::CallDirect { .. } | InstructionV2::CallDirectVariadic { .. }) => {
            let (InstructionV2::CallDirect { function }
            | InstructionV2::CallDirectVariadic { function, .. }) = *cur
            else {
                return Ok(());
            };
            let tail = match cur {
                InstructionV2::CallDirectVariadic { tail, .. } => *tail as usize,
                _ => 0,
            };
            if let Some(callee) = module.functions.get(function) {
                for _ in 0..callee.params.len() + tail {
                    pop_origin(stack);
                }
                for _ in 0..callee.results.len() {
                    stack.push(None);
                }
            }
        }
        cur @ (InstructionV2::CallExtern { .. } | InstructionV2::CallExternVariadic { .. }) => {
            let (InstructionV2::CallExtern { import_idx }
            | InstructionV2::CallExternVariadic { import_idx, .. }) = *cur
            else {
                return Ok(());
            };
            let tail = match cur {
                InstructionV2::CallExternVariadic { tail, .. } => *tail as usize,
                _ => 0,
            };
            let Some((params, results)) = import_sigs.get(import_idx) else {
                return Ok(());
            };
            let symbol = module
                .imports
                .get(import_idx)
                .map(|i| i.symbol.as_str())
                .unwrap_or("");
            let mut args = Vec::with_capacity(params.len() + tail);
            for _ in 0..params.len() + tail {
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
        cur @ (InstructionV2::CallIndirectAt { func_ty, .. }
        | InstructionV2::CallIndirectVariadic { func_ty, .. }) => {
            let tail = match cur {
                InstructionV2::CallIndirectVariadic { tail, .. } => *tail as usize,
                _ => 0,
            };
            if let Some(TypeKind::Func {
                params, results, ..
            }) = module.local_type_table.get(*func_ty)
            {
                for _ in 0..params.len() + 1 + tail {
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
