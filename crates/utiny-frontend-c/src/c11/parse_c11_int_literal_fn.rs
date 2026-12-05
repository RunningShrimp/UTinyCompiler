use super::*;

pub(crate) fn parse_c11_int_literal(
    text: &str,
    file: &str,
    span: Range<usize>,
) -> C11Result<(C11Type, u64)> {
    let cleaned_owned: String;
    let text = if text.contains('\'') {
        cleaned_owned = text.replace('\'', "");
        cleaned_owned.as_str()
    } else {
        text
    };
    // Check C23 _BitInt suffixes: wb / WB / uwb / UWB / wbu / WBU
    let lower_suffix = text.to_ascii_lowercase();
    let (is_bitint, bitint_unsigned, body_without_suffix) =
        if lower_suffix.ends_with("uwb") || lower_suffix.ends_with("wbu") {
            (true, true, &text[..text.len() - 3])
        } else if lower_suffix.ends_with("wb") {
            (true, false, &text[..text.len() - 2])
        } else {
            (false, false, text)
        };
    if is_bitint {
        let (radix, digits) = if let Some(h) = body_without_suffix
            .strip_prefix("0x")
            .or_else(|| body_without_suffix.strip_prefix("0X"))
        {
            (16, h)
        } else if let Some(b) = body_without_suffix
            .strip_prefix("0b")
            .or_else(|| body_without_suffix.strip_prefix("0B"))
        {
            (2, b)
        } else if body_without_suffix.len() > 1 && body_without_suffix.starts_with('0') {
            (8, &body_without_suffix[1..])
        } else {
            (10, body_without_suffix)
        };
        let big = BigInt::from_radix(digits, radix).ok_or_else(|| {
            c11_error(
                file,
                span.clone(),
                "E-C11-SYNTAX",
                "parse",
                format!("invalid integer literal {text:?}"),
            )
        })?;
        let Some(bits) = big.to_bits_checked(64, !bitint_unsigned) else {
            return Err(c11_error(
                file,
                span,
                "E-TYPE-CONST-OVERFLOW",
                "type_check",
                format!("_BitInt literal {text} exceeds 64-bit BITINT_MAXWIDTH"),
            ));
        };
        let needed_mag_bits = if bits == 0 {
            1u8
        } else {
            (64 - bits.leading_zeros()) as u8
        };
        let width = if bitint_unsigned {
            needed_mag_bits.clamp(1, 64)
        } else {
            (needed_mag_bits + 1).clamp(2, 64)
        };
        return Ok((
            C11Type::BitInt {
                bits: width,
                signed: !bitint_unsigned,
            },
            bits,
        ));
    }

    let mut end = text.len();
    let mut unsigned = false;
    let mut long_count = 0_u8;
    let bytes = text.as_bytes();
    while end > 0 {
        match bytes[end - 1] {
            b'u' | b'U' if !unsigned => {
                unsigned = true;
                end -= 1;
            }
            b'l' | b'L' if long_count < 2 => {
                long_count += 1;
                end -= 1;
            }
            _ => break,
        }
    }
    let body = &text[..end];
    let (radix, digits, is_decimal) =
        if let Some(h) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
            (16, h, false)
        } else if let Some(b) = body.strip_prefix("0b").or_else(|| body.strip_prefix("0B")) {
            (2, b, false)
        } else if body.len() > 1 && body.starts_with('0') {
            (8, &body[1..], false)
        } else {
            (10, body, true)
        };
    let big = BigInt::from_radix(digits, radix).ok_or_else(|| {
        c11_error(
            file,
            span.clone(),
            "E-C11-SYNTAX",
            "parse",
            format!("invalid integer literal {text:?}"),
        )
    })?;

    let candidates: &[C11Type] = match (unsigned, long_count, is_decimal) {
        (false, 0, true) => &[C11Type::Int, C11Type::Long, C11Type::LongLong],
        (false, 0, false) => &[
            C11Type::Int,
            C11Type::UInt,
            C11Type::Long,
            C11Type::ULong,
            C11Type::LongLong,
            C11Type::ULongLong,
        ],
        (true, 0, _) => &[C11Type::UInt, C11Type::ULong, C11Type::ULongLong],
        (false, 1, true) => &[C11Type::Long, C11Type::LongLong],
        (false, 1, false) => &[
            C11Type::Long,
            C11Type::ULong,
            C11Type::LongLong,
            C11Type::ULongLong,
        ],
        (true, 1, _) => &[C11Type::ULong, C11Type::ULongLong],
        (false, 2, true) => &[C11Type::LongLong],
        (false, 2, false) => &[C11Type::LongLong, C11Type::ULongLong],
        (true, 2, _) => &[C11Type::ULongLong],
        _ => unreachable!(),
    };
    let empty_env = C11TypeEnv::new();
    for ty in candidates {
        let (width, signed) = ty.int_info(&empty_env).expect("int type");
        if let Some(bits) = big.to_bits_checked(width.bits(), signed) {
            return Ok((ty.clone(), bits));
        }
    }
    Err(c11_error(
        file,
        span,
        "E-TYPE-CONST-OVERFLOW",
        "type_check",
        format!("integer literal {text} does not fit in any C11 integer type"),
    ))
}

