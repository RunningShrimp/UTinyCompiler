//! r18-c91/c92: stack/slot taint state and type probes for the entry-only
//! replay read-only analysis (`global_replay_taint_fn`); split out so both
//! crate files stay within the 300-line budget.

use std::collections::{BTreeMap, BTreeSet};

use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Taint {
    pub(super) state: u8,
    pub(super) null: bool,
    /// State 3 only: a scalar load through this value must stay tainted
    /// (integer arithmetic on cell address bits or an address-tainted offset).
    pub(super) unsafe_deref: bool,
}

pub(super) const CLEAN: Taint = Taint {
    state: 0,
    null: false,
    unsafe_deref: false,
};

pub(super) fn taint(state: u8) -> Taint {
    Taint {
        state,
        null: false,
        unsafe_deref: false,
    }
}

pub(super) fn derived(unsafe_deref: bool) -> Taint {
    Taint {
        state: 3,
        null: false,
        unsafe_deref,
    }
}

pub(super) fn clean_value(value: Taint) -> bool {
    value.state == 0 && !value.null && !value.unsafe_deref
}

pub(super) fn combine_taint(a: u8, b: u8) -> u8 {
    if a == 3 || b == 3 {
        3
    } else if a == 1 || b == 1 {
        1
    } else if a == 2 || b == 2 {
        2
    } else {
        0
    }
}

pub(super) fn load_ptr_result(ptr: Taint, table: &TypeTable, ptr_ty: TypeId) -> Taint {
    if ptr.unsafe_deref {
        return derived(true);
    }
    if ptr.state == 0 {
        return CLEAN;
    }
    if loaded_target_carries_address(table, ptr_ty) {
        return if ptr.state == 3 {
            derived(false)
        } else {
            taint(2)
        };
    }
    if ptr.state == 3 {
        return CLEAN;
    }
    if ptr.state == 1 { taint(1) } else { CLEAN }
}

pub(super) fn ptr_add_result(
    base: Taint,
    offset: Taint,
    table: &TypeTable,
    ptr_ty: TypeId,
) -> Taint {
    if base.state == 0 && offset.state == 0 && !base.unsafe_deref {
        return CLEAN;
    }
    let unsafe_deref = offset.state != 0
        || base.unsafe_deref
        || (base.state == 1 && !loaded_target_carries_address(table, ptr_ty));
    derived(unsafe_deref)
}

pub(super) fn index_result(array: Taint, index: Taint, table: &TypeTable, ty: TypeId) -> Taint {
    if index.state != 0 || array.unsafe_deref {
        return derived(true);
    }
    if array_element_carries_address(table, ty) && array.state != 0 {
        return if array.state == 3 {
            derived(false)
        } else {
            taint(2)
        };
    }
    CLEAN
}

pub(super) fn cast_result(
    value: Taint,
    table: &TypeTable,
    from: TypeId,
    to: TypeId,
    mode: CastMode,
    pointer_to_bool: bool,
) -> Taint {
    if pointer_to_bool && value.state != 3 && !value.unsafe_deref {
        return CLEAN;
    }
    let null = value.state != 3
        && !value.unsafe_deref
        && value.null
        && matches!(mode, CastMode::PtrToPtr | CastMode::IntToPtr);
    if value.state == 0 && !value.unsafe_deref {
        return Taint {
            state: 0,
            null,
            unsafe_deref: false,
        };
    }
    let same_width = match (table.size_of(from), table.size_of(to)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    };
    let bit_preserving = matches!(mode, CastMode::PtrToPtr)
        || (matches!(
            mode,
            CastMode::PtrToInt | CastMode::IntToPtr | CastMode::IntToInt
        ) && same_width)
        || matches!(mode, CastMode::ScalarToBool | CastMode::BoolToInt);
    if bit_preserving && !value.unsafe_deref {
        Taint {
            state: value.state,
            null,
            unsafe_deref: false,
        }
    } else {
        derived(true)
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
            unsafe_deref: old.unsafe_deref || inc.unsafe_deref,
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
