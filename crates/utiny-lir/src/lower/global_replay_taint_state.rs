//! r18-c91: stack/slot taint state and type probes for the entry-only replay
//! read-only analysis (`global_replay_taint_fn`); split out so both crate
//! files stay within the 300-line budget.

use std::collections::{BTreeMap, BTreeSet};

use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Taint {
    pub(super) state: u8,
    pub(super) null: bool,
}

pub(super) const CLEAN: Taint = Taint {
    state: 0,
    null: false,
};

pub(super) fn taint(state: u8) -> Taint {
    Taint { state, null: false }
}

pub(super) fn clean_value(value: Taint) -> bool {
    value.state == 0 && !value.null
}

pub(super) fn combine_taint(a: u8, b: u8) -> u8 {
    if a == 1 || b == 1 {
        1
    } else if a == 2 || b == 2 {
        2
    } else {
        0
    }
}

pub(super) fn merge_state(
    target: usize,
    incoming: &BTreeMap<usize, Taint>,
    reachable: &mut [bool],
    in_state: &mut [BTreeMap<usize, Taint>],
) -> bool {
    if !reachable[target] {
        reachable[target] = true;
        for (&slot, &value) in incoming {
            if !clean_value(value) {
                in_state[target].insert(slot, value);
            }
        }
        return true;
    }
    let mut changed = false;
    let slots: BTreeSet<usize> = in_state[target]
        .keys()
        .chain(incoming.keys())
        .copied()
        .collect();
    for slot in slots {
        let old = in_state[target].get(&slot).copied().unwrap_or_default();
        let inc = incoming.get(&slot).copied().unwrap_or_default();
        let merged = Taint {
            state: combine_taint(old.state, inc.state),
            null: old.null && inc.null,
        };
        if merged != old {
            if clean_value(merged) {
                in_state[target].remove(&slot);
            } else {
                in_state[target].insert(slot, merged);
            }
            changed = true;
        }
    }
    changed
}

pub(super) fn is_pointer_type(table: &TypeTable, ty: TypeId) -> bool {
    matches!(
        table.get(table.unwrap_named(ty)),
        Some(TypeKind::Pointer { .. })
    )
}

pub(super) fn is_bool_type(table: &TypeTable, ty: TypeId) -> bool {
    table.unwrap_named(ty) == table.bool_id()
}

pub(super) fn loaded_target_carries_address(table: &TypeTable, ptr_ty: TypeId) -> bool {
    let Some(TypeKind::Pointer { target, .. }) = table.get(table.unwrap_named(ptr_ty)) else {
        return true;
    };
    !is_scalar_value(table, *target)
}

pub(super) fn array_element_carries_address(table: &TypeTable, array_ty: TypeId) -> bool {
    let Some(TypeKind::Array { elem, .. }) = table.get(table.unwrap_named(array_ty)) else {
        return true;
    };
    !is_scalar_value(table, *elem)
}

fn is_scalar_value(table: &TypeTable, ty: TypeId) -> bool {
    matches!(
        table.get(table.unwrap_named(ty)),
        Some(TypeKind::Unit)
            | Some(TypeKind::Bool)
            | Some(TypeKind::Int { .. })
            | Some(TypeKind::Float { .. })
            | Some(TypeKind::Complex { .. })
            | Some(TypeKind::Enum { .. })
    )
}
