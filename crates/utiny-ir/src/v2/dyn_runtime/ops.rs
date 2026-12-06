//! Unary/binary operators and subscript access.

use super::*;
use std::cmp::Ordering;

use super::compare::dyn_is;
use super::errors::{bigint_err, dyn_type_err};
use super::numeric::{dyn_as_bigint, dyn_as_i64};
use super::slices::resolve_seq_index;
use crate::v2::bigint::DetBigInt;
use crate::v2::inst::{DynBinaryOp, DynUnaryOp};
use crate::v2::types::IntWidth;
use crate::v2::vm::VmValue;
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};
use utiny_core::numerics::canonicalize_f64;

impl DynArena {
    pub fn eval_unary(
        &mut self,
        op: DynUnaryOp,
        val: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<VmValue> {
        match op {
            DynUnaryOp::Truthy => Ok(VmValue::Bool {
                value: self.is_truthy(&val),
            }),
            DynUnaryOp::TypeTag => Ok(VmValue::Int {
                width: IntWidth::I32,
                signed: true,
                bits: Self::type_tag(&val) as u64,
            }),
            DynUnaryOp::Len => Ok(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: self.dyn_len(&val, source)? as u64,
            }),
            DynUnaryOp::ToStr => Ok(VmValue::String {
                bytes: self.format_val(&val, false, 0).into_bytes(),
            }),
            DynUnaryOp::Repr => Ok(VmValue::String {
                bytes: self.format_val(&val, true, 0).into_bytes(),
            }),
            DynUnaryOp::Not => Ok(VmValue::Dyn(DynVal::Bool(!self.is_truthy(&val)))),
            DynUnaryOp::Clone => Ok(VmValue::Dyn(val)),
            DynUnaryOp::Pos => match val {
                DynVal::Bool(b) => Ok(VmValue::Dyn(DynVal::Int(DetBigInt::from_i64(i64::from(b))))),
                DynVal::Int(_) | DynVal::Float(_) | DynVal::Complex { .. } => Ok(VmValue::Dyn(val)),
                _ => Err(dyn_type_err("bad operand type for unary +", source)),
            },
            DynUnaryOp::Neg => match val {
                DynVal::Bool(b) => Ok(VmValue::Dyn(DynVal::Int(DetBigInt::from_i64(-i64::from(
                    b,
                ))))),
                DynVal::Int(n) => Ok(VmValue::Dyn(DynVal::Int(n.neg()))),
                DynVal::Float(bits) => Ok(VmValue::Dyn(DynVal::Float(canonicalize_f64(
                    -f64::from_bits(bits),
                )))),
                DynVal::Complex { re_bits, im_bits } => Ok(VmValue::Dyn(DynVal::Complex {
                    re_bits: canonicalize_f64(-f64::from_bits(re_bits)),
                    im_bits: canonicalize_f64(-f64::from_bits(im_bits)),
                })),
                _ => Err(dyn_type_err("bad operand type for unary -", source)),
            },
            DynUnaryOp::BitNot => match val {
                DynVal::Bool(b) => Ok(VmValue::Dyn(DynVal::Int(
                    DetBigInt::from_i64(i64::from(b))
                        .bitnot()
                        .map_err(|e| bigint_err(e, source))?,
                ))),
                DynVal::Int(n) => Ok(VmValue::Dyn(DynVal::Int(
                    n.bitnot().map_err(|e| bigint_err(e, source))?,
                ))),
                _ => Err(dyn_type_err("bad operand type for unary ~", source)),
            },
        }
    }