pub(crate) fn parse_c11_float_literal(
    text: &str,
    file: &str,
    span: Range<usize>,
) -> C11Result<(C11Type, u64, bool)> {
    let cleaned_owned: String;
    let mut s = if text.contains('\'') {
        cleaned_owned = text.replace('\'', "");
        cleaned_owned.as_str()
    } else {
        text
    };
    let mut is_imag = false;
    let mut is_float = false;
    let mut is_long_double = false;
    loop {
        if let Some(r) = s.strip_suffix(['i', 'I']) {
            if !is_imag {
                is_imag = true;
                s = r;
                continue;
            }
        }
        if let Some(r) = s.strip_suffix(['f', 'F']) {
            if !is_float && !is_long_double {
                is_float = true;
                s = r;
                continue;
            }
        }
        if let Some(r) = s.strip_suffix(['l', 'L']) {
            if !is_float && !is_long_double {
                is_long_double = true;
                s = r;
                continue;
            }
        }
        break;
    }

    let exact = if s.starts_with("0x") || s.starts_with("0X") {
        ExactFloat::parse_hex(s)
    } else {
        ExactFloat::parse_decimal(s)
    }
    .map_err(|_| {
        c11_error(
            file,
            span.clone(),
            "E-C11-SYNTAX",
            "parse",
            format!("invalid floating-point literal {text:?}"),
        )
    })?;

    if is_float {
        let bits = exact.to_f32_bits().map_err(|_| {
            c11_error(
                file,
                span,
                "E-TYPE-CONST-OVERFLOW",
                "type_check",
                format!("float literal {text} overflows binary32"),
            )
        })?;
        let ty = if is_imag {
            C11Type::FloatComplex
        } else {
            C11Type::Float
        };
        Ok((ty, u64::from(bits), is_imag))
    } else {
        let bits = exact.to_f64_bits().map_err(|_| {
            c11_error(
                file,
                span,
                "E-TYPE-CONST-OVERFLOW",
                "type_check",
                format!("double literal {text} overflows binary64"),
            )
        })?;
        let ty = match (is_long_double, is_imag) {
            (false, false) => C11Type::Double,
            (false, true) => C11Type::DoubleComplex,
            (true, false) => C11Type::LongDouble,
            (true, true) => C11Type::LongDoubleComplex,
        };
        Ok((ty, bits, is_imag))
    }
}

pub(super) fn cached_tokens(
    source: &str,
    file: &CapturedFile,
    cache: &mut dyn LexCache,
) -> C11Result<Vec<Token>> {
    if let Some(tokens) = cache
        .load(file)
        .and_then(|spans| restore_tokens(source, spans))
    {
        return Ok(tokens);
    }
    let tokens = tokenize(source, &file.logical_path)?;
    cache.store(
        file,
        tokens.iter().map(|t| (t.span.start, t.span.end)).collect(),
    );
    Ok(tokens)
}
