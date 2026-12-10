//! Provenance replay for one verified block (temporal safety).
//!
//! Each instruction updates an Option<site> stack and per-local site slots
//! plus a set of definitely-freed allocation sites. The replay mirrors the
//! ownership pass: anything the model does not understand drops provenance
//! instead of guessing, so unknown values never produce a finding.

use super::super::block::StackDelta;
use super::errors::{
    double_free, null_arg, null_deref, out_of_bounds, uninitialized_read, use_after_free,
};
use super::origins::{NULL_ORIGIN, is_param_origin};
use super::ptr_arith;
use super::replay_fallback::{generic_effect, pop, release_extern, set_local};
use super::state::{BlockState, allocation_site};
use super::summary::FuncSummary;
use crate::v2::inst::{CastMode, FunctionIrV2, InstructionV2};
use crate::v2::module::ModuleIrV2;
use crate::v2::types::*;
use utiny_core::diagnostic::DiagnosticResult;

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_instruction(
    inst: &InstructionV2,
    delta: StackDelta,
    module: &ModuleIrV2,
    import_sigs: &[(Vec<TypeId>, Vec<TypeId>)],
    summaries: &[FuncSummary],
    func: &FunctionIrV2,
    state: &mut BlockState,
    stack: &mut Vec<Option<u32>>,
    site: u32,
    report: bool,
    table: &TypeTable,
) -> DiagnosticResult<()> {
    // The last-const window only survives while nothing consumes the stack;
    // PtrAddAt consumes it deliberately (checked in its own arm).
    if delta.before != delta.after && !matches!(inst, InstructionV2::PtrAddAt { .. }) {
        state.last_const = None;
    }
    match inst {
        InstructionV2::Local(slot, _) => {
            set_local(&mut state.locals, *slot, None);
        }
        InstructionV2::LoadLocal(slot) => {
            stack.push(state.locals.get(*slot).copied().flatten());
        }
        InstructionV2::StoreLocal(slot) => {
            let value = pop(stack);
            set_local(&mut state.locals, *slot, value);
        }
        InstructionV2::StackAllocAt { count_on_stack, .. } => {
            if *count_on_stack {
                pop(stack);
            }
            stack.push(None);
        }
        InstructionV2::HeapAllocAt {
            ptr_ty,
            count_on_stack,
            ..
        } => {
            if *count_on_stack {
                pop(stack);
            } else {
                ptr_arith::record_alloc_len(state, table, site, *ptr_ty);
            }
            stack.push(Some(site));
        }
        InstructionV2::HeapFreeAt { source, .. } => {
            if let Some(known) = pop(stack) {
                if state.freed.contains(&known) && report {
                    return Err(double_free(func, known, Some(source)));
                }
                state.freed.insert(known);
                state.site_content.remove(&known);
            }
        }
        InstructionV2::MarkReadonly { .. } => {
            pop(stack);
        }
        InstructionV2::ConstNull(_) => {
            stack.push(Some(NULL_ORIGIN));
        }
        InstructionV2::LoadPtrAt { source, .. } => {
            if let Some(known) = pop(stack) {
                if known == NULL_ORIGIN && report {
                    return Err(null_deref(func, Some(source)));
                }
                if is_param_origin(known) {
                    state.deref_params.insert(known);
                }
                if state.freed.contains(&known) && report {
                    return Err(use_after_free(func, known, Some(source)));
                }
                if !state.initialized.contains(&known) && report {
                    return Err(uninitialized_read(func, known, Some(source)));
                }
                // Heap-alias null value flow: a definite-only content record
                // lets the loaded value inherit the stored origin (T30).
                stack.push(state.site_content.get(&known).copied());
            } else {
                stack.push(None);
            }
        }
        InstructionV2::StorePtrAt { source, .. } => {
            let stored = pop(stack);
            if let Some(base) = pop(stack) {
                if base == NULL_ORIGIN && report {
                    return Err(null_deref(func, Some(source)));
                }
                if is_param_origin(base) {
                    state.deref_params.insert(base);
                }
                if state.freed.contains(&base) && report {
                    return Err(use_after_free(func, base, Some(source)));
                }
                state.initialized.insert(base);
                // Definite-only content bookkeeping: an allocation site keeps
                // a stored origin only while every path stores the same one;
                // any other content (or an unknown store) clears the record.
                if let Some(value) = stored {
                    if !is_param_origin(value) || value == NULL_ORIGIN {
                        state.site_content.insert(base, value);
                    } else {
                        state.site_content.remove(&base);
                    }
                } else {
                    state.site_content.remove(&base);
                }
                if state.escaped.contains(&base) {
                    // The destination is itself observable from outside the
                    // function, so a value stored there escapes with it.
                    if let Some(value) = stored {
                        state.escaped.insert(value);
                    }
                }
            } else {
                // Unknown destination provenance: the stored pointer may now
                // live inside memory this analysis cannot see.
                if let Some(value) = stored {
                    state.escaped.insert(value);
                }
            }
        }
        InstructionV2::ConstInt { bits, .. } => {
            stack.push(None);
            state.last_const = Some(*bits as i64);
        }
        InstructionV2::PtrAddAt { ptr_ty, source } => {
            ptr_arith::ptr_add_at(func, state, stack, table, *ptr_ty, source, report)?;
        }
        InstructionV2::PtrDiffAt { .. } => {
            pop(stack);
            pop(stack);
            stack.push(None);
        }
        InstructionV2::FieldPtr { .. } => {
            // `&p->f` is a null-pointer dereference when `p` is provably
            // null (Miri-grade semantics: the pointer must point into a
            // live object even though no memory is read). The instruction
            // carries no source span, so the finding points at the function.
            let base = pop(stack);
            if base == Some(NULL_ORIGIN) && report {
                return Err(null_deref(func, None));
            }
            if let Some(known) = base {
                if is_param_origin(known) {
                    state.deref_params.insert(known);
                }
            }
            stack.push(base);
        }
        InstructionV2::WrapNamed { .. } | InstructionV2::UnwrapNamed { .. } => {
            let base = pop(stack);
            stack.push(base);
        }
        InstructionV2::CallDirect { function } => {
            let Some(callee) = module.functions.get(*function) else {
                return Ok(());
            };
            let mut args = Vec::with_capacity(callee.params.len());
            for _ in 0..callee.params.len() {
                args.push(pop(stack));
            }
            // args[i] now holds the argument passed for parameter i.
            // Passing an allocation to a callee may store or return it there,
            // so every argument origin escapes unless a summary proves the
            // callee definitely releases it (that fact is recorded below).
            for arg in args.iter().flatten() {
                state.escaped.insert(*arg);
            }
            if let Some(summaries) = summaries.get(*function) {
                for (k, arg) in args.iter().enumerate() {
                    // A proven-null constant flowing into a parameter the
                    // callee dereferences on every path is a definite crash.
                    if summaries.deref.contains(&k) && arg == &Some(NULL_ORIGIN) && report {
                        return Err(null_arg(func, *function, k, None));
                    }
                    // An allocation smaller than the callee's definite
                    // pointer-arithmetic reach is already out of bounds at
                    // the call site.
                    if let Some(reach) = summaries.param_reach.get(&k) {
                        if let Some(known) = arg {
                            if let Some(len) = state.alloc_len.get(known) {
                                if *reach as u64 > *len && report {
                                    return Err(out_of_bounds(func, *known, *reach, *len, None));
                                }
                            }
                        }
                    }
                    if !summaries.freed.contains(&k) {
                        continue;
                    }
                    let Some(known) = arg else {
                        continue;
                    };
                    if state.freed.contains(known) && report {
                        return Err(double_free(func, *known, None));
                    }
                    state.freed.insert(*known);
                }
            }
            // A single-result callee that returns the proven-null constant on
            // every path keeps that provenance: the caller's result stack slot
            // is null, so any later dereference reports against the caller.
            let null_produced = summaries
                .get(*function)
                .is_some_and(|s| s.returns_null && callee.results.len() == 1);
            for _ in 0..callee.results.len() {
                stack.push(if null_produced {
                    Some(NULL_ORIGIN)
                } else {
                    None
                });
            }
        }
        InstructionV2::CastAt {
            mode: CastMode::PtrToPtr,
            ..
        } => {
            // Pointer-to-pointer casts (implicit void* widening on free, user
            // casts) preserve the underlying allocation identity.
            let value = pop(stack);
            stack.push(value);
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
                args.push(pop(stack));
            }
            if symbol == "free" {
                release_extern(&mut state.freed, func, &args, report)?;
            } else {
                // A foreign callee may store, capture or return every
                // argument, so any tracked allocation escapes with it.
                for arg in args.iter().flatten() {
                    state.escaped.insert(*arg);
                }
            }
            let produced = if allocation_site(symbol) {
                Some(site)
            } else {
                None
            };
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
                    // The call target is unknown, so every popped origin may
                    // be stored or returned by it.
                    if let Some(known) = pop(stack) {
                        state.escaped.insert(known);
                    }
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
