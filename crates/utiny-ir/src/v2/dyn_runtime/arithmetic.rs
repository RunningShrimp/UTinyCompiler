//! Arithmetic, division and bitwise operator families.

use super::*;

use super::errors::{bigint_err, div_zero_err};
use super::numeric::{
    as_complex, dyn_as_bigint, dyn_as_f64, dyn_as_i64, eval_numeric_add, eval_numeric_mul,
    eval_numeric_sub, is_int_like,
};
use crate::v2::inst::DynBinaryOp;
use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};
use utiny_core::numerics::canonicalize_f64;

impl DynArena {
    pub(super) fn eval_add(
        &mut self,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        match (lhs, rhs) {
            (DynVal::Str(mut a), DynVal::Str(b)) => {
                a.extend_from_slice(&b);
                Ok(DynVal::Str(a))
            }
            (DynVal::Bytes(mut a), DynVal::Bytes(b)) => {
                a.extend_from_slice(&b);
                Ok(DynVal::Bytes(a))
            }
            (DynVal::Tuple(mut a), DynVal::Tuple(b)) => {
                a.extend(b);
                Ok(DynVal::Tuple(a))
            }
            (DynVal::List(a), DynVal::List(b)) => {
                let mut combined = self.list(a).cloned().unwrap_or_default();
                if let Some(lb) = self.list(b) {
                    combined.extend(lb.iter().cloned());
                }
                let id = self.new_list(combined, source)?;
                Ok(DynVal::List(id))
            }
            (a, b) => eval_numeric_add(a, b, source),
        }
    }

    pub(super) fn eval_sub(
        &mut self,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        if let (DynVal::Set(a), DynVal::Set(b)) = (&lhs, &rhs) {
            let sa = self.set(*a).cloned().unwrap_or_default();
            let sb = self.set(*b).cloned().unwrap_or_default();
            let diff: Vec<DynVal> = sa
                .into_iter()
                .filter(|(hk, _)| !sb.iter().any(|(hk2, _)| hk2 == hk))
                .map(|(_, v)| v)
                .collect();
            let id = self.new_set(diff, source)?;
            return Ok(DynVal::Set(id));
        }
        eval_numeric_sub(lhs, rhs, source)
    }

    pub(super) fn eval_mul(
        &mut self,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        match (&lhs, &rhs) {
            (DynVal::Str(s), DynVal::Int(_) | DynVal::Bool(_)) => {
                let n = dyn_as_i64(&rhs, source)?.max(0) as usize;
                self.charge(s.len().saturating_mul(n) / 16 + 1, source)?;
                Ok(DynVal::Str(s.repeat(n)))
            }
            (DynVal::Int(_) | DynVal::Bool(_), DynVal::Str(s)) => {
                let n = dyn_as_i64(&lhs, source)?.max(0) as usize;
                self.charge(s.len().saturating_mul(n) / 16 + 1, source)?;
                Ok(DynVal::Str(s.repeat(n)))
            }
            (DynVal::List(id), DynVal::Int(_) | DynVal::Bool(_)) => {
                let n = dyn_as_i64(&rhs, source)?.max(0) as usize;
                let items = self.list(*id).cloned().unwrap_or_default();
                self.ensure_budget(items.len().saturating_mul(n), source)?;
                let nid = self.new_list(repeat_items(&items, n), source)?;
                Ok(DynVal::List(nid))
            }
            (DynVal::Int(_) | DynVal::Bool(_), DynVal::List(id)) => {
                let n = dyn_as_i64(&lhs, source)?.max(0) as usize;
                let items = self.list(*id).cloned().unwrap_or_default();
                self.ensure_budget(items.len().saturating_mul(n), source)?;
                let nid = self.new_list(repeat_items(&items, n), source)?;
                Ok(DynVal::List(nid))
            }
            (DynVal::Tuple(items), DynVal::Int(_) | DynVal::Bool(_)) => {
                let n = dyn_as_i64(&rhs, source)?.max(0) as usize;
                // tuples take no budget (as everywhere else), but one that
                // could not fit is still refused before it is built
                self.ensure_budget(items.len().saturating_mul(n), source)?;
                Ok(DynVal::Tuple(repeat_items(items, n)))
            }
            _ => eval_numeric_mul(lhs, rhs, source),
        }
    }

    pub(super) fn eval_truediv(
        &self,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        if let (Some((r1, i1)), Some((r2, i2))) = (as_complex(&lhs), as_complex(&rhs)) {
            if matches!(lhs, DynVal::Complex { .. }) || matches!(rhs, DynVal::Complex { .. }) {
                let denom = r2 * r2 + i2 * i2;
                if denom == 0.0 {
                    return Err(div_zero_err(source));
                }
                return Ok(DynVal::Complex {
                    re_bits: canonicalize_f64((r1 * r2 + i1 * i2) / denom),
                    im_bits: canonicalize_f64((i1 * r2 - r1 * i2) / denom),
                });
            }
        }
        let a = dyn_as_f64(&lhs, source)?;
        let b = dyn_as_f64(&rhs, source)?;
        if b == 0.0 {
            return Err(div_zero_err(source));
        }
        Ok(DynVal::Float(canonicalize_f64(a / b)))
    }

