use super::*;

mod offsetof_designator_fn;
mod parse_const_builtins_fn;
mod parse_const_sizeof_deref_fn;
mod parse_const_u64_fn;
mod parse_offsetof_fn;
mod parse_types_compatible_fn;
pub(super) use offsetof_designator_fn::{OffsetofWalk, parse_offsetof_designator};
pub(crate) use parse_const_builtins_fn::choose_expr_arg_range;
pub(in crate::c11) use parse_const_builtins_fn::is_const_bitop;
pub(in crate::c11) use parse_const_builtins_fn::try_fold_const_bitop_tokens;
use parse_const_builtins_fn::try_parse_const_gnu_builtin;
use parse_const_sizeof_deref_fn::parse_const_sizeof_deref;
use parse_const_u64_fn::parse_const_sizeof_expr_operand;
pub(super) use parse_const_u64_fn::{consume_trailing_quals, parse_const_u64};
use parse_offsetof_fn::parse_builtin_offsetof;
use parse_types_compatible_fn::parse_builtin_types_compatible_p;

fn incomplete_err(file: &str, span: Range<usize>, what: &str) -> Box<Diagnostic> {
    let msg = format!("cannot apply {what} to incomplete type");
    c11_error(file, span, "E-TYPE-INCOMPLETE", "type_check", msg)
}

