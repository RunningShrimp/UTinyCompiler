//! Binary operator result types for `typeof(expr)` synthesis: C usual
//! arithmetic conversions for mixed arithmetic operands plus the existing
//! pointer/array-decay rules.

use super::*;

pub(super) fn combine_binary(op: &str, left: C11Type, right: C11Type, env: &C11TypeEnv) -> C11Type {
    let decay = |ty: &C11Type| -> C11Type {
        match ty.strip_aligned() {
            C11Type::Array(elem, _) | C11Type::IncompleteArray(elem) | C11Type::Vla(elem) => {
                C11Type::Pointer {
                    target: elem.clone(),
                    quals: Qualifiers::default(),
                }
            }
            _ => ty.clone(),
        }
    };
    let is_ptr = |ty: &C11Type| {
        matches!(
            ty.strip_aligned(),
            C11Type::Pointer { .. }
                | C11Type::Array(..)
                | C11Type::IncompleteArray(_)
                | C11Type::Vla(_)
                | C11Type::FuncPtr { .. }
        )
    };
    match op {
        "==" | "!=" | "<" | "<=" | ">" | ">=" | "&&" | "||" => C11Type::Int,
        "-" if is_ptr(&left) && is_ptr(&right) => C11Type::Long,
        "+" if is_ptr(&left) && right.is_integer() => decay(&left),
        "+" if is_ptr(&right) && left.is_integer() => decay(&right),
        "-" if is_ptr(&left) && right.is_integer() => decay(&left),
        "<<" | ">>" if left.is_integer() && right.is_integer() => left.integer_promotion(env),
        _ if left.is_arithmetic() && right.is_arithmetic() => {
            C11Type::usual_arith_conv(&left, &right, env)
        }
        _ if left == right => left,
        _ if is_ptr(&left) => decay(&left),
        _ if is_ptr(&right) => decay(&right),
        _ => C11Type::Int,
    }
}
