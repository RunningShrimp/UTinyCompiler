use super::*;

/// Rejects `signed unsigned`, which no builtin type combination allows.
fn reject_signed_unsigned(
    file: &str,
    span: Range<usize>,
    saw_signed: bool,
    saw_unsigned: bool,
) -> C11Result<()> {
    if saw_signed && saw_unsigned {
        return Err(c11_error(
            file,
            span,
            "E-C11-TYPE",
            "type_check",
            "cannot combine 'signed' and 'unsigned'",
        ));
    }
    Ok(())
}

/// Scans the builtin type-specifier keywords and resolves them into one
/// `C11Type`, applying the qualifiers it meets to `quals`.
pub(super) fn parse_primitive_type_specifier(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    quals: &mut Qualifiers,
) -> C11Result<C11Type> {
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
    let mut saw_int128 = false;
    let mut int128_unsigned = false;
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
            // GNU 128-bit ints (`c11-native/0.5` only; the tokenizer makes
            // these keywords solely for that mode).
            "__int128" => saw_int128 = true,
            "__uint128" => {
                saw_int128 = true;
                int128_unsigned = true;
            }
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
        reject_signed_unsigned(file, bspan, saw_signed, saw_unsigned)?;
        return Ok(C11Type::BitInt { bits, signed });
    }

    if saw_int128 {
        reject_signed_unsigned(file, start_span.clone(), saw_signed, saw_unsigned)?;
        return Ok(if saw_unsigned || int128_unsigned {
            C11Type::UInt128
        } else {
            C11Type::Int128
        });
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

    reject_signed_unsigned(file, full_span.clone(), saw_signed, saw_unsigned)?;
    // Any integer/float specifier that must not combine with `void`/`_Bool`
    // (and, except for `_Complex` itself, with plain `float`).
    let scalar = saw_char
        || saw_short
        || saw_int
        || long_count > 0
        || saw_signed
        || saw_unsigned
        || saw_float
        || saw_double
        || saw_complex;
    let ty = if saw_void {
        if scalar {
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
        if scalar {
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
        if scalar && !saw_float && !saw_complex {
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
    Ok(ty)
}
