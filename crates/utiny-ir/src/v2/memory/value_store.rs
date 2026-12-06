use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};

use super::allocation::AllocKind;
use super::handle::PtrHandle;
use super::store::MemoryStore;
use crate::v2::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};
use crate::v2::vm::VmValue;

/// Serializes any verified `VmValue` into `MemoryStore` at `ptr` using fixed LP64-det LE layout.
pub fn store_value_to_mem(
    table: &TypeTable,
    mem: &mut MemoryStore,
    ptr: PtrHandle,
    ty: TypeId,
    value: &VmValue,
    source: &SourceSpan,
) -> DiagnosticResult<()> {
    let resolved = table.unwrap_named(ty);
    match (table.get(resolved).expect("verified ty"), value) {
        (TypeKind::Bool, VmValue::Bool { value }) => {
            mem.write_raw(ptr, &[u8::from(*value)], 1, source)
        }
        (TypeKind::Int { width, .. }, VmValue::Int { bits, .. }) => match width {
            IntWidth::I8 => mem.write_raw(ptr, &[*bits as u8], 1, source),
            IntWidth::I16 => mem.write_raw(ptr, &(*bits as u16).to_le_bytes(), 2, source),
            IntWidth::I32 => mem.write_raw(ptr, &(*bits as u32).to_le_bytes(), 4, source),
            IntWidth::I64 => mem.write_raw(ptr, &bits.to_le_bytes(), 8, source),
        },
        (
            TypeKind::Float {
                width: FloatWidth::F32,
            },
            VmValue::Float32 { bits },
        ) => mem.write_raw(ptr, &bits.to_le_bytes(), 4, source),
        (
            TypeKind::Float {
                width: FloatWidth::F64,
            },
            VmValue::Float64 { bits },
        ) => mem.write_raw(ptr, &bits.to_le_bytes(), 8, source),
        (
            TypeKind::Complex {
                elem: FloatWidth::F32,
            },
            VmValue::Complex64 { re_bits, im_bits },
        ) => {
            let mut buf = [0_u8; 8];
            buf[0..4].copy_from_slice(&re_bits.to_le_bytes());
            buf[4..8].copy_from_slice(&im_bits.to_le_bytes());
            mem.write_raw(ptr, &buf, 4, source)
        }
        (
            TypeKind::Complex {
                elem: FloatWidth::F64,
            },
            VmValue::Complex128 { re_bits, im_bits },
        ) => {
            let mut buf = [0_u8; 16];
            buf[0..8].copy_from_slice(&re_bits.to_le_bytes());
            buf[8..16].copy_from_slice(&im_bits.to_le_bytes());
            mem.write_raw(ptr, &buf, 8, source)
        }
        (TypeKind::Pointer { .. }, VmValue::Pointer { handle }) => {
            mem.write_ptr_handle(ptr, *handle, source)
        }
        (
            TypeKind::Func {
                is_closure: false, ..
            },
            VmValue::FuncPtr { function },
        ) => mem.write_func_ptr(ptr, *function, source),
        (TypeKind::String, VmValue::String { bytes }) => {
            // Store string bytes in an immutable StringConst allocation and store (ptr, len) header
            let sptr = mem.alloc(bytes.len(), 1, AllocKind::StringConst, true, source)?;
            if !bytes.is_empty() {
                // Temporarily fill bytes directly
                if let Some(alloc) = mem.get_alloc_mut(sptr.alloc_id) {
                    alloc.bytes.copy_from_slice(bytes);
                }
            }
            mem.write_ptr_handle(ptr, sptr, source)?;
            let len_ptr = PtrHandle {
                offset: ptr.offset + 8,
                ..ptr
            };
            mem.write_raw(len_ptr, &(bytes.len() as u64).to_le_bytes(), 8, source)
        }
        (TypeKind::Slice { .. }, VmValue::Slice { data, len, cap, .. }) => {
            mem.write_ptr_handle(ptr, *data, source)?;
            let len_ptr = PtrHandle {
                offset: ptr.offset + 8,
                ..ptr
            };
            let cap_ptr = PtrHandle {
                offset: ptr.offset + 16,
                ..ptr
            };
            mem.write_raw(len_ptr, &(*len as u64).to_le_bytes(), 8, source)?;
            mem.write_raw(cap_ptr, &(*cap as u64).to_le_bytes(), 8, source)
        }
        (TypeKind::Array { elem, .. }, VmValue::Array { elems, .. }) => {
            let esize = table.size_of(*elem).unwrap_or(0) as i64;
            for (i, e) in elems.iter().enumerate() {
                let ep = PtrHandle {
                    offset: ptr.offset + (i as i64) * esize,
                    ..ptr
                };
                store_value_to_mem(table, mem, ep, *elem, e, source)?;
            }
            Ok(())
        }
        (TypeKind::Struct { fields, .. }, VmValue::Struct { fields: vals, .. }) => {
            for (fdef, fval) in fields.iter().zip(vals) {
                let fp = PtrHandle {
                    offset: ptr.offset + (fdef.byte_offset as i64),
                    ..ptr
                };
                if let Some(bf) = fdef.bitfield {
                    // Read-modify-write bitfield bits in storage unit
                    let ulen = usize::from(bf.storage_unit_bytes);
                    let up = PtrHandle {
                        offset: ptr.offset + (bf.storage_unit_offset as i64),
                        ..ptr
                    };
                    let mut unit_bytes = mem.read_raw(up, ulen, ulen, source)?.to_vec();
                    let mut unit_val = 0_u64;
                    for (i, &b) in unit_bytes.iter().enumerate() {
                        unit_val |= u64::from(b) << (i * 8);
                    }
                    let raw_bits = match fval {
                        VmValue::Bool { value } => u64::from(*value),
                        VmValue::Int { bits, .. } => *bits,
                        _ => 0,
                    };
                    let mask = if bf.bit_width >= 64 {
                        u64::MAX
                    } else {
                        (1_u64 << bf.bit_width) - 1
                    };
                    unit_val = (unit_val & !(mask << bf.bit_offset))
                        | ((raw_bits & mask) << bf.bit_offset);
                    for (i, b) in unit_bytes.iter_mut().enumerate() {
                        *b = ((unit_val >> (i * 8)) & 0xff) as u8;
                    }
                    mem.write_raw(up, &unit_bytes, ulen, source)?;
                } else {
                    store_value_to_mem(table, mem, fp, fdef.ty, fval, source)?;
                }
            }
            Ok(())
        }
        (
            TypeKind::Func {
                is_closure: true, ..
            },
            VmValue::Closure { .. },
        ) => mem.write_opaque_value(ptr, 8, value.clone(), source),
        (TypeKind::Map { .. }, VmValue::Map { .. }) => {
            mem.write_opaque_value(ptr, 8, value.clone(), source)
        }
        (TypeKind::Interface { .. }, VmValue::Interface { .. }) => {
            mem.write_opaque_value(ptr, 16, value.clone(), source)
        }
        (TypeKind::Chan { .. }, VmValue::Chan { .. }) => {
            mem.write_opaque_value(ptr, 8, value.clone(), source)
        }
        (TypeKind::TaggedEnum { .. }, VmValue::TaggedEnum { .. }) => {
            let sz = table.size_of(resolved).unwrap_or(8) as usize;
            mem.write_opaque_value(ptr, sz, value.clone(), source)
        }
        (TypeKind::DynValue, VmValue::Dyn(_)) => {
            mem.write_opaque_value(ptr, 8, value.clone(), source)
        }
        (TypeKind::Rc { .. }, VmValue::Rc { .. }) => {
            mem.write_opaque_value(ptr, 8, value.clone(), source)
        }
        (TypeKind::RefCell { .. }, VmValue::RefCell { .. }) => {
            mem.write_opaque_value(ptr, 8, value.clone(), source)
        }
        (
            TypeKind::Union { size, align, .. },
            VmValue::Union {
                bytes, provenance, ..
            },
        ) => {
            let sz = *size as usize;
            let al = (*align as usize).max(1);
            mem.write_raw(ptr, &bytes[..sz.min(bytes.len())], al, source)?;
            if let Some(handle) = provenance {
                mem.write_ptr_handle(ptr, *handle, source)?;
            }
            Ok(())
        }
        _ => unreachable!("verified value/type mismatch on store_value_to_mem"),
    }
}
