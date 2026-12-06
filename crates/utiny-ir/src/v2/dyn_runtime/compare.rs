//! Structural equality and ordering between dynamic values.

use super::*;
use std::cmp::Ordering;

use super::errors::dyn_type_err;
use crate::v2::bigint::DetBigInt;
use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};

impl DynArena {
    pub fn dyn_eq(&self, a: &DynVal, b: &DynVal, depth: usize) -> bool {
        if depth > 32 {
            return false;
        }
        match (a, b) {
            (DynVal::Null, DynVal::Null) => true,
            (DynVal::Bool(x), DynVal::Bool(y)) => x == y,
            (DynVal::Bool(x), DynVal::Int(y)) => DetBigInt::from_i64(i64::from(*x)) == *y,
            (DynVal::Int(x), DynVal::Bool(y)) => *x == DetBigInt::from_i64(i64::from(*y)),
            (DynVal::Int(x), DynVal::Int(y)) => x == y,
            (DynVal::Float(x), DynVal::Float(y)) => f64::from_bits(*x) == f64::from_bits(*y),
            (DynVal::Int(x), DynVal::Float(y)) => x.to_f64() == f64::from_bits(*y),
            (DynVal::Float(x), DynVal::Int(y)) => f64::from_bits(*x) == y.to_f64(),
            (DynVal::Bool(x), DynVal::Float(y)) => f64::from(u8::from(*x)) == f64::from_bits(*y),
            (DynVal::Float(x), DynVal::Bool(y)) => f64::from_bits(*x) == f64::from(u8::from(*y)),
            (
                DynVal::Complex {
                    re_bits: r1,
                    im_bits: i1,
                },
                DynVal::Complex {
                    re_bits: r2,
                    im_bits: i2,
                },
            ) => {
                f64::from_bits(*r1) == f64::from_bits(*r2)
                    && f64::from_bits(*i1) == f64::from_bits(*i2)
            }
            (DynVal::Str(x), DynVal::Str(y)) | (DynVal::Bytes(x), DynVal::Bytes(y)) => x == y,
            (DynVal::Tuple(x), DynVal::Tuple(y)) => {
                x.len() == y.len() && x.iter().zip(y).all(|(u, v)| self.dyn_eq(u, v, depth + 1))
            }
            (DynVal::List(x), DynVal::List(y)) => {
                if x == y {
                    return true;
                }
                match (self.list(*x), self.list(*y)) {
                    (Some(lx), Some(ly)) => {
                        lx.len() == ly.len()
                            && lx.iter().zip(ly).all(|(u, v)| self.dyn_eq(u, v, depth + 1))
                    }
                    _ => false,
                }
            }
            (DynVal::Dict(x), DynVal::Dict(y)) => {
                if x == y {
                    return true;
                }
                match (self.dict(*x), self.dict(*y)) {
                    (Some(dx), Some(dy)) => {
                        dx.len() == dy.len()
                            && dx.iter().all(|(hk, _, vx)| {
                                dy.iter()
                                    .find(|(hk2, _, _)| hk2 == hk)
                                    .is_some_and(|(_, _, vy)| self.dyn_eq(vx, vy, depth + 1))
                            })
                    }
                    _ => false,
                }
            }
            (DynVal::Set(x), DynVal::Set(y)) => {
                if x == y {
                    return true;
                }
                match (self.set(*x), self.set(*y)) {
                    (Some(sx), Some(sy)) => {
                        sx.len() == sy.len()
                            && sx.iter().all(|(hk, _)| sy.iter().any(|(hk2, _)| hk2 == hk))
                    }
                    _ => false,
                }
            }
            (
                DynVal::Object {
                    class_id: c1,
                    attrs: a1,
                },
                DynVal::Object {
                    class_id: c2,
                    attrs: a2,
                },
            ) => c1 == c2 && a1 == a2,
            (
                DynVal::Func {
                    function: f1,
                    env: e1,
                },
                DynVal::Func {
                    function: f2,
                    env: e2,
                },
            ) => f1 == f2 && e1 == e2,
            _ => false,
        }
    }

