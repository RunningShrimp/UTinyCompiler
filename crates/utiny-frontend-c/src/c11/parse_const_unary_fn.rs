use super::*;

mod parse_offsetof_fn;
mod parse_types_compatible_fn;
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
) -> C11Result<i128> {
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "-") {
        *index += 1;
        return Ok(-parse_const_unary(tokens, index, file, source_len, env)?);
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "+") {
        *index += 1;
        return parse_const_unary(tokens, index, file, source_len, env);
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "~") {
        *index += 1;
        return Ok(!parse_const_unary(tokens, index, file, source_len, env)?);
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "!") {
        *index += 1;
        return Ok(i128::from(
            parse_const_unary(tokens, index, file, source_len, env)? == 0,
        ));
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Keyword(k), .. }) if k == "sizeof")
    {
        let sp = tokens[*index].span.clone();
        *index += 1;
        expect_slice_sym(tokens, index, "(", file, source_len)?;
        if !is_type_specifier_start(tokens.get(*index), env) {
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
        return Ok(i128::from(sz));
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Keyword(k), .. }) if matches!(k.as_str(), "_Alignof" | "alignof"))
    {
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
        return Ok(i128::from(al));
    }
    if let Some(Token {
        kind: TokenKind::Ident(n),
        ..
    }) = tokens.get(*index)
    {
        if n == "__builtin_types_compatible_p" {
            return parse_builtin_types_compatible_p(tokens, index, file, source_len, env);
        }
        if n == "__builtin_offsetof" {
            return parse_builtin_offsetof(tokens, index, file, source_len, env);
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
        return Ok(i128::from(truthy));
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "(") {
        let paren_open = *index;
        *index += 1;
        // ISO C11 §6.6: a constant expression may be a cast-expression
        // `(TYPE) operand`: try parenthesized form, else re-read as a cast.
        match parse_const_i128(tokens, index, file, source_len, env) {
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
                let (_cast_ty, _cast_quals) =
                    parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
                let _ = parse_pointer_stars(_cast_ty, _cast_quals, tokens, index, file, env)?;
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
                // The cast itself is value-preserving at constant-evaluation
                // time; narrowing applies to the operand's stored width only.
                return parse_const_unary(tokens, index, file, source_len, env);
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
            Ok(if signed {
                i128::from(utiny_core::numerics::sign_extend(bits, w.bits()))
            } else {
                i128::from(bits)
            })
        }
        TokenKind::CharLit(c) => {
            *index += 1;
            Ok(i128::from(*c))
        }
        TokenKind::Ident(name) => {
            if let Some((_, v)) = env
                .enum_consts
                .get(name)
                .or_else(|| env.constexpr_vals.get(name))
            {
                let v = *v;
                *index += 1;
                return Ok(v);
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

/// Folds the constant-expression form `sizeof(IDENT)` / `alignof(IDENT)`
/// (C11 6.5.3.4) against the body parser's local-type mirror. Only the simple
/// identifier operand is supported here; `sizeof` of a general expression is
/// evaluated by the expression lowering path instead.
#[allow(clippy::too_many_arguments)]
fn parse_const_sizeof_expr_operand(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    sp: &Range<usize>,
    label: &str,
    want_align: bool,
) -> C11Result<i128> {
    let (name, span) = match tokens.get(*index) {
        Some(Token {
            kind: TokenKind::Ident(name),
            span,
        }) => (name.clone(), span.clone()),
        _ => {
            return Err(c11_error(
                file,
                sp.clone(),
                "E-C11-SYNTAX",
                "parse",
                format!("expected type name or declared identifier after {label}("),
            ));
        }
    };
    *index += 1;
    let ty = env.local_type(&name).ok_or_else(|| {
        c11_error(
            file,
            span,
            "E-C11-DECLARATION",
            "type_check",
            format!("unknown identifier {name} in {label}"),
        )
    })?;
    let (sz, al) = env.size_and_align(&ty).ok_or_else(|| {
        c11_error(
            file,
            sp.clone(),
            "E-TYPE-INCOMPLETE",
            "type_check",
            format!("cannot apply {label} to incomplete type"),
        )
    })?;
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(i128::from(if want_align { al } else { sz }))
}

pub(super) fn parse_const_u64(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<u64> {
    let sp = tokens
        .get(*index)
        .map(|t| t.span.clone())
        .unwrap_or(source_len..source_len);
    let v = parse_const_i128(tokens, index, file, source_len, env)?;
    if v < 0 {
        return Err(c11_error(
            file,
            sp,
            "E-TYPE-ARRAY-LENGTH",
            "type_check",
            "array length cannot be negative",
        ));
    }
    u64::try_from(v).map_err(|_| {
        c11_error(
            file,
            sp,
            "E-TYPE-ARRAY-LENGTH",
            "type_check",
            "array length exceeds supported bounds",
        )
    })
}

pub(super) fn consume_trailing_quals(tokens: &[Token], index: &mut usize, quals: &mut Qualifiers) {
    while let Some(Token {
        kind: TokenKind::Keyword(k),
        ..
    }) = tokens.get(*index)
    {
        match k.as_str() {
            "const" => quals.is_const = true,
            "volatile" => quals.is_volatile = true,
            "restrict" => quals.is_restrict = true,
            "_Atomic" => quals.is_atomic = true,
            _ => break,
        }
        *index += 1;
    }
}
