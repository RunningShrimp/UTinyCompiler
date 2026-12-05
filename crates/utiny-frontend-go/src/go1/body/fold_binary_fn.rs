use super::*;

pub(super) fn fold_binary(
    op: BinOp,
    lhs: &ConstValue,
    rhs: &ConstValue,
    file: &str,
    span: &Range<usize>,
) -> Go1Result<ConstValue> {
    if let (ConstValue::Str(a), ConstValue::Str(b)) = (lhs, rhs) {
        return match op {
            BinOp::Add => {
                let mut combined = a.clone();
                combined.extend_from_slice(b);
                Ok(ConstValue::Str(combined))
            }
            BinOp::Eq => Ok(ConstValue::Bool(a == b)),
            BinOp::Ne => Ok(ConstValue::Bool(a != b)),
            BinOp::Lt => Ok(ConstValue::Bool(a < b)),
            BinOp::Le => Ok(ConstValue::Bool(a <= b)),
            BinOp::Gt => Ok(ConstValue::Bool(a > b)),
            BinOp::Ge => Ok(ConstValue::Bool(a >= b)),
            _ => Err(go1_error(
                file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "invalid operator on string constants",
            )),
        };
    }
    if matches!(op, BinOp::And | BinOp::Or) {
        let (ConstValue::Bool(l), ConstValue::Bool(r)) = (lhs, rhs) else {
            return Err(go1_error(
                file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "logical operator requires bool constants",
            ));
        };
        return Ok(ConstValue::Bool(if op == BinOp::And {
            *l && *r
        } else {
            *l || *r
        }));
    }
    if matches!(op, BinOp::Shl | BinOp::Shr) {
        let li = lhs.as_exact_bigint().ok_or_else(|| {
            go1_error(
                file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "shift requires integer constant",
            )
        })?;
        let ri = rhs.as_exact_bigint().ok_or_else(|| {
            go1_error(
                file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "shift count requires integer constant",
            )
        })?;
        let shift = ri.to_u64().ok_or_else(|| {
            go1_error(
                file,
                span.clone(),
                "E-CHECK-CONST-OVERFLOW",
                "type_check",
                "invalid constant shift count",
            )
        })?;
        if shift > 4096 {
            return Err(go1_error(
                file,
                span.clone(),
                "E-CHECK-CONST-OVERFLOW",
                "type_check",
                "constant shift count exceeds 4096",
            ));
        }
        let res = if op == BinOp::Shl {
            li.shl(shift as usize)
        } else {
            li.shr(shift as usize)
        };
        return Ok(if matches!(lhs, ConstValue::Rune(_)) {
            ConstValue::Rune(res)
        } else {
            ConstValue::Int(res)
        });
    }
    if matches!(lhs, ConstValue::Bool(_)) || matches!(rhs, ConstValue::Bool(_)) {
        if let (ConstValue::Bool(l), ConstValue::Bool(r)) = (lhs, rhs) {
            return match op {
                BinOp::Eq => Ok(ConstValue::Bool(l == r)),
                BinOp::Ne => Ok(ConstValue::Bool(l != r)),
                _ => Err(go1_error(
                    file,
                    span.clone(),
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "invalid operator on bool constants",
                )),
            };
        }
        return Err(go1_error(
            file,
            span.clone(),
            "E-TYPE-OPERATOR",
            "type_check",
            "cannot mix bool and numeric constants",
        ));
    }

    let max_rank = lhs.rank().max(rhs.rank());
    match max_rank {
        1 | 2 => {
            let l = lhs.as_exact_bigint().unwrap();
            let r = rhs.as_exact_bigint().unwrap();
            let wrap = |v: BigInt| {
                if max_rank == 2 {
                    ConstValue::Rune(v)
                } else {
                    ConstValue::Int(v)
                }
            };
            match op {
                BinOp::Add => Ok(wrap(l.add(&r))),
                BinOp::Sub => Ok(wrap(l.sub(&r))),
                BinOp::Mul => Ok(wrap(l.mul(&r))),
                BinOp::Div => {
                    let (q, _) = l.div_rem(&r).ok_or_else(|| {
                        go1_error(
                            file,
                            span.clone(),
                            "E-CHECK-DIV-ZERO",
                            "type_check",
                            "division by constant zero",
                        )
                    })?;
                    Ok(wrap(q))
                }
                BinOp::Rem => {
                    let (_, rem) = l.div_rem(&r).ok_or_else(|| {
                        go1_error(
                            file,
                            span.clone(),
                            "E-CHECK-DIV-ZERO",
                            "type_check",
                            "remainder by constant zero",
                        )
                    })?;
                    Ok(wrap(rem))
                }
                BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::BitClear => {
                    if let (Some(lu), Some(ru)) = (l.to_u64(), r.to_u64()) {
                        let res = match op {
                            BinOp::BitAnd => lu & ru,
                            BinOp::BitOr => lu | ru,
                            BinOp::BitXor => lu ^ ru,
                            BinOp::BitClear => lu & !ru,
                            _ => unreachable!(),
                        };
                        Ok(wrap(BigInt::from_u64(res)))
                    } else if let (Some(li), Some(ri)) = (l.to_i64(), r.to_i64()) {
                        let res = match op {
                            BinOp::BitAnd => li & ri,
                            BinOp::BitOr => li | ri,
                            BinOp::BitXor => li ^ ri,
                            BinOp::BitClear => li & !ri,
                            _ => unreachable!(),
                        };
                        Ok(wrap(BigInt::from_i64(res)))
                    } else {
                        Err(go1_error(
                            file,
                            span.clone(),
                            "E-CHECK-CONST-OVERFLOW",
                            "type_check",
                            "constant bitwise operand exceeds 64-bit range",
                        ))
                    }
                }
                BinOp::Eq => Ok(ConstValue::Bool(l == r)),
                BinOp::Ne => Ok(ConstValue::Bool(l != r)),
                BinOp::Lt => Ok(ConstValue::Bool(l < r)),
                BinOp::Le => Ok(ConstValue::Bool(l <= r)),
                BinOp::Gt => Ok(ConstValue::Bool(l > r)),
                BinOp::Ge => Ok(ConstValue::Bool(l >= r)),
                _ => Err(go1_error(
                    file,
                    span.clone(),
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "unsupported constant bitwise op",
                )),
            }
        }
        3 => {
            let l = lhs.as_exact_float().unwrap();
            let r = rhs.as_exact_float().unwrap();
            match op {
                BinOp::Add => Ok(ConstValue::Float(l.add(&r))),
                BinOp::Sub => Ok(ConstValue::Float(l.sub(&r))),
                BinOp::Mul => Ok(ConstValue::Float(l.mul(&r))),
                BinOp::Div => l.div(&r).map(ConstValue::Float).ok_or_else(|| {
                    go1_error(
                        file,
                        span.clone(),
                        "E-CHECK-DIV-ZERO",
                        "type_check",
                        "division by constant zero",
                    )
                }),
                BinOp::Eq => Ok(ConstValue::Bool(l.cmp_exact(&r) == Ordering::Equal)),
                BinOp::Ne => Ok(ConstValue::Bool(l.cmp_exact(&r) != Ordering::Equal)),
                BinOp::Lt => Ok(ConstValue::Bool(l.cmp_exact(&r) == Ordering::Less)),
                BinOp::Le => Ok(ConstValue::Bool(l.cmp_exact(&r) != Ordering::Greater)),
                BinOp::Gt => Ok(ConstValue::Bool(l.cmp_exact(&r) == Ordering::Greater)),
                BinOp::Ge => Ok(ConstValue::Bool(l.cmp_exact(&r) != Ordering::Less)),
                _ => Err(go1_error(
                    file,
                    span.clone(),
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "invalid operator on float constants",
                )),
            }
        }
        4 => {
            let (a, b) = lhs.as_exact_complex().unwrap();
            let (c, d) = rhs.as_exact_complex().unwrap();
            match op {
                BinOp::Add => Ok(ConstValue::Complex(a.add(&c), b.add(&d))),
                BinOp::Sub => Ok(ConstValue::Complex(a.sub(&c), b.sub(&d))),
                BinOp::Mul => {
                    let re = a.mul(&c).sub(&b.mul(&d));
                    let im = a.mul(&d).add(&b.mul(&c));
                    Ok(ConstValue::Complex(re, im))
                }
                BinOp::Div => {
                    let denom = c.mul(&c).add(&d.mul(&d));
                    let re = a.mul(&c).add(&b.mul(&d)).div(&denom).ok_or_else(|| {
                        go1_error(
                            file,
                            span.clone(),
                            "E-CHECK-DIV-ZERO",
                            "type_check",
                            "division by constant zero",
                        )
                    })?;
                    let im = b.mul(&c).sub(&a.mul(&d)).div(&denom).ok_or_else(|| {
                        go1_error(
                            file,
                            span.clone(),
                            "E-CHECK-DIV-ZERO",
                            "type_check",
                            "division by constant zero",
                        )
                    })?;
                    Ok(ConstValue::Complex(re, im))
                }
                BinOp::Eq => Ok(ConstValue::Bool(
                    a.cmp_exact(&c) == Ordering::Equal && b.cmp_exact(&d) == Ordering::Equal,
                )),
                BinOp::Ne => Ok(ConstValue::Bool(
                    a.cmp_exact(&c) != Ordering::Equal || b.cmp_exact(&d) != Ordering::Equal,
                )),
                _ => Err(go1_error(
                    file,
                    span.clone(),
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "invalid operator on complex constants",
                )),
            }
        }
        _ => unreachable!(),
    }
}
