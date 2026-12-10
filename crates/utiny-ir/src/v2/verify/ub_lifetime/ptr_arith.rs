//! Pointer-arithmetic provenance: constant allocation lengths and the
//! static out-of-bounds check for `PtrAddAt` (TEST-UB-OOB-01/02).

use super::errors::out_of_bounds;
use super::origins::{PARAM_SITE_BASE, is_param_origin};
use super::state::BlockState;
use crate::v2::inst::FunctionIrV2;
use utiny_core::diagnostic::SourceSpan;

use crate::v2::types::*;
use utiny_core::diagnostic::DiagnosticResult;

/// Records the static byte length of a constant-count heap allocation
/// (`HeapAllocAt` with `count_on_stack == false` allocates one element).
pub(super) fn record_alloc_len(
    state: &mut BlockState,
    table: &TypeTable,
    site: u32,
    ptr_ty: TypeId,
) {
    let TypeKind::Pointer { target, .. } = *table.get(ptr_ty).expect("ptr") else {
        unreachable!()
    };
    let esize = table.size_of(target).unwrap_or(1);
    state.alloc_len.insert(site, esize);
}

/// Replays `PtrAddAt`: the offset operand must stay inside the base
/// allocation when both the offset and the allocation length are statically
/// known; otherwise the resulting pointer already points out of bounds.
pub(super) fn ptr_add_at(
    func: &FunctionIrV2,
    state: &mut BlockState,
    stack: &mut Vec<Option<u32>>,
    table: &TypeTable,
    ptr_ty: TypeId,
    source: &SourceSpan,
    report: bool,
) -> DiagnosticResult<()> {
    let TypeKind::Pointer { target, .. } = *table.get(ptr_ty).expect("ptr") else {
        unreachable!()
    };
    let esize = table.size_of(target).unwrap_or(1) as i64;
    let offset = state.last_const.take();
    stack.pop(); // the offset operand
    let base = stack.pop().flatten();
    if let (Some(base), Some(offset)) = (base, offset) {
        let byte_offset = offset.checked_mul(esize).unwrap_or(i64::MAX);
        if is_param_origin(base) {
            // The callee arithmetic reaches `byte_offset` into this parameter
            // on this path; the definite-intersection merge in `state` keeps
            // only what every path performs.
            let k = (base - PARAM_SITE_BASE) as usize;
            let slot = state.param_reach.entry(k).or_insert(i64::MIN);
            *slot = (*slot).max(byte_offset);
        }
        if let Some(len) = state.alloc_len.get(&base) {
            if (byte_offset < 0 || byte_offset > *len as i64) && report {
                return Err(out_of_bounds(func, base, byte_offset, *len, Some(source)));
            }
        }
    }
    stack.push(base);
    Ok(())
}
