use super::*;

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
        let (base, quals) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        let (ty, _) = parse_pointer_stars(base, quals, tokens, index, file, env)?;
        let ty = parse_array_suffixes(ty, tokens, index, file, source_len, env)?;
        expect_slice_sym(tokens, index, ")", file, source_len)?;
        let (sz, _) = env.size_and_align(&ty).ok_or_else(|| {
            c11_error(
                file,
                sp,
                "E-TYPE-INCOMPLETE",
                "type_check",
                "cannot apply sizeof to incomplete type",
            )
        })?;
        return Ok(i128::from(sz));
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Keyword(k), .. }) if matches!(k.as_str(), "_Alignof" | "alignof"))
    {
        let sp = tokens[*index].span.clone();
        *index += 1;
        expect_slice_sym(tokens, index, "(", file, source_len)?;
        let (base, quals) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        let (ty, _) = parse_pointer_stars(base, quals, tokens, index, file, env)?;
        let ty = parse_array_suffixes(ty, tokens, index, file, source_len, env)?;
        expect_slice_sym(tokens, index, ")", file, source_len)?;
        let (_, al) = env.size_and_align(&ty).ok_or_else(|| {
            c11_error(
                file,
                sp,
                "E-TYPE-INCOMPLETE",
                "type_check",
                "cannot apply alignof to incomplete type",
            )
        })?;
        return Ok(i128::from(al));
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Keyword(k), .. }) if k == "true")
    {
        *index += 1;
        return Ok(1);
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Keyword(k), .. }) if k == "false")
    {
        *index += 1;
        return Ok(0);
    }
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "(") {
        *index += 1;
        let v = parse_const_i128(tokens, index, file, source_len, env)?;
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
