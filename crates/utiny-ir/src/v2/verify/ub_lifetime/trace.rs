//! Provenance replay for one verified block (temporal safety).
//!
//! Each instruction updates an Option<site> stack and per-local site slots
//! plus a set of definitely-freed allocation sites. The replay mirrors the
//! ownership pass: anything the model does not understand drops provenance
//! instead of guessing, so unknown values never produce a finding.

use std::collections::BTreeSet;

use super::super::block::StackDelta;
use super::errors::{double_free, uninitialized_read, use_after_free};
use crate::v2::inst::{CastMode, FunctionIrV2, InstructionV2};
use crate::v2::module::ModuleIrV2;
use crate::v2::types::*;
use utiny_core::diagnostic::DiagnosticResult;

/// Synthetic origin for parameter slots: parameters enter a function as
/// tracked values so an interprocedural free effect (a callee releasing its
/// parameter) can flow back to the caller's allocation site.
pub(super) const PARAM_SITE_BASE: u32 = 1 << 30;

pub(super) fn param_site(k: usize) -> u32 {
    PARAM_SITE_BASE + k as u32
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BlockState {
    pub(super) locals: Vec<Option<u32>>,
    pub(super) freed: BTreeSet<u32>,
    pub(super) initialized: BTreeSet<u32>,
}

impl BlockState {
    /// Definite-only join: locals keep an origin only when both paths agree;
    /// a site stays freed or initialized only when every predecessor agrees.
    pub(super) fn merge(&self, incoming: &BlockState) -> BlockState {
        let locals = self
            .locals
            .iter()
            .zip(incoming.locals.iter())
            .map(|(a, b)| if a == b { *a } else { None })
            .collect();
        let freed = self.freed.intersection(&incoming.freed).copied().collect();
        let initialized = self
            .initialized
            .intersection(&incoming.initialized)
            .copied()
            .collect();
        BlockState {
            locals,
            freed,
            initialized,
        }
    }
}

/// Whether an extern import produces heap memory that participates in the
/// temporal lifecycle (same family table as the ownership pass).
pub(super) fn allocation_site(symbol: &str) -> bool {
    match symbol {
        "malloc" | "calloc" | "realloc" | "aligned_alloc" | "strdup" => true,
        s if s.starts_with("utiny_rt_") && (s.contains("alloc") || s.contains("new")) => true,
        s if s.starts_with("utiny_alloc") => true,
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_instruction(
    inst: &InstructionV2,
    delta: StackDelta,
    module: &ModuleIrV2,
    import_sigs: &[(Vec<TypeId>, Vec<TypeId>)],
    summaries: &[BTreeSet<usize>],
    func: &FunctionIrV2,
    state: &mut BlockState,
    stack: &mut Vec<Option<u32>>,
    site: u32,
    report: bool,
) -> DiagnosticResult<()> {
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
        InstructionV2::HeapAllocAt { count_on_stack, .. } => {
            if *count_on_stack {
                pop(stack);
            }
            stack.push(Some(site));
        }
        InstructionV2::HeapFreeAt { source, .. } => {
            if let Some(known) = pop(stack) {
                if state.freed.contains(&known) && report {
                    return Err(double_free(func, known, Some(source)));
                }
                state.freed.insert(known);
            }
        }
        InstructionV2::MarkReadonly { .. } => {
            pop(stack);
        }
        InstructionV2::LoadPtrAt { source, .. } => {
            if let Some(known) = pop(stack) {
                if state.freed.contains(&known) && report {
                    return Err(use_after_free(func, known, Some(source)));
                }
                if !state.initialized.contains(&known) && report {
                    return Err(uninitialized_read(func, known, Some(source)));
                }
            }
            stack.push(None);
        }
        InstructionV2::StorePtrAt { source, .. } => {
            pop(stack);
            if let Some(known) = pop(stack) {
                if state.freed.contains(&known) && report {
                    return Err(use_after_free(func, known, Some(source)));
                }
                state.initialized.insert(known);
            }
        }
        InstructionV2::PtrAddAt { .. } => {
            pop(stack);
            let base = pop(stack);
            stack.push(base);
        }
        InstructionV2::PtrDiffAt { .. } => {
            pop(stack);
            pop(stack);
            stack.push(None);
        }
        InstructionV2::FieldPtr { .. }
        | InstructionV2::WrapNamed { .. }
        | InstructionV2::UnwrapNamed { .. } => {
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
            if let Some(frees) = summaries.get(*function) {
                for (k, arg) in args.iter().enumerate() {
                    if !frees.contains(&k) {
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
            for _ in 0..callee.results.len() {
                stack.push(None);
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
                    pop(stack);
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

fn release_extern(
    freed: &mut BTreeSet<u32>,
    func: &FunctionIrV2,
    args: &[Option<u32>],
    report: bool,
) -> DiagnosticResult<()> {
    for known in args.iter().flatten() {
        if freed.contains(known) && report {
            return Err(double_free(func, *known, None));
        }
    }
    for known in args.iter().flatten() {
        freed.insert(*known);
    }
    Ok(())
}

fn generic_effect(delta: StackDelta, stack: &mut Vec<Option<u32>>) {
    let pushes = delta.after.saturating_sub(delta.before);
    let pops = delta.before.saturating_sub(delta.after);
    for _ in 0..pops {
        stack.pop();
    }
    if pushes == 0 && pops == 0 {
        // Depth-preserving shuffle: the lifecycle can no longer be tracked,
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

fn pop(stack: &mut Vec<Option<u32>>) -> Option<u32> {
    stack.pop().flatten()
}

fn set_local(locals: &mut [Option<u32>], slot: usize, value: Option<u32>) {
    if let Some(local) = locals.get_mut(slot) {
        *local = value;
    }
}
