//! Snapshot-based guard validation for loop-exit initialization merges.
//!
//! A condition guard carried by the linear fall-through path may be kept on a
//! loop exit only when every break/continue snapshot on which the local is not
//! initialized makes that guard condition false.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Merges loop break/continue snapshots (and the conditional linear
    /// fall-through path) into the loop-exit state.
    pub(in crate::c11::body) fn merge_loop_exit(
        &mut self,
        ctx: &LoopCtx,
        continue_paths: bool,
        include_fall_through: bool,
        branch_span: &Range<usize>,
    ) {
        let (snaps, zero_flags) = if continue_paths {
            (&ctx.continue_inits, &ctx.continue_zero_flags)
        } else {
            (&ctx.break_inits, &ctx.break_zero_flags)
        };
        self.merge_break_inits(snaps, include_fall_through, branch_span, false, zero_flags);
    }
}

pub(super) fn guard_false_on_snapshot(
    guard: &str,
    snap_idx: usize,
    snaps: &[InitSnap],
    zero_flags: &[BTreeSet<String>],
) -> bool {
    guard
        .split('&')
        .filter(|seg| !seg.is_empty())
        .any(|seg| segment_false_on_snapshot(seg, snap_idx, snaps, zero_flags))
}

fn segment_false_on_snapshot(
    seg: &str,
    snap_idx: usize,
    snaps: &[InitSnap],
    zero_flags: &[BTreeSet<String>],
) -> bool {
    let zero = zero_flags.get(snap_idx);
    let is_zero = |name: &str| {
        zero.is_some_and(|z| z.contains(name))
            || snapshot_entry(snaps, snap_idx, name)
                .is_some_and(|&(_, dnull, fact)| dnull || fact.is_zero())
    };
    if let Some(name) = seg
        .strip_prefix("$cond:v:")
        .and_then(|rest| rest.strip_suffix(":T"))
    {
        return is_zero(name);
    }
    if let Some(name) = seg
        .strip_prefix("$cond:v:")
        .and_then(|rest| rest.strip_suffix(":F"))
    {
        return snapshot_entry(snaps, snap_idx, name)
            .is_some_and(|&(_, dnull, fact)| !dnull && fact.is_nonzero());
    }
    if seg.starts_with('$') || seg.contains(':') {
        return false;
    }
    is_zero(seg)
}

fn snapshot_entry<'a>(
    snaps: &'a [InitSnap],
    snap_idx: usize,
    name: &str,
) -> Option<&'a InitSnapEntry> {
    snaps
        .get(snap_idx)?
        .iter()
        .rev()
        .find_map(|sc| sc.get(name))
}
