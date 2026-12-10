//! Depth-preserving replay helpers shared by the fallback arms of the
//! UB lifecycle trace walker (T30 heap-alias refactor: moved out of
//! trace.rs to keep the walker under the 300-line ratchet).
use crate::v2::inst::FunctionIrV2;

use super::super::block::StackDelta;
use super::errors::double_free;
use std::collections::BTreeSet;
use utiny_core::diagnostic::DiagnosticResult;

pub(super) fn release_extern(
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

pub(super) fn generic_effect(delta: StackDelta, stack: &mut Vec<Option<u32>>) {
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

pub(super) fn pop(stack: &mut Vec<Option<u32>>) -> Option<u32> {
    stack.pop().flatten()
}

pub(super) fn set_local(locals: &mut [Option<u32>], slot: usize, value: Option<u32>) {
    if let Some(local) = locals.get_mut(slot) {
        *local = value;
    }
}
