//! Bridge between static VM values and dynamic arena values.

use super::errors::dyn_type_err;
use super::value::{DynHashKey, DynVal};
use crate::v2::bigint::DetBigInt;
use crate::v2::inst::DynLiteral;
use crate::v2::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};
use crate::v2::vm::VmValue;
use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};
use utiny_core::numerics::{canonicalize_f32, canonicalize_f64, sign_extend, truncate_bits};

pub fn box_vm_value(val: VmValue) -> DynVal {
    match val {
        VmValue::Bool { value } => DynVal::Bool(value),
        VmValue::Int {
            width,
            signed,
            bits,
        } => {
            if signed {
                DynVal::Int(DetBigInt::from_i64(sign_extend(bits, width.bits())))
            } else {
                DynVal::Int(DetBigInt::from_u64(truncate_bits(bits, width.bits())))
            }
        }
        VmValue::Float32 { bits } => {
            DynVal::Float(canonicalize_f64(f64::from(f32::from_bits(bits))))
        }
        VmValue::Float64 { bits } => DynVal::Float(bits),
        VmValue::Complex64 { re_bits, im_bits } => DynVal::Complex {
            re_bits: canonicalize_f64(f64::from(f32::from_bits(re_bits))),
            im_bits: canonicalize_f64(f64::from(f32::from_bits(im_bits))),
        },
        VmValue::Complex128 { re_bits, im_bits } => DynVal::Complex { re_bits, im_bits },
        VmValue::String { bytes } => DynVal::Str(bytes),
        VmValue::FuncPtr { function: Some(f) } => DynVal::Func {
            function: f,
            env: None,
        },
        VmValue::Closure {
            function: Some(f),
            env,
        } => DynVal::Func { function: f, env },
        VmValue::Dyn(d) => d,
        _ => DynVal::Null,
    }
}

pub fn unbox_dyn_value(
    table: &TypeTable,
    to_ty: TypeId,
    val: DynVal,
    source: &SourceSpan,
) -> DiagnosticResult<VmValue> {
    let resolved = table.unwrap_named(to_ty);
    match (table.get(resolved).expect("verified ty"), val) {
        (TypeKind::Bool, DynVal::Bool(value)) => Ok(VmValue::Bool { value }),
        (TypeKind::Int { width, signed }, DynVal::Int(n)) => {
            unbox_int_bigint(*width, *signed, &n, source)
        }
        (TypeKind::Int { width, signed }, DynVal::Bool(b)) => {
            unbox_int_bigint(*width, *signed, &DetBigInt::from_i64(i64::from(b)), source)
        }
        (
            TypeKind::Float {
                width: FloatWidth::F64,
            },
            DynVal::Float(bits),
        ) => Ok(VmValue::Float64 { bits }),
        (
            TypeKind::Float {
                width: FloatWidth::F64,
            },
            DynVal::Int(n),
        ) => Ok(VmValue::Float64 {
            bits: canonicalize_f64(n.to_f64()),
        }),
        (
            TypeKind::Float {
                width: FloatWidth::F32,
            },
            DynVal::Float(bits),
        ) => Ok(VmValue::Float32 {
            bits: canonicalize_f32(f64::from_bits(bits) as f32),
        }),
        (
            TypeKind::Complex {
                elem: FloatWidth::F64,
            },
            DynVal::Complex { re_bits, im_bits },
        ) => Ok(VmValue::Complex128 { re_bits, im_bits }),
        (TypeKind::String, DynVal::Str(bytes)) => Ok(VmValue::String { bytes }),
        (
            TypeKind::Func {
                is_closure: false, ..
            },
            DynVal::Func { function, .. },
        ) => Ok(VmValue::FuncPtr {
            function: Some(function),
        }),
        (
            TypeKind::Func {
                is_closure: true, ..
            },
            DynVal::Func { function, env },
        ) => Ok(VmValue::Closure {
            function: Some(function),
            env,
        }),
        _ => Err(dyn_type_err(
            "cannot unbox dynamic value to target static type",
            source,
        )),
    }
}

