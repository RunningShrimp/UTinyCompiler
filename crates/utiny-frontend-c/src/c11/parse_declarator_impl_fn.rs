use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn parse_declarator_impl(
    base_ty: C11Type,
    base_quals: Qualifiers,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    decay_unsized_array: bool,
) -> C11Result<(String, C11Type, Qualifiers, Range<usize>)> {
    let (ty_after_stars, final_quals) =
        parse_pointer_stars(base_ty, base_quals, tokens, index, file, env)?;

    // Check function pointer declarator: `(*[const] name[[N]...])(param_types)`
    // and ISO C11 §6.7.6.3p8 function-parameter decay: `(name)(param_types)`
    let is_paren_fp = matches!(
        (tokens.get(*index), tokens.get(*index + 1)),
        (
            Some(Token { kind: TokenKind::Symbol(a), .. }),
            Some(Token { kind: TokenKind::Symbol(b), .. })
        ) if a == "(" && b == "*"
    );
    let is_param_fn_decay = !is_paren_fp
        && decay_unsized_array
        && matches!(
            (
                tokens.get(*index),
                tokens.get(*index + 1),
                tokens.get(*index + 2),
                tokens.get(*index + 3)
            ),
            (
                Some(Token { kind: TokenKind::Symbol(a), .. }),
                Some(Token { kind: TokenKind::Ident(_), .. }),
                Some(Token { kind: TokenKind::Symbol(b), .. }),
                Some(Token { kind: TokenKind::Symbol(c), .. })
            ) if a == "(" && b == ")" && c == "("
        );
    if is_paren_fp || is_param_fn_decay {
        *index += if is_paren_fp { 2 } else { 1 }; // consume `(` `*` or `(`
        let mut fp_quals = final_quals;
        while let Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) = tokens.get(*index)
        {
            match k.as_str() {
                "const" => fp_quals.is_const = true,
                "volatile" => fp_quals.is_volatile = true,
                "restrict" => fp_quals.is_restrict = true,
                _ => break,
            }
            *index += 1;
        }
        let (name, span) = match tokens.get(*index) {
            Some(Token {
                kind: TokenKind::Ident(n),
                span,
            }) => {
                *index += 1;
                (n.clone(), span.clone())
            }
            _ => {
                return Err(c11_error(
                    file,
                    tokens
                        .get(*index)
                        .map(|t| t.span.clone())
                        .unwrap_or(source_len..source_len),
                    "E-C11-SYNTAX",
                    "parse",
                    "expected function pointer identifier",
                ));
            }
        };
        let mut array_dims: Vec<u64> = Vec::new();
        while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "[")
        {
            *index += 1;
            let len = parse_const_u64(tokens, index, file, source_len, env)?;
            expect_slice_sym(tokens, index, "]", file, source_len)?;
            array_dims.push(len);
        }
        expect_slice_sym(tokens, index, ")", file, source_len)?;
        expect_slice_sym(tokens, index, "(", file, source_len)?;
        let mut params = Vec::new();
        if matches!(
            (tokens.get(*index), tokens.get(*index + 1)),
            (
                Some(Token { kind: TokenKind::Keyword(k), .. }),
                Some(Token { kind: TokenKind::Symbol(s), .. })
            ) if k == "void" && s == ")"
        ) {
            *index += 2;
        } else if !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ")")
        {
            loop {
                let (pt, pq) =
                    parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
                let (pt, _) = parse_pointer_stars(pt, pq, tokens, index, file, env)?;
                // Optional parameter name
                if matches!(
                    tokens.get(*index),
                    Some(Token {
                        kind: TokenKind::Ident(_),
                        ..
                    })
                ) {
                    *index += 1;
                }
                // Optional unsized array parameter decay `T name[]` -> `T *`
                let pt = if matches!(
                    (tokens.get(*index), tokens.get(*index + 1)),
                    (
                        Some(Token { kind: TokenKind::Symbol(a), .. }),
                        Some(Token { kind: TokenKind::Symbol(b), .. })
                    ) if a == "[" && b == "]"
                ) {
                    *index += 2;
                    let ptr = C11Type::Pointer {
                        target: Box::new(pt),
                        quals: pq,
                    };
                    env.intern_ir(&ptr);
                    ptr
                } else {
                    pt
                };
                params.push(pt);
                if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ")")
                {
                    *index += 1;
                    break;
                }
                expect_slice_sym(tokens, index, ",", file, source_len)?;
            }
        } else {
            *index += 1;
        }
        let mut fptr = C11Type::FuncPtr {
            params,
            return_type: Box::new(ty_after_stars),
        };
        for &dim in array_dims.iter().rev() {
            fptr = C11Type::Array(Box::new(fptr), dim);
        }
        env.intern_ir(&fptr);
        return Ok((name, fptr, fp_quals, span));
    }

    let (name, span) = match tokens.get(*index) {
        Some(Token {
            kind: TokenKind::Ident(n),
            span,
        }) => {
            *index += 1;
            (n.clone(), span.clone())
        }
        Some(Token {
            kind: TokenKind::Symbol(s),
            span,
        }) if decay_unsized_array && matches!(s.as_str(), "," | ")" | "[") => {
            (String::new(), span.clone())
        }
        _ => {
            return Err(c11_error(
                file,
                tokens
                    .get(*index)
                    .map(|t| t.span.clone())
                    .unwrap_or(source_len..source_len),
                "E-C11-SYNTAX",
                "parse",
                "expected declarator identifier",
            ));
        }
    };
    let final_ty = if decay_unsized_array
        && matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "[")
        && matches!(tokens.get(*index + 1), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "]")
    {
        *index += 2;
        let elem_ty = parse_array_suffixes(ty_after_stars, tokens, index, file, source_len, env)?;
        let ptr_ty = C11Type::Pointer {
            target: Box::new(elem_ty),
            quals: final_quals,
        };
        env.intern_ir(&ptr_ty);
        ptr_ty
    } else {
        parse_array_suffixes(ty_after_stars, tokens, index, file, source_len, env)?
    };
    if final_quals.is_atomic && matches!(final_ty, C11Type::Array(..)) {
        return Err(c11_error(
            file,
            span,
            "E-TYPE-ATOMIC-INVALID",
            "type_check",
            "'_Atomic' qualifier cannot be applied to an array type",
        ));
    }
    Ok((name, final_ty, final_quals, span))
}

