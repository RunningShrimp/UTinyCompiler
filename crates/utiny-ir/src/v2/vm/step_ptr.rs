use super::stack::pop_i64_int;
use super::state::VmState;
use super::*;

pub(super) fn step_ptr(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let program = verified.program();
    let table = &program.type_table;
    let VmState {
        mem,
        globals,
        stack,
        frames,
        ..
    } = st;
    let frame_depth = frames.len();
    let frame = frames.last_mut().expect("active frame");
    match inst {
        InstructionV2::StackAllocAt {
            ptr_ty,
            count_on_stack,
            readonly,
            source,
        } => {
            let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                unreachable!()
            };
            let count: usize = if *count_on_stack {
                let c = pop_i64_int(stack.pop().expect("stack"));
                if c <= 0 {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-ARRAY-BOUNDS",
                        format!("VLA length must be positive, got {c}"),
                        "ensure VLA length is > 0",
                        Some(source),
                    ));
                }
                c as usize
            } else {
                1
            };
            let esize = table.size_of(target).unwrap_or(1) as usize;
            let align = table.align_of(target).unwrap_or(1) as usize;
            let total = esize.checked_mul(count).ok_or_else(|| {
                Diagnostic::runtime_fault(
                    "E-VM-MEMORY-BUDGET",
                    "allocation size overflow",
                    "reduce allocation element count",
                    Some(source),
                )
            })?;
            let handle = mem.alloc(
                total,
                align,
                AllocKind::StackScope {
                    frame_depth,
                    scope_depth: frame.scope_depth,
                },
                false, // caller marks readonly after initialization if needed, or handles via const
                source,
            )?;
            if *readonly {
                mem.mark_readonly(handle);
            }
            stack.push(VmValue::Pointer { handle });
        }
        InstructionV2::HeapAllocAt {
            ptr_ty,
            count_on_stack,
            source,
        } => {
            let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                unreachable!()
            };
            let count: usize = if *count_on_stack {
                let c = pop_i64_int(stack.pop().expect("stack"));
                if c < 0 {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-MEMORY-BUDGET",
                        "heap allocation count cannot be negative",
                        "pass a non-negative allocation count",
                        Some(source),
                    ));
                }
                c as usize
            } else {
                1
            };
            let esize = table.size_of(target).unwrap_or(1) as usize;
            let align = table.align_of(target).unwrap_or(1) as usize;
            let total = esize.checked_mul(count).ok_or_else(|| {
                Diagnostic::runtime_fault(
                    "E-VM-MEMORY-BUDGET",
                    "heap allocation size overflow",
                    "reduce allocation size",
                    Some(source),
                )
            })?;
            let handle = mem.alloc(total, align, AllocKind::Heap, false, source)?;
            stack.push(VmValue::Pointer { handle });
        }
        InstructionV2::GlobalCell {
            name,
            ptr_ty,
            source,
        } => {
            let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                unreachable!()
            };
            // R2-01 rework: a global cell is program-lifetime storage, so it
            // uses heap-kind allocation (never freed on frame pop) and is
            // created exactly once, on first reference, in first-execution
            // order. Every later reference resolves to the same handle.
            if !globals.contains_key(name) {
                let esize = table.size_of(target).unwrap_or(1) as usize;
                let align = table.align_of(target).unwrap_or(1) as usize;
                let handle = mem.alloc(esize.max(1), align, AllocKind::Heap, false, source)?;
                globals.insert(name.clone(), handle);
            }
            let handle = globals[name];
            stack.push(VmValue::Pointer { handle });
        }
        InstructionV2::HeapFreeAt { source, .. } => {
            let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                unreachable!()
            };
            mem.free(handle, source)?;
        }
        InstructionV2::MarkReadonly { .. } => {
            let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                unreachable!()
            };
            mem.mark_readonly(handle);
        }
        InstructionV2::LoadPtrAt { ptr_ty, source, .. } => {
            let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                unreachable!()
            };
            let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let val = load_value_from_mem(table, mem, handle, target, source)?;
            stack.push(val);
        }
        InstructionV2::StorePtrAt { ptr_ty, source, .. } => {
            let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                unreachable!()
            };
            let val = stack.pop().expect("stack");
            let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                unreachable!()
            };
            store_value_to_mem(table, &mut *mem, handle, target, &val, source)?;
        }
        InstructionV2::PtrAddAt { ptr_ty, source } => {
            let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                unreachable!()
            };
            let delta = pop_i64_int(stack.pop().expect("stack"));
            let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let esize = table.size_of(target).unwrap_or(1) as i64;
            let byte_delta = delta.checked_mul(esize).ok_or_else(|| {
                Diagnostic::runtime_fault(
                    "E-VM-PTR-BOUNDS",
                    "pointer arithmetic byte offset overflow",
                    "keep pointer offsets within allocation bounds",
                    Some(source),
                )
            })?;
            let new_handle = mem.ptr_add(handle, byte_delta, source)?;
            stack.push(VmValue::Pointer { handle: new_handle });
        }
        InstructionV2::PtrDiffAt { ptr_ty, source } => {
            let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                unreachable!()
            };
            let VmValue::Pointer { handle: rhs } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let VmValue::Pointer { handle: lhs } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let byte_diff = mem.ptr_diff_bytes(lhs, rhs, source)?;
            let esize = (table.size_of(target).unwrap_or(1) as i64).max(1);
            stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: (byte_diff / esize) as u64,
            });
        }
        InstructionV2::FieldPtr {
            ptr_ty, field_idx, ..
        } => {
            let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                unreachable!()
            };
            let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let resolved = table.unwrap_named(target);
            let byte_off = match table.get(resolved).expect("target") {
                TypeKind::Struct { fields, .. } => fields[*field_idx].byte_offset as i64,
                TypeKind::Union { .. } => 0,
                _ => unreachable!(),
            };
            let out = if handle.is_null() {
                handle
            } else {
                PtrHandle {
                    offset: handle.offset + byte_off,
                    ..handle
                }
            };
            stack.push(VmValue::Pointer { handle: out });
        }
        _ => unreachable!("ptr dispatch"),
    }
    Ok(())
}