pub fn eval_dyn_const(lit: &DynLiteral) -> DynVal {
    match lit {
        DynLiteral::Null => DynVal::Null,
        DynLiteral::Bool(b) => DynVal::Bool(*b),
        DynLiteral::BigInt(dec) => {
            DynVal::Int(DetBigInt::parse_decimal(dec).expect("verified BigInt literal"))
        }
        DynLiteral::Float(bits) => DynVal::Float(canonicalize_f64(f64::from_bits(*bits))),
        DynLiteral::Complex { re_bits, im_bits } => DynVal::Complex {
            re_bits: canonicalize_f64(f64::from_bits(*re_bits)),
            im_bits: canonicalize_f64(f64::from_bits(*im_bits)),
        },
        DynLiteral::Str(b) => DynVal::Str(b.clone()),
        DynLiteral::Bytes(b) => DynVal::Bytes(b.clone()),
    }
}

fn unbox_int_bigint(
    width: IntWidth,
    signed: bool,
    n: &DetBigInt,
    source: &SourceSpan,
) -> DiagnosticResult<VmValue> {
    if signed {
        let Some(v) = n.to_i64() else {
            return Err(dyn_type_err("integer exceeds target signed width", source));
        };
        let min = -(1_i128 << (width.bits() - 1));
        let max = (1_i128 << (width.bits() - 1)) - 1;
        if i128::from(v) < min || i128::from(v) > max {
            return Err(dyn_type_err("integer exceeds target signed width", source));
        }
        Ok(VmValue::Int {
            width,
            signed: true,
            bits: truncate_bits(v as u64, width.bits()),
        })
    } else {
        let Some(v) = n.to_u64() else {
            return Err(dyn_type_err(
                "integer exceeds target unsigned width",
                source,
            ));
        };
        let max = if width.bits() == 64 {
            u64::MAX
        } else {
            (1_u64 << width.bits()) - 1
        };
        if v > max {
            return Err(dyn_type_err(
                "integer exceeds target unsigned width",
                source,
            ));
        }
        Ok(VmValue::Int {
            width,
            signed: false,
            bits: truncate_bits(v, width.bits()),
        })
    }
}

pub fn to_hash_key(v: &DynVal, source: &SourceSpan) -> DiagnosticResult<DynHashKey> {
    match v {
        DynVal::Null => Ok(DynHashKey::Null),
        DynVal::Bool(b) => Ok(DynHashKey::Int(DetBigInt::from_i64(i64::from(*b)))),
        DynVal::Int(n) => Ok(DynHashKey::Int(n.clone())),
        DynVal::Float(bits) => {
            let x = f64::from_bits(*bits);
            if x.is_finite() && x.fract() == 0.0 && x >= (i64::MIN as f64) && x <= (i64::MAX as f64)
            {
                Ok(DynHashKey::Int(DetBigInt::from_i64(x as i64)))
            } else {
                Ok(DynHashKey::Float(canonicalize_f64(if x == 0.0 {
                    0.0
                } else {
                    x
                })))
            }
        }
        DynVal::Str(b) => Ok(DynHashKey::Str(b.clone())),
        DynVal::Bytes(b) => Ok(DynHashKey::Bytes(b.clone())),
        DynVal::Tuple(items) => {
            let mut ks = Vec::with_capacity(items.len());
            for item in items {
                ks.push(to_hash_key(item, source)?);
            }
            Ok(DynHashKey::Tuple(ks))
        }
        DynVal::Object { class_id, attrs } => Ok(DynHashKey::Obj(*class_id, *attrs)),
        DynVal::Func { function, env } => Ok(DynHashKey::Func(*function, *env)),
        DynVal::List(_) | DynVal::Dict(_) | DynVal::Set(_) | DynVal::Complex { .. } => {
            Err(dyn_type_err("unhashable type for dict/set key", source))
        }
    }
}