pub(crate) fn parse_array_suffixes(
    base: C11Type,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<C11Type> {
    let mut dims = Vec::new();
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "[") {
        let open_span = tokens[*index].span.clone();
        *index += 1;
        let len = parse_const_u64(tokens, index, file, source_len, env)?;
        if !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "]")
        {
            return Err(c11_error(
                file,
                open_span,
                "E-C11-SYNTAX",
                "parse",
                "expected ']' after array length",
            ));
        }
        *index += 1;
        dims.push((len, open_span));
    }
    let mut ty = base;
    for (len, span) in dims.into_iter().rev() {
        if matches!(ty, C11Type::Struct(id) if env.structs[id].has_flex_array) {
            return Err(c11_error(
                file,
                span,
                "E-TYPE-FLEX-ARRAY",
                "type_check",
                "cannot form an array of structs containing a flexible array member",
            ));
        }
        if len == 0 {
            return Err(c11_error(
                file,
                span,
                "E-TYPE-ARRAY-LENGTH",
                "type_check",
                "C11 fixed array length must be positive",
            ));
        }
        ty = C11Type::Array(Box::new(ty), len);
        let Some((sz, _)) = env.size_and_align(&ty) else {
            return Err(c11_error(
                file,
                span,
                "E-TYPE-INCOMPLETE",
                "type_check",
                "array element must be a complete type",
            ));
        };
        if sz > MAX_BY_VALUE_AGGREGATE_BYTES {
            return Err(c11_error(
                file,
                span,
                "E-IR-AGGREGATE-SIZE",
                "type_check",
                "fixed array exceeds 64 KiB by-value aggregate limit",
            ));
        }
        env.intern_ir(&ty);
    }
    Ok(ty)
}