    pub fn dyn_cmp(
        &self,
        a: &DynVal,
        b: &DynVal,
        source: &SourceSpan,
        depth: usize,
    ) -> DiagnosticResult<Option<Ordering>> {
        if depth > 32 {
            return Err(dyn_type_err("maximum comparison depth exceeded", source));
        }
        match (a, b) {
            (DynVal::Int(x), DynVal::Int(y)) => Ok(Some(x.cmp(y))),
            (DynVal::Bool(x), DynVal::Bool(y)) => Ok(Some(x.cmp(y))),
            (DynVal::Bool(x), DynVal::Int(y)) => {
                Ok(Some(DetBigInt::from_i64(i64::from(*x)).cmp(y)))
            }
            (DynVal::Int(x), DynVal::Bool(y)) => {
                Ok(Some(x.cmp(&DetBigInt::from_i64(i64::from(*y)))))
            }
            (DynVal::Float(x), DynVal::Float(y)) => {
                Ok(f64::from_bits(*x).partial_cmp(&f64::from_bits(*y)))
            }
            (DynVal::Int(x), DynVal::Float(y)) => Ok(x.to_f64().partial_cmp(&f64::from_bits(*y))),
            (DynVal::Float(x), DynVal::Int(y)) => Ok(f64::from_bits(*x).partial_cmp(&y.to_f64())),
            (DynVal::Bool(x), DynVal::Float(y)) => {
                Ok(f64::from(u8::from(*x)).partial_cmp(&f64::from_bits(*y)))
            }
            (DynVal::Float(x), DynVal::Bool(y)) => {
                Ok(f64::from_bits(*x).partial_cmp(&f64::from(u8::from(*y))))
            }
            (DynVal::Str(x), DynVal::Str(y)) | (DynVal::Bytes(x), DynVal::Bytes(y)) => {
                Ok(Some(x.cmp(y)))
            }
            (DynVal::Tuple(x), DynVal::Tuple(y)) => {
                for (u, v) in x.iter().zip(y) {
                    match self.dyn_cmp(u, v, source, depth + 1)? {
                        Some(Ordering::Equal) => continue,
                        other => return Ok(other),
                    }
                }
                Ok(Some(x.len().cmp(&y.len())))
            }
            (DynVal::List(x), DynVal::List(y)) => {
                let lx = self.list(*x).map(Vec::as_slice).unwrap_or(&[]);
                let ly = self.list(*y).map(Vec::as_slice).unwrap_or(&[]);
                for (u, v) in lx.iter().zip(ly) {
                    match self.dyn_cmp(u, v, source, depth + 1)? {
                        Some(Ordering::Equal) => continue,
                        other => return Ok(other),
                    }
                }
                Ok(Some(lx.len().cmp(&ly.len())))
            }
            _ => Err(dyn_type_err(
                "ordering comparison not supported between these dynamic types",
                source,
            )),
        }
    }
}

pub(super) fn dyn_is(a: &DynVal, b: &DynVal) -> bool {
    match (a, b) {
        (DynVal::Null, DynVal::Null) => true,
        (DynVal::Bool(x), DynVal::Bool(y)) => x == y,
        (DynVal::List(x), DynVal::List(y)) => x == y,
        (DynVal::Dict(x), DynVal::Dict(y)) => x == y,
        (DynVal::Set(x), DynVal::Set(y)) => x == y,
        (DynVal::Object { attrs: x, .. }, DynVal::Object { attrs: y, .. }) => x == y,
        (
            DynVal::Func {
                function: f1,
                env: e1,
            },
            DynVal::Func {
                function: f2,
                env: e2,
            },
        ) => f1 == f2 && e1 == e2,
        _ => a == b,
    }
}