pub(super) fn parse_const_unary(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "-") {
        *index += 1;
        return Ok(ConstVal::neg(parse_const_unary(
            tokens, index, file, source_len, env,
        )?));
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "+") {
        *index += 1;
        return parse_const_unary(tokens, index, file, source_len, env);
    }
    // `~` must respect the operand's type: `~0U` folds to 4294967295 inside
    // `unsigned int`, not to -1 (K-14: kernel mm_types.h:2004 misfire).
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "~") {
        *index += 1;
        return Ok(ConstVal::bitnot(parse_const_unary(
            tokens, index, file, source_len, env,
        )?));
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "!") {
        *index += 1;
        return Ok(ConstVal::logical(
            parse_const_unary(tokens, index, file, source_len, env)?.bits == 0,
        ));
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Keyword(k), .. }) if k == "sizeof")
    {
        let sp = tokens[*index].span.clone();
        *index += 1;
        expect_slice_sym(tokens, index, "(", file, source_len)?;
        if !is_type_specifier_start(tokens.get(*index), env) {
            // `sizeof(*E)` (native profile): the kernel `__is_constexpr`
            // idiom needs the pointee inferred without evaluating E.
            if matches!(
                tokens.get(*index),
                Some(Token {
                    kind: TokenKind::Symbol(s),
                    ..
                }) if s == "*"
            ) && env.mode == CStandardMode::C11Native
            {
                return parse_const_sizeof_deref(tokens, index, file, source_len, env, &sp);
            }
            return parse_const_sizeof_expr_operand(
                tokens, index, file, source_len, env, &sp, "sizeof", false,
            );
        }
        let (base, quals) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        let (ty, _) = parse_pointer_stars(base, quals, tokens, index, file, env)?;
        let ty = parse_array_suffixes(ty, tokens, index, file, source_len, env)?;
        expect_slice_sym(tokens, index, ")", file, source_len)?;
        let (sz, _) = env
            .size_and_align(&ty)
            .ok_or_else(|| incomplete_err(file, sp, "sizeof"))?;
        return Ok(ConstVal::new(i128::from(sz), 64, true));
    }
    if matches!(
        tokens.get(*index),
        Some(Token { kind: TokenKind::Keyword(k), .. }) if matches!(k.as_str(), "_Alignof" | "alignof")
    ) {
        let sp = tokens[*index].span.clone();
        *index += 1;
        expect_slice_sym(tokens, index, "(", file, source_len)?;
        if !is_type_specifier_start(tokens.get(*index), env) {
            return parse_const_sizeof_expr_operand(
                tokens, index, file, source_len, env, &sp, "alignof", true,
            );
        }
        let (base, quals) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        let (ty, _) = parse_pointer_stars(base, quals, tokens, index, file, env)?;
        let ty = parse_array_suffixes(ty, tokens, index, file, source_len, env)?;
        expect_slice_sym(tokens, index, ")", file, source_len)?;
        let (_, al) = env
            .size_and_align(&ty)
            .ok_or_else(|| incomplete_err(file, sp, "alignof"))?;
        return Ok(ConstVal::new(i128::from(al), 64, true));
    }
    if let Some(Token {
        kind: TokenKind::Ident(n),
        ..
    }) = tokens.get(*index)
    {
        if n == "__builtin_types_compatible_p" {
            // bool result, int-typed (the helper still folds untyped).
            let v = parse_builtin_types_compatible_p(tokens, index, file, source_len, env)?;
            return Ok(ConstVal::new(v, 32, false));
        }
        if n == "__builtin_offsetof" {
            // offsetof yields size_t (unsigned, 64-bit).
            let v = parse_builtin_offsetof(tokens, index, file, source_len, env)?;
            return Ok(ConstVal::new(v, 64, true));
        }
        // GNU builtins (c11-native/0.5 only): dispatching keeps strict
        // profiles on the pre-existing "expected integer constant" path.
        if let Some(res) = try_parse_const_gnu_builtin(n, tokens, index, file, source_len, env) {
            return res;
        }
    }
    if matches!(
        tokens.get(*index),
        Some(Token { kind: TokenKind::Keyword(k), .. }) if matches!(k.as_str(), "true" | "false")
    ) {
        let truthy = matches!(
            tokens.get(*index),
            Some(Token { kind: TokenKind::Keyword(k), .. }) if k == "true"
        );
        *index += 1;
        return Ok(ConstVal::logical(truthy));
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "(") {
        let paren_open = *index;
        *index += 1;
        // ISO C11 §6.6: a constant expression may be a cast-expression
        // `(TYPE) operand`: try parenthesized form, else re-read as a cast.
        // The parenthesized form keeps the inner expression's type.
        match parse_const_ternary(tokens, index, file, source_len, env) {
            Ok(v) => {
                if !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ")")
                {
                    return Err(c11_error(
                        file,
                        source_len..source_len,
                        "E-C11-SYNTAX",
                        "parse",
                        "expected ')' in constant expression",
                    ));
                }
                *index += 1;
                return Ok(v);
            }
            Err(inner_err) => {
                *index = paren_open + 1;
                if !is_type_specifier_start(tokens.get(*index), env) {
                    return Err(inner_err);
                }
                let (cast_ty, cast_quals) =
                    parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
                let target = cast_ty.int_info(env);
                let _ = parse_pointer_stars(cast_ty, cast_quals, tokens, index, file, env)?;
                if !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ")")
                {
                    return Err(c11_error(
                        file,
                        source_len..source_len,
                        "E-C11-SYNTAX",
                        "parse",
                        "expected ')' after cast type in constant expression",
                    ));
                }
                *index += 1;
                // A cast reinterprets the value through the target type
                // (C11 6.3.1.3): `(u64)-1` is ULLONG_MAX. Non-integer cast
                // targets stay value-preserving.
                let operand = parse_const_unary(tokens, index, file, source_len, env)?;
                return Ok(match target {
                    Some((w, signed)) => operand.cast(u32::from(w.bits()), !signed),
                    None => operand,
                });
            }
        }
    }
    let tok = tokens.get(*index).ok_or_else(|| {
        c11_error(
            file,
            source_len..source_len,
            "E-C11-SYNTAX",
            "parse",
            "expected integer constant expression",
        )
    })?;
    match &tok.kind {
        TokenKind::IntLit(text) => {
            let (ty, bits) = parse_c11_int_literal(text, file, tok.span.clone())?;
            *index += 1;
            let (w, signed) = ty.int_info(env).unwrap();
            let width = u32::from(w.bits());
            Ok(ConstVal::new(
                if signed {
                    i128::from(utiny_core::numerics::sign_extend(bits, w.bits()))
                } else {
                    i128::from(bits)
                },
                width,
                !signed,
            ))
        }
        TokenKind::CharLit(c) => {
            *index += 1;
            Ok(ConstVal::new(i128::from(*c), 32, false))
        }
        TokenKind::Ident(name) => {
            if let Some((ty, v)) = env
                .enum_consts
                .get(name)
                .or_else(|| env.constexpr_vals.get(name))
            {
                let (ty, v) = (ty.clone(), *v);
                *index += 1;
                // Normalize a stored constant through its declared type so
                // unsigned enumerators/constexprs keep their non-negative
                // value and signed ones stay sign-extended.
                let (w, signed) = ty.int_info(env).unwrap_or((IntWidth::I64, true));
                let width = u32::from(w.bits());
                return Ok(ConstVal::new(v, width, !signed).cast(width, !signed));
            }
            Err(c11_error(
                file,
                tok.span.clone(),
                "E-TYPE-ARRAY-LENGTH",
                "type_check",
                format!("expected integer constant, found {name}"),
            ))
        }
        _ => Err(c11_error(
            file,
            tok.span.clone(),
            "E-TYPE-ARRAY-LENGTH",
            "type_check",
            "expected integer constant expression",
        )),
    }
}
