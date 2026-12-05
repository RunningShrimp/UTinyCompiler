use super::*;

pub(crate) fn parse_type_specifier_with_quals(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<(C11Type, Qualifiers)> {
    let mut quals = Qualifiers::default();
    loop {
        let _ = parse_c23_attributes(tokens, index, file, source_len)?;
        if let Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) = tokens.get(*index)
        {
            match k.as_str() {
                "const" => {
                    quals.is_const = true;
                    *index += 1;
                }
                "constexpr" => {
                    quals.is_const = true;
                    *index += 1;
                }
                "volatile" => {
                    quals.is_volatile = true;
                    *index += 1;
                }
                "restrict" => {
                    quals.is_restrict = true;
                    *index += 1;
                }
                "_Atomic" => {
                    quals.is_atomic = true;
                    *index += 1;
                }
                "static" | "register" | "auto" | "_Thread_local" | "thread_local" => {
                    *index += 1;
                }
                "_Alignas" | "alignas" => {
                    *index += 1;
                    expect_slice_sym(tokens, index, "(", file, source_len)?;
                    // Accept either constant integer expression or type name
                    let save = *index;
                    if parse_const_i128(tokens, index, file, source_len, env).is_err() {
                        *index = save;
                        let (base, q) =
                            parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
                        let _ = parse_pointer_stars(base, q, tokens, index, file, env)?;
                    }
                    expect_slice_sym(tokens, index, ")", file, source_len)?;
                }
                _ => break,
            }
        } else {
            break;
        }
    }

    if let Some(Token {
        kind: TokenKind::Keyword(k),
        ..
    }) = tokens.get(*index)
    {
        if k == "struct" {
            let t = parse_struct_specifier(tokens, index, file, source_len, env)?;
            consume_trailing_quals(tokens, index, &mut quals);
            return Ok((t, quals));
        }
        if k == "union" {
            let t = parse_union_specifier(tokens, index, file, source_len, env)?;
            consume_trailing_quals(tokens, index, &mut quals);
            return Ok((t, quals));
        }
        if k == "enum" {
            let t = parse_enum_specifier(tokens, index, file, source_len, env)?;
            consume_trailing_quals(tokens, index, &mut quals);
            return Ok((t, quals));
        }
        if k == "typeof" || k == "typeof_unqual" {
            let strip_quals = k == "typeof_unqual";
            *index += 1;
            expect_slice_sym(tokens, index, "(", file, source_len)?;
            let (ty, inner_quals) = if matches!(
                tokens.get(*index),
                Some(Token { kind: TokenKind::Keyword(kw), .. }) if kw == "nullptr"
            ) {
                *index += 1;
                (C11Type::Nullptr, Qualifiers::default())
            } else {
                let save = *index;
                match parse_type_specifier_with_quals(tokens, index, file, source_len, env) {
                    Ok((base, q)) => {
                        let (t, pq) = parse_pointer_stars(base, q, tokens, index, file, env)?;
                        let t = parse_array_suffixes(t, tokens, index, file, source_len, env)?;
                        (t, pq)
                    }
                    Err(_) => {
                        *index = save;
                        match tokens.get(*index) {
                            Some(Token {
                                kind: TokenKind::IntLit(lit),
                                span,
                            }) => {
                                let (t, _) = parse_c11_int_literal(lit, file, span.clone())?;
                                *index += 1;
                                (t, Qualifiers::default())
                            }
                            Some(Token {
                                kind: TokenKind::Ident(name),
                                ..
                            }) => {
                                let t = env
                                    .constexpr_vals
                                    .get(name)
                                    .or_else(|| env.enum_consts.get(name))
                                    .map(|(t, _)| t.clone())
                                    .unwrap_or(C11Type::Int);
                                *index += 1;
                                (t, Qualifiers::default())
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
                                    "expected type or expression inside typeof(...)",
                                ));
                            }
                        }
                    }
                }
            };
            expect_slice_sym(tokens, index, ")", file, source_len)?;
            let mut out_q = if strip_quals {
                Qualifiers::default()
            } else {
                inner_quals
            };
            out_q.is_const |= quals.is_const;
            out_q.is_volatile |= quals.is_volatile;
            consume_trailing_quals(tokens, index, &mut out_q);
            return Ok((ty, out_q));
        }
    }

    if let Some(Token {
        kind: TokenKind::Ident(name),
        ..
    }) = tokens.get(*index)
    {
        if let Some(resolved) = env.typedefs.get(name).cloned() {
            *index += 1;
            consume_trailing_quals(tokens, index, &mut quals);
            return Ok((resolved, quals));
        }
    }

    let start_span = tokens
        .get(*index)
        .map(|t| t.span.clone())
        .unwrap_or(source_len..source_len);
    let mut saw_void = false;
    let mut saw_bool = false;
    let mut saw_char = false;
    let mut saw_short = false;
    let mut saw_int = false;
    let mut long_count = 0_u8;
    let mut saw_signed = false;
    let mut saw_unsigned = false;
    let mut saw_float = false;
    let mut saw_double = false;
    let mut saw_complex = false;
    let mut bitint_bits: Option<(u8, Range<usize>)> = None;
    let mut any = false;

    while let Some(Token {
        kind: TokenKind::Keyword(k),
        span,
    }) = tokens.get(*index)
    {
        let span = span.clone();
        match k.as_str() {
            "const" | "constexpr" => quals.is_const = true,
            "volatile" => quals.is_volatile = true,
            "restrict" => quals.is_restrict = true,
            "_Atomic" => quals.is_atomic = true,
            "void" => saw_void = true,
            "_Bool" | "bool" => saw_bool = true,
            "char" => saw_char = true,
            "short" => saw_short = true,
            "int" => saw_int = true,
            "long" => {
                long_count += 1;
                if long_count > 2 {
                    return Err(c11_error(
                        file,
                        span,
                        "E-C11-SYNTAX",
                        "parse",
                        "too many 'long' type specifiers",
                    ));
                }
            }
            "signed" => saw_signed = true,
            "unsigned" => saw_unsigned = true,
            "float" => saw_float = true,
            "double" => saw_double = true,
            "_Complex" => saw_complex = true,
            "_BitInt" => {
                *index += 1;
                expect_slice_sym(tokens, index, "(", file, source_len)?;
                let w = parse_const_i128(tokens, index, file, source_len, env)?;
                expect_slice_sym(tokens, index, ")", file, source_len)?;
                if !(1..=64).contains(&w) {
                    return Err(c11_error(
                        file,
                        span,
                        "E-C23-BITINT",
                        "type_check",
                        format!("_BitInt width {w} is out of supported range 1..=64"),
                    ));
                }
                bitint_bits = Some((w as u8, span));
                any = true;
                continue;
            }
            _ => break,
        }
        any = true;
        *index += 1;
    }

    if let Some((bits, bspan)) = bitint_bits {
        let signed = !saw_unsigned;
        if signed && bits < 2 {
            return Err(c11_error(
                file,
                bspan,
                "E-C23-BITINT",
                "type_check",
                "signed _BitInt(N) requires N >= 2",
            ));
        }
        if saw_signed && saw_unsigned {
            return Err(c11_error(
                file,
                bspan,
                "E-C11-TYPE",
                "type_check",
                "cannot combine 'signed' and 'unsigned'",
            ));
        }
        return Ok((C11Type::BitInt { bits, signed }, quals));
    }

    if !any {
        return Err(c11_error(
            file,
            start_span,
            "E-C11-SYNTAX",
            "parse",
            "expected C11 type specifier",
        ));
    }
    let end = tokens
        .get(index.saturating_sub(1))
        .map(|t| t.span.end)
        .unwrap_or(start_span.end);
    let full_span = start_span.start..end;

    if saw_signed && saw_unsigned {
        return Err(c11_error(
            file,
            full_span,
            "E-C11-TYPE",
            "type_check",
            "cannot combine 'signed' and 'unsigned'",
        ));
    }
    let ty = if saw_void {
        if saw_bool
            || saw_char
            || saw_short
            || saw_int
            || long_count > 0
            || saw_signed
            || saw_unsigned
            || saw_float
            || saw_double
            || saw_complex
        {
            return Err(c11_error(
                file,
                full_span,
                "E-C11-TYPE",
                "type_check",
                "invalid combination with 'void'",
            ));
        }
        C11Type::Void
    } else if saw_bool {
        if saw_char
            || saw_short
            || saw_int
            || long_count > 0
            || saw_signed
            || saw_unsigned
            || saw_float
            || saw_double
            || saw_complex
        {
            return Err(c11_error(
                file,
                full_span,
                "E-C11-TYPE",
                "type_check",
                "invalid combination with '_Bool'",
            ));
        }
        C11Type::Bool
    } else if saw_float {
        if saw_char
            || saw_short
            || saw_int
            || long_count > 0
            || saw_signed
            || saw_unsigned
            || saw_double
        {
            return Err(c11_error(
                file,
                full_span,
                "E-C11-TYPE",
                "type_check",
                "invalid combination with 'float'",
            ));
        }
        if saw_complex {
            C11Type::FloatComplex
        } else {
            C11Type::Float
        }
    } else if saw_double {
        if saw_char || saw_short || saw_int || long_count > 1 || saw_signed || saw_unsigned {
            return Err(c11_error(
                file,
                full_span,
                "E-C11-TYPE",
                "type_check",
                "invalid combination with 'double'",
            ));
        }
        match (long_count, saw_complex) {
            (0, false) => C11Type::Double,
            (0, true) => C11Type::DoubleComplex,
            (1, false) => C11Type::LongDouble,
            (1, true) => C11Type::LongDoubleComplex,
            _ => unreachable!(),
        }
    } else if saw_complex {
        return Err(c11_error(
            file,
            full_span,
            "E-C11-TYPE",
            "type_check",
            "'_Complex' must combine with float, double or long double",
        ));
    } else if saw_char {
        if saw_short || saw_int || long_count > 0 {
            return Err(c11_error(
                file,
                full_span,
                "E-C11-TYPE",
                "type_check",
                "invalid combination with 'char'",
            ));
        }
        if saw_unsigned {
            C11Type::UChar
        } else if saw_signed {
            C11Type::SChar
        } else {
            C11Type::Char
        }
    } else if saw_short {
        if long_count > 0 {
            return Err(c11_error(
                file,
                full_span,
                "E-C11-TYPE",
                "type_check",
                "cannot combine 'short' and 'long'",
            ));
        }
        if saw_unsigned {
            C11Type::UShort
        } else {
            C11Type::Short
        }
    } else if long_count == 2 {
        if saw_unsigned {
            C11Type::ULongLong
        } else {
            C11Type::LongLong
        }
    } else if long_count == 1 {
        if saw_unsigned {
            C11Type::ULong
        } else {
            C11Type::Long
        }
    } else if saw_unsigned {
        C11Type::UInt
    } else if saw_signed || saw_int {
        C11Type::Int
    } else {
        return Err(c11_error(
            file,
            full_span,
            "E-C11-SYNTAX",
            "parse",
            "incomplete type specifier",
        ));
    };
    Ok((ty, quals))
}
