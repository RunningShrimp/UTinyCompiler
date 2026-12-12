//! Shared plumbing for `vm/numeric_cast.rs`: C11 float→int faults and the
//! rune/string buffer helpers used by the Cast conversion arms.

use super::*;

/// Shared out-of-range/NaN fault for both C11 float→int narrowing arms.
pub(super) fn float_to_int_fault(source: &SourceSpan) -> Box<Diagnostic> {
    Diagnostic::runtime_fault(
        "E-VM-FLOAT-TO-INT",
        "float-to-integer conversion out of range or NaN",
        "ensure the floating-point value fits within the target integer range",
        Some(source),
    )
}

/// Byte address of rune `i` in a UTF-32 buffer based at `base`.
pub(super) fn rune_ptr(base: PtrHandle, i: usize) -> PtrHandle {
    PtrHandle {
        offset: base.offset + (i as i64) * 4,
        ..base
    }
}

/// Lossy Unicode scalar decode (falls back to U+FFFD).
pub(super) fn decode_rune(code: i64) -> char {
    u32::try_from(code)
        .ok()
        .and_then(char::from_u32)
        .unwrap_or('\u{FFFD}')
}

/// Runes/bytes slice value with `cap == len`.
pub(super) fn slice_val(elem: TypeId, data: PtrHandle, len: usize) -> VmValue {
    VmValue::Slice {
        elem_ty: elem,
        data,
        len,
        cap: len,
    }
}

/// Flat pointer→integer encoding shared by `CastMode::PtrToInt`: the
/// allocation id sits above the low 40 bits, the byte offset inside them;
/// null == 0 and alignment-idiom low bits keep native parity.
pub(super) fn encode_ptr_to_int_flat(handle: PtrHandle) -> u64 {
    const OFFSET_BITS: u32 = 40;
    handle.alloc_id.wrapping_shl(OFFSET_BITS)
        | (handle.offset as u64 & ((1_u64 << OFFSET_BITS) - 1))
}

/// Symmetric decode of [`encode_ptr_to_int_flat`] for `CastMode::IntToPtr`;
/// only round trips and comparisons are meaningful afterwards —
/// dereferencing is VM-undefined.
/// Materialize an IR string constant as an immutable StringConst buffer
/// (NUL appended by the zero-initialized tail) and return its address,
/// for [temp.local]-style string-to-pointer decays (N-28).
pub(super) fn materialize_string_const(
    bytes: &[u8],
    mem: &mut MemoryStore,
    source: &SourceSpan,
) -> DiagnosticResult<PtrHandle> {
    let sptr = mem.alloc(bytes.len() + 1, 1, AllocKind::StringConst, true, source)?;
    mem.write_raw(sptr, bytes, bytes.len(), source)?;
    Ok(sptr)
}

pub(super) fn decode_int_to_ptr(bits: u64) -> PtrHandle {
    const OFFSET_BITS: u32 = 40;
    PtrHandle {
        alloc_id: bits >> OFFSET_BITS,
        offset: (bits & ((1_u64 << OFFSET_BITS) - 1)) as i64,
        generation: 0,
    }
}

/// Floating-point / complex cast arms, split out of `eval_cast` to keep it
/// under the layout gate (TEST-LAYOUT-07, 2026-12-12).
pub(super) fn eval_float_cast(
    _table: &TypeTable,
    value: VmValue,
    to_kind: &TypeKind,
    mode: CastMode,
    source: &SourceSpan,
) -> DiagnosticResult<VmValue> {
    match (mode, value, to_kind) {
        (
            CastMode::IntToFloat,
            VmValue::Int {
                width: fw,
                signed: fs,
                bits,
            },
            TypeKind::Float {
                width: FloatWidth::F32,
            },
        ) => Ok(VmValue::Float32 {
            bits: eval_int_to_f32(fw.bits(), fs, bits),
        }),
        (
            CastMode::IntToFloat,
            VmValue::Int {
                width: fw,
                signed: fs,
                bits,
            },
            TypeKind::Float {
                width: FloatWidth::F64,
            },
        ) => Ok(VmValue::Float64 {
            bits: eval_int_to_f64(fw.bits(), fs, bits),
        }),
        (CastMode::FloatToIntC11, VmValue::Float32 { bits }, TypeKind::Int { width, signed }) => {
            let out =
                match eval_float_to_int_c11(f64::from(f32::from_bits(bits)), width.bits(), *signed)
                {
                    Ok(out) => out,
                    Err(_) => return Err(float_to_int_fault(source)),
                };
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: out,
            })
        }
        (CastMode::FloatToIntC11, VmValue::Float64 { bits }, TypeKind::Int { width, signed }) => {
            let out = match eval_float_to_int_c11(f64::from_bits(bits), width.bits(), *signed) {
                Ok(out) => out,
                Err(_) => return Err(float_to_int_fault(source)),
            };
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: out,
            })
        }
        (CastMode::FloatToIntGo, VmValue::Float32 { bits }, TypeKind::Int { width, signed }) => {
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: eval_float_to_int_go(f64::from(f32::from_bits(bits)), width.bits(), *signed),
            })
        }
        (CastMode::FloatToIntGo, VmValue::Float64 { bits }, TypeKind::Int { width, signed }) => {
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: eval_float_to_int_go(f64::from_bits(bits), width.bits(), *signed),
            })
        }
        (
            CastMode::FloatToFloat,
            VmValue::Float32 { bits },
            TypeKind::Float {
                width: FloatWidth::F64,
            },
        ) => Ok(VmValue::Float64 {
            bits: eval_f32_to_f64(bits),
        }),
        (
            CastMode::FloatToFloat,
            VmValue::Float64 { bits },
            TypeKind::Float {
                width: FloatWidth::F32,
            },
        ) => Ok(VmValue::Float32 {
            bits: eval_f64_to_f32(bits),
        }),
        (CastMode::FloatToFloat, same, _) => Ok(same),
        _ => unreachable!("verified cast combination"),
    }
}