    pub(super) fn eval_floordiv(
        &self,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        if is_int_like(&lhs) && is_int_like(&rhs) {
            let a = dyn_as_bigint(&lhs, source)?;
            let b = dyn_as_bigint(&rhs, source)?;
            let (q, _) = a.floor_div_mod(&b).map_err(|e| bigint_err(e, source))?;
            return Ok(DynVal::Int(q));
        }
        let a = dyn_as_f64(&lhs, source)?;
        let b = dyn_as_f64(&rhs, source)?;
        if b == 0.0 {
            return Err(div_zero_err(source));
        }
        Ok(DynVal::Float(canonicalize_f64((a / b).floor())))
    }

    pub(super) fn eval_mod(
        &self,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        if is_int_like(&lhs) && is_int_like(&rhs) {
            let a = dyn_as_bigint(&lhs, source)?;
            let b = dyn_as_bigint(&rhs, source)?;
            let (_, r) = a.floor_div_mod(&b).map_err(|e| bigint_err(e, source))?;
            return Ok(DynVal::Int(r));
        }
        let a = dyn_as_f64(&lhs, source)?;
        let b = dyn_as_f64(&rhs, source)?;
        if b == 0.0 {
            return Err(div_zero_err(source));
        }
        let mut r = a % b;
        if r != 0.0 && ((r < 0.0) != (b < 0.0)) {
            r += b;
        }
        Ok(DynVal::Float(canonicalize_f64(r)))
    }

    pub(super) fn eval_pow(
        &self,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        if is_int_like(&lhs) && is_int_like(&rhs) {
            let a = dyn_as_bigint(&lhs, source)?;
            let b = dyn_as_bigint(&rhs, source)?;
            if !b.is_negative() {
                if let Some(exp) = b.to_u64().and_then(|e| u32::try_from(e).ok()) {
                    let p = a.checked_pow(exp).map_err(|e| bigint_err(e, source))?;
                    return Ok(DynVal::Int(p));
                }
            }
        }
        let a = dyn_as_f64(&lhs, source)?;
        let b = dyn_as_f64(&rhs, source)?;
        if a == 0.0 && b < 0.0 {
            return Err(div_zero_err(source));
        }
        Ok(DynVal::Float(canonicalize_f64(a.powf(b))))
    }

    pub(super) fn eval_bitop(
        &mut self,
        op: DynBinaryOp,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        if let (DynVal::Bool(a), DynVal::Bool(b)) = (&lhs, &rhs) {
            let res = match op {
                DynBinaryOp::BitAnd => *a && *b,
                DynBinaryOp::BitOr => *a || *b,
                DynBinaryOp::BitXor => *a ^ *b,
                _ => unreachable!(),
            };
            return Ok(DynVal::Bool(res));
        }
        if let (DynVal::Dict(a), DynVal::Dict(b)) = (&lhs, &rhs) {
            if op == DynBinaryOp::BitOr {
                let mut pairs: Vec<(DynVal, DynVal)> = self
                    .dict(*a)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(_, k, v)| (k, v))
                    .collect();
                for (_, k, v) in self.dict(*b).cloned().unwrap_or_default() {
                    pairs.push((k, v));
                }
                let id = self.new_dict(pairs, source)?;
                return Ok(DynVal::Dict(id));
            }
        }
        if let (DynVal::Set(a), DynVal::Set(b)) = (&lhs, &rhs) {
            let sa = self.set(*a).cloned().unwrap_or_default();
            let sb = self.set(*b).cloned().unwrap_or_default();
            let items: Vec<DynVal> = match op {
                DynBinaryOp::BitOr => sa.into_iter().chain(sb).map(|(_, v)| v).collect(),
                DynBinaryOp::BitAnd => sa
                    .into_iter()
                    .filter(|(hk, _)| sb.iter().any(|(hk2, _)| hk2 == hk))
                    .map(|(_, v)| v)
                    .collect(),
                DynBinaryOp::BitXor => sa
                    .iter()
                    .filter(|(hk, _)| !sb.iter().any(|(hk2, _)| hk2 == hk))
                    .chain(
                        sb.iter()
                            .filter(|(hk, _)| !sa.iter().any(|(hk2, _)| hk2 == hk)),
                    )
                    .map(|(_, v)| v.clone())
                    .collect(),
                _ => unreachable!(),
            };
            let id = self.new_set(items, source)?;
            return Ok(DynVal::Set(id));
        }
        let a = dyn_as_bigint(&lhs, source)?;
        let b = dyn_as_bigint(&rhs, source)?;
        let res = match op {
            DynBinaryOp::BitAnd => a.bitand(&b),
            DynBinaryOp::BitOr => a.bitor(&b),
            DynBinaryOp::BitXor => a.bitxor(&b),
            _ => unreachable!(),
        }
        .map_err(|e| bigint_err(e, source))?;
        Ok(DynVal::Int(res))
    }
}

/// `items` repeated `n` times: the result of `seq * n` (a negative count is
/// already 0). An empty sequence is free whatever the count, which is never
/// iterated for it.
fn repeat_items(items: &[DynVal], n: usize) -> Vec<DynVal> {
    let mut out = Vec::with_capacity(items.len().saturating_mul(n));
    if !items.is_empty() {
        for _ in 0..n {
            out.extend_from_slice(items);
        }
    }
    out
}