    pub fn eval_binary(
        &mut self,
        op: DynBinaryOp,
        lhs: DynVal,
        rhs: DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<VmValue> {
        match op {
            DynBinaryOp::Is => Ok(VmValue::Bool {
                value: dyn_is(&lhs, &rhs),
            }),
            DynBinaryOp::Eq => Ok(VmValue::Bool {
                value: self.dyn_eq(&lhs, &rhs, 0),
            }),
            DynBinaryOp::Ne => Ok(VmValue::Bool {
                value: !self.dyn_eq(&lhs, &rhs, 0),
            }),
            DynBinaryOp::Lt | DynBinaryOp::Le | DynBinaryOp::Gt | DynBinaryOp::Ge => {
                let ord = self.dyn_cmp(&lhs, &rhs, source, 0)?;
                let b = matches!(
                    (op, ord),
                    (DynBinaryOp::Lt, Some(Ordering::Less))
                        | (DynBinaryOp::Le, Some(Ordering::Less | Ordering::Equal))
                        | (DynBinaryOp::Gt, Some(Ordering::Greater))
                        | (DynBinaryOp::Ge, Some(Ordering::Greater | Ordering::Equal))
                );
                Ok(VmValue::Bool { value: b })
            }
            DynBinaryOp::Contains => {
                let found = match &rhs {
                    DynVal::Str(hay) => match &lhs {
                        DynVal::Str(needle) => {
                            let h = String::from_utf8_lossy(hay);
                            let n = String::from_utf8_lossy(needle);
                            h.contains(n.as_ref())
                        }
                        _ => {
                            return Err(dyn_type_err(
                                "'in <string>' requires string as left operand",
                                source,
                            ));
                        }
                    },
                    DynVal::Bytes(hay) => match &lhs {
                        DynVal::Bytes(needle) => {
                            hay.windows(needle.len().max(1)).any(|w| {
                                if needle.is_empty() {
                                    true
                                } else {
                                    w == needle.as_slice()
                                }
                            }) || needle.is_empty()
                        }
                        DynVal::Int(n) => n
                            .to_u64()
                            .is_some_and(|v| v <= 255 && hay.contains(&(v as u8))),
                        _ => false,
                    },
                    DynVal::Tuple(items) => items.iter().any(|x| self.dyn_eq(x, &lhs, 0)),
                    DynVal::List(id) => self
                        .list(*id)
                        .is_some_and(|items| items.iter().any(|x| self.dyn_eq(x, &lhs, 0))),
                    DynVal::Dict(id) => {
                        let hk = to_hash_key(&lhs, source)?;
                        self.dict(*id)
                            .is_some_and(|entries| entries.iter().any(|(ehk, _, _)| *ehk == hk))
                    }
                    DynVal::Set(id) => {
                        let hk = to_hash_key(&lhs, source)?;
                        self.set(*id)
                            .is_some_and(|entries| entries.iter().any(|(ehk, _)| *ehk == hk))
                    }
                    _ => return Err(dyn_type_err("argument is not iterable for `in`", source)),
                };
                Ok(VmValue::Bool { value: found })
            }
            DynBinaryOp::GetItem => self.eval_get_item(&lhs, &rhs, source).map(VmValue::Dyn),
            DynBinaryOp::Add => self.eval_add(lhs, rhs, source).map(VmValue::Dyn),
            DynBinaryOp::Sub => self.eval_sub(lhs, rhs, source).map(VmValue::Dyn),
            DynBinaryOp::Mul => self.eval_mul(lhs, rhs, source).map(VmValue::Dyn),
            DynBinaryOp::TrueDiv => self.eval_truediv(lhs, rhs, source).map(VmValue::Dyn),
            DynBinaryOp::FloorDiv => self.eval_floordiv(lhs, rhs, source).map(VmValue::Dyn),
            DynBinaryOp::Mod => self.eval_mod(lhs, rhs, source).map(VmValue::Dyn),
            DynBinaryOp::Pow => self.eval_pow(lhs, rhs, source).map(VmValue::Dyn),
            DynBinaryOp::BitAnd | DynBinaryOp::BitOr | DynBinaryOp::BitXor => {
                self.eval_bitop(op, lhs, rhs, source).map(VmValue::Dyn)
            }
            DynBinaryOp::Shl | DynBinaryOp::Shr => {
                let a = dyn_as_bigint(&lhs, source)?;
                let b = dyn_as_bigint(&rhs, source)?;
                let res = if op == DynBinaryOp::Shl {
                    a.checked_shl(&b)
                } else {
                    a.checked_shr(&b)
                }
                .map_err(|e| bigint_err(e, source))?;
                Ok(VmValue::Dyn(DynVal::Int(res)))
            }
        }
    }

    fn eval_get_item(
        &self,
        container: &DynVal,
        key: &DynVal,
        source: &SourceSpan,
    ) -> DiagnosticResult<DynVal> {
        match container {
            DynVal::Str(bytes) => {
                let idx = dyn_as_i64(key, source)?;
                let chars: Vec<char> = String::from_utf8_lossy(bytes).chars().collect();
                let pos = resolve_seq_index(idx, chars.len(), source)?;
                Ok(DynVal::Str(chars[pos].to_string().into_bytes()))
            }
            DynVal::Bytes(bytes) => {
                let idx = dyn_as_i64(key, source)?;
                let pos = resolve_seq_index(idx, bytes.len(), source)?;
                Ok(DynVal::Int(DetBigInt::from_u64(u64::from(bytes[pos]))))
            }
            DynVal::Tuple(items) => {
                let idx = dyn_as_i64(key, source)?;
                let pos = resolve_seq_index(idx, items.len(), source)?;
                Ok(items[pos].clone())
            }
            DynVal::List(id) => {
                let idx = dyn_as_i64(key, source)?;
                let items = self
                    .list(*id)
                    .ok_or_else(|| dyn_type_err("invalid list handle", source))?;
                let pos = resolve_seq_index(idx, items.len(), source)?;
                Ok(items[pos].clone())
            }
            DynVal::Dict(id) => {
                let hk = to_hash_key(key, source)?;
                let entries = self
                    .dict(*id)
                    .ok_or_else(|| dyn_type_err("invalid dict handle", source))?;
                entries
                    .iter()
                    .find(|(ehk, _, _)| *ehk == hk)
                    .map(|(_, _, v)| v.clone())
                    .ok_or_else(|| {
                        Diagnostic::runtime_fault(
                            "E-VM-DYN-TYPE",
                            format!("KeyError: {}", self.format_val(key, true, 0)),
                            "check key presence with `in` or `.get()`",
                            Some(source),
                        )
                    })
            }
            _ => Err(dyn_type_err("object is not subscriptable", source)),
        }
    }
}
