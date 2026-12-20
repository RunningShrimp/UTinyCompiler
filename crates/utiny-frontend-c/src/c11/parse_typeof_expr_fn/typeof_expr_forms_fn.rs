//! `typeof(expr)` operand forms beyond the plain unary/binary walk:
//! function-call postfix, GNU ternary/assignment forms and `_Generic`
//! synthesis, split out of `parse_typeof_expr_fn.rs` to stay within the
//! 300-line file budget (W5-C).

use super::*;

/// Function-call postfix of a `typeof(...)` operand (unevaluated): the
/// callee must be a function type (this model carries it as `FuncPtr`);
/// the arguments are parsed and their types discarded, and the result is
/// the declared return type (k28: `typeof(g())`).
pub(super) fn typeof_expr_call(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    ty: C11Type,
    depth: usize,
) -> C11Result<C11Type> {
    // Function call postfix (unevaluated): the callee must be a
    // function type (this model carries it as `FuncPtr`); the
    // arguments are parsed and their types discarded, and the
    // result is the declared return type (k28: typeof(g())).
    let C11Type::FuncPtr { return_type, .. } = &ty else {
        return Err(c11_error(
            file,
            span_at(tokens, *index, source_len),
            "E-C11-SYNTAX",
            "parse",
            "called object is not a function or function pointer in typeof(...)",
        ));
    };
    *index += 1;
    let ret = (**return_type).clone();
    loop {
        if sym_at(tokens, *index) == Some(")") {
            *index += 1;
            break;
        }
        if tokens.get(*index).is_none() {
            return Err(c11_error(
                file,
                span_at(tokens, *index, source_len),
                "E-C11-SYNTAX",
                "parse",
                "unterminated typeof(...) call argument list",
            ));
        }
        let _ = typeof_expr_typed(tokens, index, file, source_len, env, depth + 1)?;
        match sym_at(tokens, *index) {
            Some(",") => *index += 1,
            Some(")") => {
                *index += 1;
                break;
            }
            _ => {
                return Err(c11_error(
                    file,
                    span_at(tokens, *index, source_len),
                    "E-C11-SYNTAX",
                    "parse",
                    "expected ',' or ')' in typeof(...) call arguments",
                ));
            }
        }
    }
    Ok(ret)
}

/// GNU assignment-expression forms of the operand: a ternary keeps the
/// then-branch type (both branches are parsed unevaluated, the else
/// branch discarded); an assignment keeps the left operand's type. The
/// GNU omitted-middle `a ?: b` has the type of the equivalent `a ? a : b`
/// (usual arithmetic conversion of the two arms; clang probe p2
/// 2026-12-18: `typeof(long ?: int)` is long).
pub(super) fn typeof_expr_forms(
    combined: SynthTy,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<SynthTy> {
    let mut combined = combined;
    if sym_at(tokens, *index) == Some("?") {
        *index += 1;
        if sym_at(tokens, *index) == Some(":") {
            // GNU omitted-middle `a ?: b` inside typeof(...): the type is
            // the usual arithmetic conversion of `a` and `b` (equivalent
            // to `a ? a : b`). The ISO `c ? t : f` spelling is handled in
            // the else arm below, unchanged.
            *index += 1;
            let right = typeof_expr_typed(tokens, index, file, source_len, env, depth + 1)?;
            if combined.ty.is_arithmetic() && right.ty.is_arithmetic() {
                combined = SynthTy::object(C11Type::usual_arith_conv(&combined.ty, &right.ty, env));
            }
        } else {
            let then_ty = typeof_expr_typed(tokens, index, file, source_len, env, depth + 1)?;
            expect_slice_sym(tokens, index, ":", file, source_len)?;
            let _ = typeof_expr_typed(tokens, index, file, source_len, env, depth + 1)?;
            combined = then_ty;
        }
    }
    if assignment_sym(tokens, *index).is_some() {
        *index += 1;
        let _ = typeof_expr_typed(tokens, index, file, source_len, env, depth + 1)?;
    }
    Ok(combined)
}

/// `_Generic(ctrl, type: expr, ..., default: expr)` in `typeof(...)`: synthesize the
/// type of the arm whose type name is compatible with the controlling
/// expression, else the default arm (C11 6.5.1.1).
pub(super) fn typeof_expr_generic(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<SynthTy> {
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let ctrl = typeof_expr_typed(tokens, index, file, source_len, env, depth + 1)?;
    let mut matched: Option<SynthTy> = None;
    let mut default_ty: Option<SynthTy> = None;
    while sym_at(tokens, *index) == Some(",") {
        *index += 1;
        if matches!(
            tokens.get(*index),
            Some(Token {
                kind: TokenKind::Keyword(k),
                ..
            }) if k == "default"
        ) {
            *index += 1;
            expect_slice_sym(tokens, index, ":", file, source_len)?;
            default_ty = Some(typeof_expr_unary(
                tokens,
                index,
                file,
                source_len,
                env,
                depth + 1,
            )?);
        } else {
            let (ty, quals) =
                parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
            let (ty, _) = parse_pointer_stars(ty, quals, tokens, index, file, env)?;
            expect_slice_sym(tokens, index, ":", file, source_len)?;
            let arm_ty = typeof_expr_unary(tokens, index, file, source_len, env, depth + 1)?;
            if matched.is_none() && c11_types_compatible(&ctrl.ty, &ty, env) {
                matched = Some(arm_ty);
            }
        }
    }
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(matched
        .or(default_ty)
        .unwrap_or_else(|| SynthTy::object(ctrl.ty)))
}

/// `__alignof__(type-or-expr)` as a `typeof(...)` call argument: the result
/// is `size_t` (`unsigned long`) on LP64; the operand is skipped without
/// evaluation.
pub(super) fn typeof_alignof_operand(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<SynthTy> {
    *index += 1;
    if sym_at(tokens, *index) == Some("(") {
        *index += 1;
        let save = *index;
        let parsed_type = if is_type_specifier_start(tokens.get(*index), env) {
            parse_type_specifier_with_quals(tokens, index, file, source_len, env)
                .ok()
                .and_then(|(base, quals)| {
                    parse_pointer_stars(base, quals, tokens, index, file, env).ok()
                })
        } else {
            None
        };
        if parsed_type.is_none() {
            *index = save;
            let _ = typeof_expr_typed(tokens, index, file, source_len, env, depth + 1)?;
        }
        expect_slice_sym(tokens, index, ")", file, source_len)?;
    } else {
        let _ = typeof_expr_unary(tokens, index, file, source_len, env, depth + 1)?;
    }
    Ok(SynthTy::object(C11Type::ULong))
}
