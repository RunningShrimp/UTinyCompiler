//! Call-site summary transport for interprocedural heap effects.
//!
//! Each call site replays its callee summary: proven-null arguments
//! reject immediately (T28), definite parameter releases flow back to
//! the caller's allocation (T27), pointee releases resolve against the
//! caller-side content record (p51e), and out-of-bounds parameter reach
//! is checked against the caller-side allocation length. A pointee
//! release whose argument is the caller's own parameter and whose
//! content record does not resolve re-exports the effect for that
//! parameter (T33), so the release rides through arbitrarily many
//! passthrough callers. A callee that instead writes through its own
//! cell parameter invalidates the caller-side record for that argument
//! (T34), so a later release through the cell resolves to unknown and
//! stays clean.

use super::errors::{double_free, null_arg, out_of_bounds};
use super::origins::{NULL_ORIGIN, is_param_origin, param_index};
use super::state::BlockState;
use super::summary::FuncSummary;
use crate::v2::inst::FunctionIrV2;
use utiny_core::diagnostic::DiagnosticResult;

pub(super) fn transport(
    func: &FunctionIrV2,
    callee: usize,
    args: &[Option<u32>],
    summaries: &[FuncSummary],
    state: &mut BlockState,
    report: bool,
) -> DiagnosticResult<()> {
    let Some(summary) = summaries.get(callee) else {
        return Ok(());
    };
    for (k, arg) in args.iter().enumerate() {
        if summary.deref.contains(&k) && arg == &Some(NULL_ORIGIN) && report {
            return Err(null_arg(func, callee, k, None));
        }
        if let Some(reach) = summary.param_reach.get(&k) {
            if let Some(known) = arg {
                if let Some(len) = state.alloc_len.get(known) {
                    if *reach as u64 > *len && report {
                        return Err(out_of_bounds(func, *known, *reach, *len, None));
                    }
                }
            }
        }
        if !summary.freed.contains(&k) && !summary.pointee_free_of.contains(&k) {
            continue;
        }
        let Some(known) = arg else {
            continue;
        };
        // An alias-free callee releases the argument's pointee: the
        // caller-side content record names it.
        let release = if summary.pointee_free_of.contains(&k) {
            let content = state.site_content.get(known).copied();
            // A pointee release whose argument is our own parameter and
            // whose content record does not resolve here rides through:
            // re-export it for our parameter (T33) so an outer caller
            // resolves the pointee against its own cell record.
            if content.is_none() && is_param_origin(*known) {
                state.pointee_free_of.insert(param_index(*known));
            }
            content
        } else {
            Some(*known)
        };
        let Some(release) = release else {
            continue;
        };
        if state.freed.contains(&release) && report {
            return Err(double_free(func, release, None));
        }
        state.freed.insert(release);
    }
    // T34: arguments whose cell the callee wrote through lose their
    // caller-side records -- the stale origin can no longer be resolved,
    // so a later release through the cell stays clean.
    for k in &summary.cell_writes {
        if let Some(known) = args.get(*k).copied().flatten() {
            state.site_content.remove(&known);
            state.heap_param_cells.remove(&known);
        }
    }
    Ok(())
}
