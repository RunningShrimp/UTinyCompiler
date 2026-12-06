use super::state::VmState;
use super::*;

pub(super) fn step_rc(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let program = verified.program();
    let table = &program.type_table;
    let VmState {
        mem,
        dyn_arena,
        stack,
        ..
    } = st;
    match inst {
        InstructionV2::RcNewAt {
            rc_ty,
            mutable,
            source,
        } => {
            let TypeKind::Rc { elem } =
                *table.get(table.unwrap_named(*rc_ty)).expect("verified rc")
            else {
                unreachable!()
            };
            let val = stack.pop().expect("stack");
            let sz = table.size_of(elem).unwrap_or(8).max(1) as usize;
            let al = table.align_of(elem).unwrap_or(8).max(1) as usize;
            let storage = mem.alloc(sz, al, AllocKind::RcBacking, false, source)?;
            store_value_to_mem(table, &mut *mem, storage, elem, &val, source)?;
            if !*mutable {
                mem.mark_readonly(storage);
            }
            let rc_id = (dyn_arena.rc_cells.len() as u64) + 1;
            dyn_arena.rc_cells.push(RcCell {
                elem_ty: elem,
                strong: 1,
                storage,
                mutable: *mutable,
            });
            stack.push(VmValue::Rc {
                elem_ty: elem,
                rc_id: Some(rc_id),
            });
        }
        InstructionV2::RcClone { .. } => {
            let VmValue::Rc { elem_ty, rc_id } = stack.pop().expect("stack") else {
                unreachable!()
            };
            if let Some(id) = rc_id {
                let cell = dyn_arena
                    .rc_cells
                    .get_mut((id - 1) as usize)
                    .expect("rc cell");
                if cell.strong == 0 {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-DANGLING-PTR",
                        "attempted to clone a dropped Rc handle",
                        "do not clone Rc after its strong count reached 0",
                        None,
                    ));
                }
                cell.strong += 1;
            }
            stack.push(VmValue::Rc { elem_ty, rc_id });
        }
        InstructionV2::RcDropAt { source, .. } => {
            let VmValue::Rc { rc_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            if let Some(id) = rc_id {
                let cell = dyn_arena
                    .rc_cells
                    .get_mut((id - 1) as usize)
                    .ok_or_else(|| {
                        Diagnostic::runtime_fault(
                            "E-VM-DOUBLE-FREE",
                            "invalid Rc handle on drop",
                            "drop each Rc handle at most once",
                            Some(source),
                        )
                    })?;
                if cell.strong == 0 {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-DOUBLE-FREE",
                        "double drop of Rc handle whose strong count is already 0",
                        "drop each Rc handle at most once",
                        Some(source),
                    ));
                }
                cell.strong -= 1;
                if cell.strong == 0 {
                    mem.release_alloc(cell.storage.alloc_id);
                }
            }
        }
        InstructionV2::RcDerefAt { source, .. } => {
            let VmValue::Rc { rc_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let Some(id) = rc_id else {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-NULL-DEREF",
                    "dereferenced null/empty Rc/shared_ptr handle",
                    "check shared_ptr for null before dereferencing",
                    Some(source),
                ));
            };
            let cell = dyn_arena.rc_cells.get((id - 1) as usize).ok_or_else(|| {
                Diagnostic::runtime_fault(
                    "E-VM-DANGLING-PTR",
                    "unknown Rc handle",
                    "ensure Rc is alive before dereferencing",
                    Some(source),
                )
            })?;
            if cell.strong == 0 {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-DANGLING-PTR",
                    "dereferenced dropped Rc handle",
                    "ensure Rc strong count > 0 before dereferencing",
                    Some(source),
                ));
            }
            let val = load_value_from_mem(table, mem, cell.storage, cell.elem_ty, source)?;
            stack.push(val);
        }
        InstructionV2::RcAsPtrAt { source, .. } => {
            let VmValue::Rc { rc_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let Some(id) = rc_id else {
                stack.push(VmValue::Pointer {
                    handle: PtrHandle::null(),
                });
                return Ok(());
            };
            let cell = dyn_arena.rc_cells.get((id - 1) as usize).ok_or_else(|| {
                Diagnostic::runtime_fault(
                    "E-VM-DANGLING-PTR",
                    "unknown Rc handle",
                    "ensure Rc is alive",
                    Some(source),
                )
            })?;
            if cell.strong == 0 {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-DANGLING-PTR",
                    "cannot take pointer from dropped Rc handle",
                    "ensure Rc strong count > 0",
                    Some(source),
                ));
            }
            stack.push(VmValue::Pointer {
                handle: cell.storage,
            });
        }
        InstructionV2::RcStrongCount { .. } => {
            let VmValue::Rc { rc_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let count = rc_id
                .and_then(|id| dyn_arena.rc_cells.get((id - 1) as usize))
                .map_or(0, |c| c.strong as u64);
            stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: false,
                bits: count,
            });
        }
        InstructionV2::RefCellNewAt { cell_ty, source } => {
            let TypeKind::RefCell { elem } =
                *table.get(table.unwrap_named(*cell_ty)).expect("refcell")
            else {
                unreachable!()
            };
            let val = stack.pop().expect("stack");
            let sz = table.size_of(elem).unwrap_or(8).max(1) as usize;
            let al = table.align_of(elem).unwrap_or(8).max(1) as usize;
            let storage = mem.alloc(sz, al, AllocKind::RefCellBacking, false, source)?;
            store_value_to_mem(table, &mut *mem, storage, elem, &val, source)?;
            let cell_id = (dyn_arena.ref_cells.len() as u64) + 1;
            dyn_arena.ref_cells.push(RefCellState {
                elem_ty: elem,
                storage,
                borrow_state: 0,
            });
            stack.push(VmValue::RefCell {
                elem_ty: elem,
                cell_id: Some(cell_id),
            });
        }
        InstructionV2::RefCellBorrowAt {
            mutable, source, ..
        } => {
            let VmValue::RefCell { cell_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let Some(id) = cell_id else {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-REFCELL-BORROW",
                    "attempted to borrow an uninitialized RefCell handle",
                    "construct RefCell via RefCell::new before borrowing",
                    Some(source),
                ));
            };
            let cell = dyn_arena
                .ref_cells
                .get_mut((id - 1) as usize)
                .expect("refcell state");
            if *mutable {
                if cell.borrow_state != 0 {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-REFCELL-BORROW",
                        "RefCell already borrowed when requesting mutable borrow",
                        "drop existing Ref/RefMut guards before calling borrow_mut()",
                        Some(source),
                    ));
                }
                cell.borrow_state = -1;
            } else {
                if cell.borrow_state < 0 {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-REFCELL-BORROW",
                        "RefCell already mutably borrowed when requesting shared borrow",
                        "drop existing RefMut guard before calling borrow()",
                        Some(source),
                    ));
                }
                cell.borrow_state += 1;
            }
            stack.push(VmValue::Pointer {
                handle: cell.storage,
            });
        }
        InstructionV2::RefCellReleaseAt {
            mutable, source, ..
        } => {
            let VmValue::RefCell { cell_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let Some(id) = cell_id else {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-REFCELL-BORROW",
                    "cannot release uninitialized RefCell handle",
                    "release only valid Ref/RefMut borrows",
                    Some(source),
                ));
            };
            let cell = dyn_arena
                .ref_cells
                .get_mut((id - 1) as usize)
                .expect("refcell state");
            if *mutable {
                if cell.borrow_state != -1 {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-REFCELL-BORROW",
                        "mismatched mutable RefCell borrow release",
                        "match every borrow_mut() with a single mutable release",
                        Some(source),
                    ));
                }
                cell.borrow_state = 0;
            } else {
                if cell.borrow_state <= 0 {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-REFCELL-BORROW",
                        "mismatched shared RefCell borrow release",
                        "match every borrow() with a single shared release",
                        Some(source),
                    ));
                }
                cell.borrow_state -= 1;
            }
        }
        InstructionV2::Drop => {
            stack.pop().expect("stack");
        }
        _ => unreachable!("rc dispatch"),
    }
    Ok(())
}
