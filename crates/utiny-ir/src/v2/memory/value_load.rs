use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};
use utiny_core::numerics::{canonicalize_f32, canonicalize_f64, truncate_bits};

use super::handle::PtrHandle;
use super::store::MemoryStore;
use crate::v2::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};
use crate::v2::vm::{VmValue, zero_value};

/// Deserializes a verified `VmValue` from `MemoryStore` at `ptr` using fixed LP64-det LE layout.
pub fn load_value_from_mem(
    table: &TypeTable,
    mem: &MemoryStore,
    ptr: PtrHandle,
    ty: TypeId,
    source: &SourceSpan,
) -> DiagnosticResult<VmValue> {
    let resolved = table.unwrap_named(ty);
    match table.get(resolved).expect("verified ty") {
        TypeKind::Bool => {
            let b = mem.read_raw(ptr, 1, 1, source)?[0];
            Ok(VmValue::Bool { value: b != 0 })
        }
        TypeKind::Int { width, signed } => {
            let bits = match width {
                IntWidth::I8 => u64::from(mem.read_raw(ptr, 1, 1, source)?[0]),
                IntWidth::I16 => {
                    let b = mem.read_raw(ptr, 2, 2, source)?;
                    u64::from(u16::from_le_bytes([b[0], b[1]]))
                }
                IntWidth::I32 => {
                    let b = mem.read_raw(ptr, 4, 4, source)?;
                    u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                }
                IntWidth::I64 => {
                    let b = mem.read_raw(ptr, 8, 8, source)?;
                    u64::from_le_bytes(b.try_into().unwrap())
                }
            };
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits,
            })
        }
        TypeKind::Float {
            width: FloatWidth::F32,
        } => {
            let b = mem.read_raw(ptr, 4, 4, source)?;
            let raw = u32::from_le_bytes(b.try_into().unwrap());
            Ok(VmValue::Float32 {
                bits: canonicalize_f32(f32::from_bits(raw)),
            })
        }
        TypeKind::Float {
            width: FloatWidth::F64,
        } => {
            let b = mem.read_raw(ptr, 8, 8, source)?;
            let raw = u64::from_le_bytes(b.try_into().unwrap());
            Ok(VmValue::Float64 {
                bits: canonicalize_f64(f64::from_bits(raw)),
            })
        }
        TypeKind::Complex {
            elem: FloatWidth::F32,
        } => {
            let b = mem.read_raw(ptr, 8, 4, source)?;
            let re = u32::from_le_bytes(b[0..4].try_into().unwrap());
            let im = u32::from_le_bytes(b[4..8].try_into().unwrap());
            Ok(VmValue::Complex64 {
                re_bits: canonicalize_f32(f32::from_bits(re)),
                im_bits: canonicalize_f32(f32::from_bits(im)),
            })
        }
        TypeKind::Complex {
            elem: FloatWidth::F64,
        } => {
            let b = mem.read_raw(ptr, 16, 8, source)?;
            let re = u64::from_le_bytes(b[0..8].try_into().unwrap());
            let im = u64::from_le_bytes(b[8..16].try_into().unwrap());
            Ok(VmValue::Complex128 {
                re_bits: canonicalize_f64(f64::from_bits(re)),
                im_bits: canonicalize_f64(f64::from_bits(im)),
            })
        }
        TypeKind::Pointer { .. } => {
            let handle = mem.read_ptr_handle(ptr, source)?;
            Ok(VmValue::Pointer { handle })
        }
        TypeKind::Func {
            is_closure: false, ..
        } => {
            let function = mem.read_func_ptr(ptr, source)?;
            Ok(VmValue::FuncPtr { function })
        }
        TypeKind::String => {
            let sptr = mem.read_ptr_handle(ptr, source)?;
            let len_ptr = PtrHandle {
                offset: ptr.offset + 8,
                ..ptr
            };
            let lb = mem.read_raw(len_ptr, 8, 8, source)?;
            let len = u64::from_le_bytes(lb.try_into().unwrap()) as usize;
            if len == 0 {
                return Ok(VmValue::String { bytes: Vec::new() });
            }
            let raw = mem.read_raw(sptr, len, 1, source)?;
            Ok(VmValue::String {
                bytes: raw.to_vec(),
            })
        }
        TypeKind::Slice { elem } => {
            let data = mem.read_ptr_handle(ptr, source)?;
            let len_ptr = PtrHandle {
                offset: ptr.offset + 8,
                ..ptr
            };
            let cap_ptr = PtrHandle {
                offset: ptr.offset + 16,
                ..ptr
            };
            let len = u64::from_le_bytes(mem.read_raw(len_ptr, 8, 8, source)?.try_into().unwrap())
                as usize;
            let cap = u64::from_le_bytes(mem.read_raw(cap_ptr, 8, 8, source)?.try_into().unwrap())
                as usize;
            Ok(VmValue::Slice {
                elem_ty: *elem,
                data,
                len,
                cap,
            })
        }
        TypeKind::Array { elem, len } => {
            let esize = table.size_of(*elem).unwrap_or(0) as i64;
            let mut elems = Vec::with_capacity(*len as usize);
            for i in 0..(*len as usize) {
                let ep = PtrHandle {
                    offset: ptr.offset + (i as i64) * esize,
                    ..ptr
                };
                elems.push(load_value_from_mem(table, mem, ep, *elem, source)?);
            }
            Ok(VmValue::Array {
                elem_ty: *elem,
                elems,
            })
        }
        TypeKind::Struct { fields, .. } => {
            let mut vals = Vec::with_capacity(fields.len());
            for fdef in fields {
                if let Some(bf) = fdef.bitfield {
                    let ulen = usize::from(bf.storage_unit_bytes);
                    let up = PtrHandle {
                        offset: ptr.offset + (bf.storage_unit_offset as i64),
                        ..ptr
                    };
                    let unit_bytes = mem.read_raw(up, ulen, ulen, source)?;
                    let mut unit_val = 0_u64;
                    for (i, &b) in unit_bytes.iter().enumerate() {
                        unit_val |= u64::from(b) << (i * 8);
                    }
                    let mask = if bf.bit_width >= 64 {
                        u64::MAX
                    } else {
                        (1_u64 << bf.bit_width) - 1
                    };
                    let mut extracted = (unit_val >> bf.bit_offset) & mask;
                    if bf.signed
                        && bf.bit_width < 64
                        && (extracted & (1_u64 << (bf.bit_width - 1))) != 0
                    {
                        extracted |= !mask;
                    }
                    let resolved_f = table.unwrap_named(fdef.ty);
                    match table.get(resolved_f).expect("verified field ty") {
                        TypeKind::Bool => vals.push(VmValue::Bool {
                            value: (extracted & 1) != 0,
                        }),
                        TypeKind::Int { width, signed } => vals.push(VmValue::Int {
                            width: *width,
                            signed: *signed,
                            bits: truncate_bits(extracted, width.bits()),
                        }),
                        _ => vals.push(zero_value(table, fdef.ty)),
                    }
                } else {
                    let fp = PtrHandle {
                        offset: ptr.offset + (fdef.byte_offset as i64),
                        ..ptr
                    };
                    vals.push(load_value_from_mem(table, mem, fp, fdef.ty, source)?);
                }
            }
            Ok(VmValue::Struct {
                ty: resolved,
                fields: vals,
            })
        }
        TypeKind::Func {
            is_closure: true, ..
        } => mem.read_opaque_value(ptr, 8, zero_value(table, resolved), source),
        TypeKind::Map { .. } => mem.read_opaque_value(ptr, 8, zero_value(table, resolved), source),
        TypeKind::Interface { .. } => {
            mem.read_opaque_value(ptr, 16, zero_value(table, resolved), source)
        }
        TypeKind::Chan { .. } => mem.read_opaque_value(ptr, 8, zero_value(table, resolved), source),
        TypeKind::TaggedEnum { .. } => {
            let sz = table.size_of(resolved).unwrap_or(8) as usize;
            mem.read_opaque_value(ptr, sz, zero_value(table, resolved), source)
        }
        TypeKind::DynValue => mem.read_opaque_value(ptr, 8, zero_value(table, resolved), source),
        TypeKind::Rc { .. } => mem.read_opaque_value(ptr, 8, zero_value(table, resolved), source),
        TypeKind::RefCell { .. } => {
            mem.read_opaque_value(ptr, 8, zero_value(table, resolved), source)
        }
        TypeKind::Union { size, align, .. } => {
            let sz = *size as usize;
            let al = (*align as usize).max(1);
            let bytes = mem.read_raw(ptr, sz, al, source)?.to_vec();
            let off = (ptr.offset) as usize;
            let prov = mem
                .get_alloc(ptr.alloc_id)
                .and_then(|a| a.provenance.get(&off).copied());
            Ok(VmValue::Union {
                ty: resolved,
                bytes,
                provenance: prov,
            })
        }
        TypeKind::Unit | TypeKind::Enum { .. } | TypeKind::Named { .. } => {
            unreachable!("unwrapped non-unit type")
        }
    }
}
