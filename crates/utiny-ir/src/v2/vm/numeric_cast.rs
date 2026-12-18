use super::cast_helpers::{
    decode_int_to_ptr, decode_rune, encode_ptr_to_int_flat, eval_float_cast,
    materialize_string_const, rune_ptr, slice_val,
};
use super::*;

pub(super) fn eval_cast(
    table: &TypeTable,
    mem: &mut MemoryStore,
    value: VmValue,
    to_kind: &TypeKind,
    mode: CastMode,
    source: &SourceSpan,
) -> DiagnosticResult<VmValue> {
    if matches!(
        mode,
        CastMode::IntToFloat
            | CastMode::FloatToIntC11
            | CastMode::FloatToIntGo
            | CastMode::FloatToFloat
    ) {
        // ComplexToComplex deliberately stays in the main match below: it
        // needs Complex64/Complex128 value arms, not the float-only helper.
        return eval_float_cast(table, value, to_kind, mode, source);
    }
    match (mode, value, to_kind) {
        // C11 6.3.2.1p3: pointer, function-designator and array values pass
        // through / decay with only the type view changing.
        (
            CastMode::PtrToPtr,
            value @ (VmValue::Pointer { .. } | VmValue::FuncPtr { .. }),
            TypeKind::Pointer { .. },
        ) => Ok(value),
        (CastMode::PtrToPtr, VmValue::Array { elem_ty, elems }, TypeKind::Pointer { .. }) => {
            // C11 array-to-pointer decay: materialize the inline array value into
            // VM memory and yield a pointer to its first element.
            let esize = table.size_of(elem_ty).unwrap_or(1).max(1) as usize;
            let total = esize.checked_mul(elems.len()).ok_or_else(|| {
                Diagnostic::runtime_fault(
                    "E-VM-MEMORY-BUDGET",
                    "decayed array overflows VM memory budget",
                    "reduce array size",
                    Some(source),
                )
            })?;
            let handle = mem.alloc(total, esize, AllocKind::Heap, false, source)?;
            for (i, e) in elems.iter().enumerate() {
                let ep = PtrHandle {
                    offset: handle.offset + (i as i64) * esize as i64,
                    ..handle
                };
                store_value_to_mem(table, mem, ep, elem_ty, e, source)?;
            }
            Ok(VmValue::Pointer { handle })
        }
        (CastMode::PtrToInt, VmValue::Pointer { handle }, TypeKind::Int { width, signed }) => {
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: eval_int_cast(64, false, width.bits(), encode_ptr_to_int_flat(handle)),
            })
        }
        // W9-B: a function pointer casts to an integer like an object
        // pointer (C11 6.3.2.3). The VM encodes the function index + 1 so
        // that null == 0 and distinct functions keep distinct values.
        (CastMode::PtrToInt, VmValue::FuncPtr { function }, TypeKind::Int { width, signed }) => {
            let flat = function.map(|idx| idx as u64 + 1).unwrap_or(0);
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: eval_int_cast(64, false, width.bits(), flat),
            })
        }
        (CastMode::IntToPtr, VmValue::Int { bits, .. }, TypeKind::Pointer { .. }) => {
            Ok(VmValue::Pointer {
                handle: decode_int_to_ptr(bits),
            })
        }
        // W9-B: zero is the null function pointer; any other integer cannot
        // materialize a named function in the VM (function values carry the
        // function index only) — refuse cleanly instead of panicking. The
        // native channel carries the full clang-parity value semantics.
        (CastMode::IntToPtr, VmValue::Int { bits, .. }, TypeKind::Func { .. }) => {
            if bits == 0 {
                Ok(VmValue::FuncPtr { function: None })
            } else {
                Err(Diagnostic::runtime_fault(
                    "E-VM-FUNC-PTR-CAST",
                    "integer-to-function-pointer cast cannot materialize an unnamed function in the VM",
                    "run the native channel for integer-to-function-pointer value semantics",
                    Some(source),
                ))
            }
        }
        (CastMode::BytesToString, VmValue::Slice { data, len, .. }, TypeKind::String) => {
            if len == 0 || data.is_null() {
                return Ok(VmValue::String { bytes: Vec::new() });
            }
            let raw = mem.read_raw(data, len, 1, source)?.to_vec();
            Ok(VmValue::String { bytes: raw })
        }
        (CastMode::StringToBytes, VmValue::String { bytes }, TypeKind::Slice { elem }) => {
            let len = bytes.len();
            let data = mem.alloc(len, 1, AllocKind::SliceBacking, false, source)?;
            if len > 0 {
                mem.write_raw(data, &bytes, 1, source)?;
            }
            Ok(slice_val(*elem, data, len))
        }
        (CastMode::RunesToString, VmValue::Slice { data, len, .. }, TypeKind::String) => {
            let mut out = String::new();
            for i in 0..len {
                let b = mem.read_raw(rune_ptr(data, i), 4, 4, source)?;
                let ch = decode_rune(i64::from(i32::from_le_bytes(b.try_into().unwrap())));
                out.push(ch);
            }
            Ok(VmValue::String {
                bytes: out.into_bytes(),
            })
        }
        (CastMode::StringToRunes, VmValue::String { bytes }, TypeKind::Slice { elem }) => {
            let text = String::from_utf8_lossy(&bytes);
            let runes: Vec<i32> = text.chars().map(|c| c as i32).collect();
            let len = runes.len();
            let data = mem.alloc(len * 4, 4, AllocKind::SliceBacking, false, source)?;
            for (i, r) in runes.iter().enumerate() {
                mem.write_raw(rune_ptr(data, i), &r.to_le_bytes(), 4, source)?;
            }
            Ok(slice_val(*elem, data, len))
        }
        (
            CastMode::RuneToString,
            VmValue::Int {
                width,
                signed,
                bits,
            },
            TypeKind::String,
        ) => {
            let code = if signed {
                sign_extend(bits, width.bits())
            } else {
                truncate_bits(bits, width.bits()) as i64
            };
            let ch = decode_rune(code);
            let mut buf = [0_u8; 4];
            let s = ch.encode_utf8(&mut buf);
            Ok(VmValue::String {
                bytes: s.as_bytes().to_vec(),
            })
        }
        (
            CastMode::IntToInt,
            VmValue::Int {
                width: fw,
                signed: fs,
                bits,
            },
            TypeKind::Int {
                width: tw,
                signed: ts,
            },
        ) => Ok(VmValue::Int {
            width: *tw,
            signed: *ts,
            bits: eval_int_cast(fw.bits(), fs, tw.bits(), bits),
        }),
        (CastMode::StrToPtr, VmValue::String { bytes }, TypeKind::Pointer { .. }) => {
            let sptr = materialize_string_const(&bytes, mem, source)?;
            Ok(VmValue::Pointer { handle: sptr })
        }
        (CastMode::ScalarToBool, val, TypeKind::Bool) => {
            let truthy = match val {
                VmValue::Bool { value } => value,
                VmValue::Int { width, bits, .. } => truncate_bits(bits, width.bits()) != 0,
                VmValue::Float32 { bits } => f32::from_bits(bits) != 0.0,
                VmValue::Float64 { bits } => f64::from_bits(bits) != 0.0,
                VmValue::Complex64 { re_bits, im_bits } => {
                    f32::from_bits(re_bits) != 0.0 || f32::from_bits(im_bits) != 0.0
                }
                VmValue::Complex128 { re_bits, im_bits } => {
                    f64::from_bits(re_bits) != 0.0 || f64::from_bits(im_bits) != 0.0
                }
                VmValue::Pointer { handle } => !handle.is_null(),
                VmValue::FuncPtr { function } => function.is_some(),
                _ => unreachable!(),
            };
            Ok(VmValue::Bool { value: truthy })
        }
        (CastMode::BoolToInt, VmValue::Bool { value }, TypeKind::Int { width, signed }) => {
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: u64::from(value),
            })
        }
        (
            CastMode::FloatToComplex,
            VmValue::Float32 { bits },
            TypeKind::Complex {
                elem: FloatWidth::F32,
            },
        ) => Ok(VmValue::Complex64 {
            re_bits: bits,
            im_bits: 0,
        }),
        (
            CastMode::FloatToComplex,
            VmValue::Float32 { bits },
            TypeKind::Complex {
                elem: FloatWidth::F64,
            },
        ) => Ok(VmValue::Complex128 {
            re_bits: eval_f32_to_f64(bits),
            im_bits: 0,
        }),
        (
            CastMode::FloatToComplex,
            VmValue::Float64 { bits },
            TypeKind::Complex {
                elem: FloatWidth::F32,
            },
        ) => Ok(VmValue::Complex64 {
            re_bits: eval_f64_to_f32(bits),
            im_bits: 0,
        }),
        (
            CastMode::FloatToComplex,
            VmValue::Float64 { bits },
            TypeKind::Complex {
                elem: FloatWidth::F64,
            },
        ) => Ok(VmValue::Complex128 {
            re_bits: bits,
            im_bits: 0,
        }),
        (
            CastMode::ComplexToComplex,
            VmValue::Complex64 { re_bits, im_bits },
            TypeKind::Complex {
                elem: FloatWidth::F64,
            },
        ) => Ok(VmValue::Complex128 {
            re_bits: eval_f32_to_f64(re_bits),
            im_bits: eval_f32_to_f64(im_bits),
        }),
        (
            CastMode::ComplexToComplex,
            VmValue::Complex128 { re_bits, im_bits },
            TypeKind::Complex {
                elem: FloatWidth::F32,
            },
        ) => Ok(VmValue::Complex64 {
            re_bits: eval_f64_to_f32(re_bits),
            im_bits: eval_f64_to_f32(im_bits),
        }),
        (CastMode::ChanToDir, VmValue::Chan { elem_ty, chan_id }, TypeKind::Chan { .. }) => {
            Ok(VmValue::Chan { elem_ty, chan_id })
        }
        (CastMode::ComplexToComplex, same, _) => Ok(same),

        _ => {
            let _ = table;
            unreachable!("verified cast combination")
        }
    }
}
