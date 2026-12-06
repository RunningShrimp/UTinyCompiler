use super::map_key::DeterministicMap;
use super::state::VmState;
use super::*;

pub(super) fn step_map(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let program = verified.program();
    let table = &program.type_table;
    let VmState {
        mem,
        maps,
        stack,
        limits,
        ..
    } = st;
    match inst {
        InstructionV2::MapMake { map_ty } => {
            let resolved = table.unwrap_named(*map_ty);
            let id = (maps.len() as u64) + 1;
            maps.push(DeterministicMap::new());
            stack.push(VmValue::Map {
                ty: resolved,
                map_id: Some(id),
            });
        }
        InstructionV2::MapGetAt { map_ty, .. } => {
            let TypeKind::Map { value: val_ty, .. } =
                *table.get(table.unwrap_named(*map_ty)).expect("map ty")
            else {
                unreachable!()
            };
            let key = stack.pop().expect("stack");
            let VmValue::Map { map_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            if let Some(id) = map_id {
                if let Some(val) = maps[(id - 1) as usize].get(&key).cloned() {
                    stack.push(val);
                    stack.push(VmValue::Bool { value: true });
                } else {
                    stack.push(zero_value(table, val_ty));
                    stack.push(VmValue::Bool { value: false });
                }
            } else {
                stack.push(zero_value(table, val_ty));
                stack.push(VmValue::Bool { value: false });
            }
        }
        InstructionV2::MapSetAt { source, .. } => {
            let val = stack.pop().expect("stack");
            let key = stack.pop().expect("stack");
            let VmValue::Map { map_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let Some(id) = map_id else {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-NIL-MAP-WRITE",
                    "assignment to entry in nil map",
                    "initialize the map with make(map[K]V) or a map literal before writing",
                    Some(source),
                ));
            };
            let total_entries: usize = maps.iter().map(|m| m.entries.len()).sum();
            if total_entries.saturating_add(1).saturating_mul(64) > limits.max_memory_bytes {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-MEMORY-BUDGET",
                    "map storage exceeds max_memory_bytes budget",
                    "reduce map entries or increase max_memory_bytes",
                    Some(source),
                ));
            }
            maps[(id - 1) as usize].set(key, val);
        }
        InstructionV2::MapDeleteAt { .. } => {
            let key = stack.pop().expect("stack");
            let VmValue::Map { map_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            if let Some(id) = map_id {
                maps[(id - 1) as usize].delete(&key);
            }
        }
        InstructionV2::MapLen(_) => {
            let VmValue::Map { map_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let len = map_id.map_or(0, |id| maps[(id - 1) as usize].entries.len());
            stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: len as u64,
            });
        }
        InstructionV2::MapEntriesAt {
            map_ty,
            keys_slice_ty,
            vals_slice_ty,
            source,
        } => {
            let TypeKind::Map {
                key: key_ty,
                value: val_ty,
            } = *table.get(table.unwrap_named(*map_ty)).expect("map ty")
            else {
                unreachable!()
            };
            let VmValue::Map { map_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let entries: Vec<(VmValue, VmValue)> = map_id
                .map(|id| maps[(id - 1) as usize].entries.values().cloned().collect())
                .unwrap_or_default();
            let count = entries.len();
            let ksize = table.size_of(key_ty).unwrap_or(1).max(1) as usize;
            let kalign = table.align_of(key_ty).unwrap_or(1).max(1) as usize;
            let vsize = table.size_of(val_ty).unwrap_or(1).max(1) as usize;
            let valign = table.align_of(val_ty).unwrap_or(1).max(1) as usize;
            let (kdata, vdata) = if count == 0 {
                (PtrHandle::null(), PtrHandle::null())
            } else {
                let kd = mem.alloc(
                    count * ksize,
                    kalign,
                    AllocKind::SliceBacking,
                    false,
                    source,
                )?;
                let vd = mem.alloc(
                    count * vsize,
                    valign,
                    AllocKind::SliceBacking,
                    false,
                    source,
                )?;
                for (i, (k, v)) in entries.iter().enumerate() {
                    let kp = PtrHandle {
                        offset: kd.offset + (i as i64) * (ksize as i64),
                        ..kd
                    };
                    let vp = PtrHandle {
                        offset: vd.offset + (i as i64) * (vsize as i64),
                        ..vd
                    };
                    store_value_to_mem(table, &mut *mem, kp, key_ty, k, source)?;
                    store_value_to_mem(table, &mut *mem, vp, val_ty, v, source)?;
                }
                (kd, vd)
            };
            let _ = (keys_slice_ty, vals_slice_ty);
            stack.push(VmValue::Slice {
                elem_ty: key_ty,
                data: kdata,
                len: count,
                cap: count,
            });
            stack.push(VmValue::Slice {
                elem_ty: val_ty,
                data: vdata,
                len: count,
                cap: count,
            });
        }
        _ => unreachable!("map dispatch"),
    }
    Ok(())
}
