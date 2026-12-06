//! Numeric coercion and arithmetic primitives on dynamic values.

use super::*;

use super::errors::{bigint_err, dyn_type_err};
use crate::v2::bigint::DetBigInt;
use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};
use utiny_core::numerics::canonicalize_f64;

pub(super) fn is_int_like(v: &DynVal) -> bool {
    matches!(v, DynVal::Int(_) | DynVal::Bool(_))
}

pub(super) fn dyn_as_bigint(v: &DynVal, source: &SourceSpan) -> DiagnosticResult<DetBigInt> {
    match v {
        DynVal::Int(n) => Ok(n.clone()),
        DynVal::Bool(b) => Ok(DetBigInt::from_i64(i64::from(*b))),
        _ => Err(dyn_type_err("expected integer operand", source)),
    }
}

pub(super) fn dyn_as_i64(v: &DynVal, source: &SourceSpan) -> DiagnosticResult<i64> {
    dyn_as_bigint(v, source)?
        .to_i64()
        .ok_or_else(|| dyn_type_err("integer index out of 64-bit range", source))
}

pub(super) fn opt_i64(v: &DynVal, source: &SourceSpan) -> DiagnosticResult<Option<i64>> {
    if matches!(v, DynVal::Null) {
        Ok(None)
    } else {
        Ok(Some(dyn_as_i64(v, source)?))
    }
}

pub(super) fn dyn_as_f64(v: &DynVal, source: &SourceSpan) -> DiagnosticResult<f64> {
    match v {
        DynVal::Float(bits) => Ok(f64::from_bits(*bits)),
        DynVal::Int(n) => Ok(n.to_f64()),
        DynVal::Bool(b) => Ok(f64::from(u8::from(*b))),
        _ => Err(dyn_type_err("expected numeric operand", source)),
    }
}

pub(super) fn as_complex(v: &DynVal) -> Option<(f64, f64)> {
    match v {
        DynVal::Complex { re_bits, im_bits } => {
            Some((f64::from_bits(*re_bits), f64::from_bits(*im_bits)))
        }
        DynVal::Float(bits) => Some((f64::from_bits(*bits), 0.0)),
        DynVal::Int(n) => Some((n.to_f64(), 0.0)),
        DynVal::Bool(b) => Some((f64::from(u8::from(*b)), 0.0)),
        _ => None,
    }
}
pub(super) fn eval_numeric_add(
    lhs: DynVal,
    rhs: DynVal,
    source: &SourceSpan,
) -> DiagnosticResult<DynVal> {
    if is_int_like(&lhs) && is_int_like(&rhs) {
        let a = dyn_as_bigint(&lhs, source)?;
        let b = dyn_as_bigint(&rhs, source)?;
        return Ok(DynVal::Int(
            a.checked_add(&b).map_err(|e| bigint_err(e, source))?,
        ));
    }
    if matches!(lhs, DynVal::Complex { .. }) || matches!(rhs, DynVal::Complex { .. }) {
        let (r1, i1) = as_complex(&lhs).ok_or_else(|| dyn_type_err("unsupported +", source))?;
        let (r2, i2) = as_complex(&rhs).ok_or_else(|| dyn_type_err("unsupported +", source))?;
        return Ok(DynVal::Complex {
            re_bits: canonicalize_f64(r1 + r2),
            im_bits: canonicalize_f64(i1 + i2),
        });
    }
    let a = dyn_as_f64(&lhs, source)?;
    let b = dyn_as_f64(&rhs, source)?;
    Ok(DynVal::Float(canonicalize_f64(a + b)))
}

pub(super) fn eval_numeric_sub(
    lhs: DynVal,
    rhs: DynVal,
    source: &SourceSpan,
) -> DiagnosticResult<DynVal> {
    if is_int_like(&lhs) && is_int_like(&rhs) {
        let a = dyn_as_bigint(&lhs, source)?;
        let b = dyn_as_bigint(&rhs, source)?;
        return Ok(DynVal::Int(
            a.checked_sub(&b).map_err(|e| bigint_err(e, source))?,
        ));
    }
    if matches!(lhs, DynVal::Complex { .. }) || matches!(rhs, DynVal::Complex { .. }) {
        let (r1, i1) = as_complex(&lhs).ok_or_else(|| dyn_type_err("unsupported -", source))?;
        let (r2, i2) = as_complex(&rhs).ok_or_else(|| dyn_type_err("unsupported -", source))?;
        return Ok(DynVal::Complex {
            re_bits: canonicalize_f64(r1 - r2),
            im_bits: canonicalize_f64(i1 - i2),
        });
    }
    let a = dyn_as_f64(&lhs, source)?;
    let b = dyn_as_f64(&rhs, source)?;
    Ok(DynVal::Float(canonicalize_f64(a - b)))
}

pub(super) fn eval_numeric_mul(
    lhs: DynVal,
    rhs: DynVal,
    source: &SourceSpan,
) -> DiagnosticResult<DynVal> {
    if is_int_like(&lhs) && is_int_like(&rhs) {
        let a = dyn_as_bigint(&lhs, source)?;
        let b = dyn_as_bigint(&rhs, source)?;
        return Ok(DynVal::Int(
            a.checked_mul(&b).map_err(|e| bigint_err(e, source))?,
        ));
    }
    if matches!(lhs, DynVal::Complex { .. }) || matches!(rhs, DynVal::Complex { .. }) {
        let (r1, i1) = as_complex(&lhs).ok_or_else(|| dyn_type_err("unsupported *", source))?;
        let (r2, i2) = as_complex(&rhs).ok_or_else(|| dyn_type_err("unsupported *", source))?;
        return Ok(DynVal::Complex {
            re_bits: canonicalize_f64(r1 * r2 - i1 * i2),
            im_bits: canonicalize_f64(r1 * i2 + i1 * r2),
        });
    }
    let a = dyn_as_f64(&lhs, source)?;
    let b = dyn_as_f64(&rhs, source)?;
    Ok(DynVal::Float(canonicalize_f64(a * b)))
}
