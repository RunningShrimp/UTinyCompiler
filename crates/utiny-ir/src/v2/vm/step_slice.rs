use super::stack::{pop_bounds_index, pop_i64_int};
use super::state::VmState;
use super::*;

pub(super) fn step_slice(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let program = verified.program();
    let table = &program.type_table;
    let VmState {
        mem, stack, limits, ..
    } = st;
    match inst {
        InstructionV2::SliceMakeAt {
            slice_ty,
            has_cap,
            source,
        } => {
            let TypeKind::Slice { elem } = *table.get(*slice_ty).expect("slice") else {
                unreachable!()
            };
            let cap_i64 = if *has_cap {
                Some(pop_i64_int(stack.pop().expect("stack")))
            } else {
                None
            };
            let len_i64 = pop_i64_int(stack.pop().expect("stack"));
            let cap_val = cap_i64.unwrap_or(len_i64);
            if len_i64 < 0 || cap_val < 0 || len_i64 > cap_val {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-SLICE-CAP",
                    format!("invalid make slice len={len_i64} cap={cap_val}"),
                    "ensure 0 <= len <= cap",
                    Some(source),
                ));
            }
            let len = len_i64 as usize;
            let cap = cap_val as usize;
            let esize = table.size_of(elem).unwrap_or(1) as usize;
            let align = table.align_of(elem).unwrap_or(1) as usize;
            let total = esize.max(1).checked_mul(cap).ok_or_else(|| {
                Diagnostic::runtime_fault(
                    "E-VM-MEMORY-BUDGET",
                    "slice capacity overflow",
                    "reduce slice capacity",
                    Some(source),
                )
            })?;
            if total > limits.max_memory_bytes {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-MEMORY-BUDGET",
                    "slice allocation exceeds max_memory_bytes",
                    "reduce slice capacity or increase max_memory_bytes",
                    Some(source),
                ));
            }
            let alloc_bytes = esize.checked_mul(cap).unwrap_or(0);
            let data = mem.alloc(alloc_bytes, align, AllocKind::SliceBacking, false, source)?;
            stack.push(VmValue::Slice {
                elem_ty: elem,
                data,
                len,
                cap,
            });
        }
        InstructionV2::SliceSubAt {
            slice_ty,
            has_max,
            source,
        } => {
            let TypeKind::Slice { elem } = *table.get(*slice_ty).expect("slice") else {
                unreachable!()
            };
            let max_opt = if *has_max {
                Some(pop_i64_int(stack.pop().expect("stack")))
            } else {
                None
            };
            let high_i = pop_i64_int(stack.pop().expect("stack"));
            let low_i = pop_i64_int(stack.pop().expect("stack"));
            let VmValue::Slice {
                data, len: _, cap, ..
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let max_i = max_opt.unwrap_or(cap as i64);
            if low_i < 0 || high_i < low_i || max_i < high_i || max_i > (cap as i64) {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-SLICE-BOUNDS",
                    format!("slice bounds [{low_i}:{high_i}:{max_i}] out of range for cap {cap}"),
                    "ensure 0 <= low <= high <= max <= cap",
                    Some(source),
                ));
            }
            let low = low_i as usize;
            let high = high_i as usize;
            let max = max_i as usize;
            let esize = table.size_of(elem).unwrap_or(1) as i64;
            let new_data = if data.is_null() {
                data
            } else {
                let byte_delta = (low as i64).checked_mul(esize).ok_or_else(|| {
                    Diagnostic::runtime_fault(
                        "E-VM-SLICE-BOUNDS",
                        "slice offset overflow",
                        "keep slice indices within memory bounds",
                        Some(source),
                    )
                })?;
                let new_off = data.offset.checked_add(byte_delta).ok_or_else(|| {
                    Diagnostic::runtime_fault(
                        "E-VM-SLICE-BOUNDS",
                        "slice offset overflow",
                        "keep slice indices within memory bounds",
                        Some(source),
                    )
                })?;
                PtrHandle {
                    offset: new_off,
                    ..data
                }
            };
            stack.push(VmValue::Slice {
                elem_ty: elem,
                data: new_data,
                len: high - low,
                cap: max - low,
            });
        }
        InstructionV2::SliceLen(_) => {
            let VmValue::Slice { len, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: len as u64,
            });
        }
        InstructionV2::SliceCap(_) => {
            let VmValue::Slice { cap, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: cap as u64,
            });
        }
        InstructionV2::SliceGetAt { slice_ty, source } => {
            let TypeKind::Slice { elem } = *table.get(*slice_ty).expect("slice") else {
                unreachable!()
            };
            let idx_val = stack.pop().expect("stack");
            let VmValue::Slice { data, len, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let idx = pop_bounds_index(idx_val, len, "E-VM-SLICE-BOUNDS", source)?;
            let esize = table.size_of(elem).unwrap_or(1) as i64;
            let delta = (idx as i64)
                .checked_mul(esize)
                .and_then(|d| data.offset.checked_add(d))
                .ok_or_else(|| {
                    Diagnostic::runtime_fault(
                        "E-VM-SLICE-BOUNDS",
                        "slice index byte offset overflow",
                        "keep slice index within bounds",
                        Some(source),
                    )
                })?;
            let ep = PtrHandle {
                offset: delta,
                ..data
            };
            let val = load_value_from_mem(table, mem, ep, elem, source)?;
            stack.push(val);
        }
        InstructionV2::SliceSetAt { slice_ty, source } => {
            let TypeKind::Slice { elem } = *table.get(*slice_ty).expect("slice") else {
                unreachable!()
            };
            let val = stack.pop().expect("stack");
            let idx_val = stack.pop().expect("stack");
            let VmValue::Slice { data, len, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let idx = pop_bounds_index(idx_val, len, "E-VM-SLICE-BOUNDS", source)?;
            let esize = table.size_of(elem).unwrap_or(1) as i64;
            let delta = (idx as i64)
                .checked_mul(esize)
                .and_then(|d| data.offset.checked_add(d))
                .ok_or_else(|| {
                    Diagnostic::runtime_fault(
                        "E-VM-SLICE-BOUNDS",
                        "slice index byte offset overflow",
                        "keep slice index within bounds",
                        Some(source),
                    )
                })?;
            let ep = PtrHandle {
                offset: delta,
                ..data
            };
            store_value_to_mem(table, &mut *mem, ep, elem, &val, source)?;
        }
        InstructionV2::SliceAppendAt { slice_ty, source } => {
            let TypeKind::Slice { elem } = *table.get(*slice_ty).expect("slice") else {
                unreachable!()
            };
            let val = stack.pop().expect("stack");
            let VmValue::Slice {
                mut data,
                len,
                mut cap,
                ..
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let esize = table.size_of(elem).unwrap_or(1) as usize;
            let align = table.align_of(elem).unwrap_or(1) as usize;
            if len >= cap || data.is_null() {
                let new_cap = (cap.saturating_mul(2)).max(1);
                let new_bytes = esize.checked_mul(new_cap).ok_or_else(|| {
                    Diagnostic::runtime_fault(
                        "E-VM-MEMORY-BUDGET",
                        "slice growth overflow",
                        "reduce slice append count",
                        Some(source),
                    )
                })?;
                let new_data =
                    mem.alloc(new_bytes, align, AllocKind::SliceBacking, false, source)?;
                if len > 0 && !data.is_null() {
                    mem.copy_within_or_between(new_data, data, len * esize, source)?;
                }
                data = new_data;
                cap = new_cap;
            }
            let ep = PtrHandle {
                offset: data.offset + (len as i64) * (esize as i64),
                ..data
            };
            store_value_to_mem(table, &mut *mem, ep, elem, &val, source)?;
            stack.push(VmValue::Slice {
                elem_ty: elem,
                data,
                len: len + 1,
                cap,
            });
        }
        InstructionV2::SliceCopyAt { slice_ty, source } => {
            let TypeKind::Slice { elem } = *table.get(*slice_ty).expect("slice") else {
                unreachable!()
            };
            let VmValue::Slice {
                data: src_data,
                len: src_len,
                ..
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let VmValue::Slice {
                data: dst_data,
                len: dst_len,
                ..
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let count = dst_len.min(src_len);
            let esize = table.size_of(elem).unwrap_or(1) as usize;
            if count > 0 {
                mem.copy_within_or_between(dst_data, src_data, count * esize, source)?;
            }
            stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: count as u64,
            });
        }
        _ => unreachable!("slice dispatch"),
    }
    Ok(())
}
