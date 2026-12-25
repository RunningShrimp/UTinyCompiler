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
        self.merge_break_inits(
            snaps,
            include_fall_through,
            branch_span,
            false,
            zero_flags,
            None,
        );
    }

    /// True when `name` does not name an unstable local guard fact: plain
    /// automatic locals are usable, while block-scope static/volatile/atomic,
    /// poisoned or escaped local bindings are rejected. Non-local names and
    /// file-scope global bindings keep the existing condition-guard policy
    /// (unless the global itself is volatile/atomic/escaped/poisoned).
    pub(in crate::c11::body) fn stable_guard_local(&self, name: &str) -> bool {
        let Some(loc) = self.find_local(name) else {
            return true;
        };
        if !self.var_resolves_to_local(name) {
            return true;
        }
        self.guard_local_eligible(&loc, name)
    }

    fn guard_local_eligible(&self, loc: &Local, name: &str) -> bool {
        let body_start = self.tokens.first().map(|t| t.span.start);
        let body_end = self.tokens.last().map(|t| t.span.end);
        let is_body_local = body_start
            .zip(body_end)
            .is_some_and(|(s, e)| loc.declaration.start >= s && loc.declaration.end <= e);
        !(loc.is_static_or_global && is_body_local)
            && !loc.quals.is_volatile
            && !loc.quals.is_atomic
            && !loc.ty.is_poisoned()
            && !self.guard_escapes.contains_name(name)
    }

    /// True when every local referenced by `guard` is a stable guard local.
    pub(in crate::c11::body) fn guard_locals_allowed(&self, guard: &str) -> bool {
        guard_referenced_locals(guard)
            .into_iter()
            .all(|name| self.stable_guard_local(name))
    }

    /// Visible local names whose bindings cannot carry stable guard facts,
    /// for borrow-free validation while mutating scopes during a merge.
    pub(in crate::c11::body) fn unstable_guard_locals(&self) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut out = BTreeSet::new();
        for sc in self.scopes.iter().rev() {
            for (name, loc) in sc {
                if !seen.insert(name.clone()) || !self.var_resolves_to_local(name) {
                    continue;
                }
                if !self.guard_local_eligible(loc, name) {
                    out.insert(name.clone());
                }
            }
        }
        out
    }
}

/// True when no local referenced by `guard` is in `blocked`.
pub(in crate::c11::body) fn guard_locals_outside(guard: &str, blocked: &BTreeSet<String>) -> bool {
    guard_referenced_locals(guard)
        .into_iter()
        .all(|name| !blocked.contains(name))
}

/// Local names a guard segment depends on: a bare local name, or every
/// `v:<name>` lvalue inside a `$cond:<key>:<T|F>` tag's nested key.
pub(in crate::c11::body) fn guard_referenced_locals(guard: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for part in guard.split('&').filter(|seg| !seg.is_empty()) {
        if let Some(rest) = part.strip_prefix("$cond:") {
            let key = rest
                .strip_suffix(":T")
                .or_else(|| rest.strip_suffix(":F"))
                .unwrap_or(rest);
            collect_key_locals(key, &mut out);
        } else if !part.starts_with('$') && !part.contains(':') {
            out.push(part);
        }
    }
    out
}

fn collect_key_locals<'a>(key: &'a str, out: &mut Vec<&'a str>) {
    if let Some(rest) = key.strip_prefix("v:") {
        if let Some(name) = rest.split(':').next()
            && !name.is_empty()
        {
            out.push(name);
        }
    } else if let Some(rest) = key.strip_prefix("f:").or_else(|| key.strip_prefix("a:")) {
        if let Some((base, _field)) = rest.rsplit_once(':') {
            collect_key_locals(base, out);
        }
    } else if let Some(rest) = key.strip_prefix("d:") {
        collect_key_locals(rest, out);
    } else if let Some(rest) = key.strip_prefix("m:") {
        if let Some((base, _mask)) = rest.rsplit_once(':') {
            collect_key_locals(base, out);
        }
    } else if let Some(rest) = key.strip_prefix("p:") {
        if let Some((_fn_name, arg_key)) = rest.split_once(':') {
            collect_key_locals(arg_key, out);
        }
    } else if let Some(rest) = key.strip_prefix("c:") {
        let mut parts = rest.rsplitn(3, ':');
        let _value = parts.next();
        let _op = parts.next();
        if let Some(base) = parts.next() {
            collect_key_locals(base, out);
        }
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
