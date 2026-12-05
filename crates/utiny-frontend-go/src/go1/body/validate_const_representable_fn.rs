use super::*;

pub(super) fn validate_const_representable(
    file: &str,
    span: &Range<usize>,
    val: &ConstValue,
    target: &GoType,
    env: &GoTypeEnv,
    code: &str,
) -> Go1Result<()> {
    if target.is_poisoned() {
        return Ok(());
    }
    let (constraint_id, explain_id) = match code {
        "E-TYPE-ARGUMENT" => ("type.argument.exact", "type.argument.exact"),
        "E-TYPE-RETURN" => ("type.return.exact", "type.return.exact"),
        "E-TYPE-CONVERSION" => ("type.conversion.go_explicit", "type.conversion.go_explicit"),
        _ => ("type.assign.exact", "type.assign.exact"),
    };
    let under = env.underlying(target);
    match under {
        GoType::Bool => match val {
            ConstValue::Bool(_) => Ok(()),
            _ => Err(type_mismatch(
                file,
                span.clone(),
                code,
                target,
                &val.default_go_type(),
                env,
                constraint_id,
                explain_id,
            )),
        },
        t if t.is_integer() => {
            if matches!(val, ConstValue::Bool(_)) {
                return Err(type_mismatch(
                    file,
                    span.clone(),
                    code,
                    target,
                    &GoType::Bool,
                    env,
                    constraint_id,
                    explain_id,
                ));
            }
            let (width, signed) = t.int_info().unwrap();
            let Some(big) = val.as_exact_bigint() else {
                return Err(const_overflow(file, span.clone(), target, env));
            };
            if big.to_bits_checked(width.bits(), signed).is_none() {
                return Err(const_overflow(file, span.clone(), target, env));
            }
            Ok(())
        }
        GoType::Float32 => {
            if matches!(val, ConstValue::Bool(_)) {
                return Err(type_mismatch(
                    file,
                    span.clone(),
                    code,
                    target,
                    &GoType::Bool,
                    env,
                    constraint_id,
                    explain_id,
                ));
            }
            let Some(f) = val.as_exact_float() else {
                return Err(const_overflow(file, span.clone(), target, env));
            };
            f.to_f32_bits()
                .map(|_| ())
                .map_err(|_| const_overflow(file, span.clone(), target, env))
        }
        GoType::Float64 => {
            if matches!(val, ConstValue::Bool(_)) {
                return Err(type_mismatch(
                    file,
                    span.clone(),
                    code,
                    target,
                    &GoType::Bool,
                    env,
                    constraint_id,
                    explain_id,
                ));
            }
            let Some(f) = val.as_exact_float() else {
                return Err(const_overflow(file, span.clone(), target, env));
            };
            f.to_f64_bits()
                .map(|_| ())
                .map_err(|_| const_overflow(file, span.clone(), target, env))
        }
        GoType::Complex64 => {
            let Some((re, im)) = val.as_exact_complex() else {
                return Err(type_mismatch(
                    file,
                    span.clone(),
                    code,
                    target,
                    &val.default_go_type(),
                    env,
                    constraint_id,
                    explain_id,
                ));
            };
            re.to_f32_bits()
                .and_then(|_| im.to_f32_bits())
                .map(|_| ())
                .map_err(|_| const_overflow(file, span.clone(), target, env))
        }
        GoType::Complex128 => {
            let Some((re, im)) = val.as_exact_complex() else {
                return Err(type_mismatch(
                    file,
                    span.clone(),
                    code,
                    target,
                    &val.default_go_type(),
                    env,
                    constraint_id,
                    explain_id,
                ));
            };
            re.to_f64_bits()
                .and_then(|_| im.to_f64_bits())
                .map(|_| ())
                .map_err(|_| const_overflow(file, span.clone(), target, env))
        }
        GoType::String => match val {
            ConstValue::Str(_) => Ok(()),
            _ => Err(type_mismatch(
                file,
                span.clone(),
                code,
                target,
                &val.default_go_type(),
                env,
                constraint_id,
                explain_id,
            )),
        },
        GoType::Pointer(_)
        | GoType::Slice(_)
        | GoType::Map(_, _)
        | GoType::Func { .. }
        | GoType::Interface(_)
        | GoType::Chan(_, _) => match val {
            ConstValue::Nil => Ok(()),
            _ => Err(type_mismatch(
                file,
                span.clone(),
                code,
                target,
                &val.default_go_type(),
                env,
                constraint_id,
                explain_id,
            )),
        },
        _ => Err(type_mismatch(
            file,
            span.clone(),
            code,
            target,
            &val.default_go_type(),
            env,
            constraint_id,
            explain_id,
        )),
    }
}

pub(super) fn fold_unary(
    op: UnaryOp,
    val: &ConstValue,
    file: &str,
    span: &Range<usize>,
) -> Go1Result<ConstValue> {
    match (op, val) {
        (UnaryOp::Plus, ConstValue::Int(v)) => Ok(ConstValue::Int(v.clone())),
        (UnaryOp::Plus, ConstValue::Rune(v)) => Ok(ConstValue::Rune(v.clone())),
        (UnaryOp::Plus, ConstValue::Float(v)) => Ok(ConstValue::Float(v.clone())),
        (UnaryOp::Plus, ConstValue::Complex(r, i)) => Ok(ConstValue::Complex(r.clone(), i.clone())),
        (UnaryOp::Neg, ConstValue::Int(v)) => Ok(ConstValue::Int(v.negated())),
        (UnaryOp::Neg, ConstValue::Rune(v)) => Ok(ConstValue::Rune(v.negated())),
        (UnaryOp::Neg, ConstValue::Float(v)) => Ok(ConstValue::Float(v.negated())),
        (UnaryOp::Neg, ConstValue::Complex(r, i)) => {
            Ok(ConstValue::Complex(r.negated(), i.negated()))
        }
        (UnaryOp::Not, ConstValue::Bool(b)) => Ok(ConstValue::Bool(!b)),
        (UnaryOp::BitNot, ConstValue::Int(v)) => Ok(ConstValue::Int(BigInt::from_i64(-1).sub(v))),
        (UnaryOp::BitNot, ConstValue::Rune(v)) => Ok(ConstValue::Rune(BigInt::from_i64(-1).sub(v))),
        _ => Err(go1_error(
            file,
            span.clone(),
            "E-TYPE-OPERATOR",
            "type_check",
            "invalid unary operator on constant",
        )),
    }
}
