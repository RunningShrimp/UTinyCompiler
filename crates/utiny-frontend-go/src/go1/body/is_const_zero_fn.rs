use super::*;

pub(super) fn is_const_zero(val: &ConstValue) -> bool {
    match val {
        ConstValue::Int(i) | ConstValue::Rune(i) => i.is_zero(),
        ConstValue::Float(f) => f.is_zero(),
        ConstValue::Complex(r, i) => r.is_zero() && i.is_zero(),
        ConstValue::Bool(_) | ConstValue::Str(_) | ConstValue::Nil => false,
    }
}

pub(super) fn parse_go_number_literal(
    text: &str,
    file: &str,
    span: Range<usize>,
) -> Go1Result<ConstValue> {
    if let Some(imag_body) = text.strip_suffix('i') {
        let f = if imag_body.starts_with("0x") || imag_body.starts_with("0X") {
            if imag_body.contains(['p', 'P']) {
                ExactFloat::parse_hex(imag_body)
            } else {
                let clean: String = imag_body[2..].chars().filter(|&c| c != '_').collect();
                BigInt::from_radix(&clean, 16)
                    .map(|b| ExactFloat::from_bigint(&b))
                    .ok_or(utiny_core::numerics::ScalarFloatError::Malformed)
            }
        } else {
            ExactFloat::parse_decimal(imag_body)
        }
        .map_err(|_| {
            go1_error(
                file,
                span,
                "E-GO1-SYNTAX",
                "parse",
                format!("invalid imaginary literal {text}"),
            )
        })?;
        return Ok(ConstValue::Complex(ExactFloat::zero(false), f));
    }
    let is_hex = text.starts_with("0x") || text.starts_with("0X");
    let is_float = if is_hex {
        text.contains('.') || text.contains(['p', 'P'])
    } else {
        text.contains('.') || text.contains(['e', 'E'])
    };
    if is_float {
        let f = if is_hex {
            ExactFloat::parse_hex(text)
        } else {
            ExactFloat::parse_decimal(text)
        }
        .map_err(|_| {
            go1_error(
                file,
                span,
                "E-GO1-SYNTAX",
                "parse",
                format!("invalid float literal {text}"),
            )
        })?;
        return Ok(ConstValue::Float(f));
    }
    let clean: String = text.chars().filter(|&c| c != '_').collect();
    let (radix, digits) = if let Some(h) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        (16, h)
    } else if let Some(b) = clean
        .strip_prefix("0b")
        .or_else(|| clean.strip_prefix("0B"))
    {
        (2, b)
    } else if let Some(o) = clean
        .strip_prefix("0o")
        .or_else(|| clean.strip_prefix("0O"))
    {
        (8, o)
    } else if clean.len() > 1 && clean.starts_with('0') {
        (8, &clean[1..])
    } else {
        (10, clean.as_str())
    };
    let big = BigInt::from_radix(digits, radix).ok_or_else(|| {
        go1_error(
            file,
            span,
            "E-GO1-SYNTAX",
            "parse",
            format!("invalid integer literal {text}"),
        )
    })?;
    Ok(ConstValue::Int(big))
}

pub(super) fn decode_go_string(text: &str) -> Option<Vec<u8>> {
    if let Some(raw) = text.strip_prefix('`').and_then(|s| s.strip_suffix('`')) {
        return Some(raw.as_bytes().to_vec());
    }
    let inner = text.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = Vec::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buf = [0_u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next()? {
            'n' => out.push(b'\n'),
            'r' => out.push(b'\r'),
            't' => out.push(b'\t'),
            '\\' => out.push(b'\\'),
            '"' => out.push(b'"'),
            '0' => out.push(0),
            'x' => {
                let h1 = chars.next()?;
                let h2 = chars.next()?;
                let s = format!("{h1}{h2}");
                out.push(u8::from_str_radix(&s, 16).ok()?);
            }
            _ => return None,
        }
    }
    Some(out)
}

pub(super) fn decode_go_rune(text: &str) -> Option<char> {
    let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
    if let Some(esc) = inner.strip_prefix('\\') {
        match esc {
            "n" => Some('\n'),
            "r" => Some('\r'),
            "t" => Some('\t'),
            "\\" => Some('\\'),
            "'" => Some('\''),
            "0" => Some('\0'),
            _ if esc.starts_with('x') && esc.len() == 3 => u32::from_str_radix(&esc[1..], 16)
                .ok()
                .and_then(char::from_u32),
            _ if esc.starts_with('u') && esc.len() == 5 => u32::from_str_radix(&esc[1..], 16)
                .ok()
                .and_then(char::from_u32),
            _ if esc.starts_with('U') && esc.len() == 9 => u32::from_str_radix(&esc[1..], 16)
                .ok()
                .and_then(char::from_u32),
            _ => None,
        }
    } else {
        let mut chars = inner.chars();
        let c = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        Some(c)
    }
}

pub(super) fn unify_type_pattern(
    pat: &[Token<'_>],
    actual: &GoType,
    tp_names: &BTreeSet<&str>,
    out: &mut BTreeMap<String, GoType>,
) {
    if pat.len() >= 2 && pat[0].text == "..." {
        if let GoType::Slice(inner) = actual {
            unify_type_pattern(&pat[1..], inner, tp_names, out);
        } else {
            unify_type_pattern(&pat[1..], actual, tp_names, out);
        }
        return;
    }
    if pat.len() == 1 && tp_names.contains(pat[0].text) {
        out.entry(pat[0].text.to_owned())
            .or_insert_with(|| actual.clone());
        return;
    }
    if pat.len() >= 2 && pat[0].text == "*" {
        if let GoType::Pointer(inner) = actual {
            unify_type_pattern(&pat[1..], inner, tp_names, out);
        }
        return;
    }
    if pat.len() >= 3 && pat[0].text == "[" && pat[1].text == "]" {
        if let GoType::Slice(inner) = actual {
            unify_type_pattern(&pat[2..], inner, tp_names, out);
        }
        return;
    }
    if pat.len() >= 3 && pat[0].text == "chan" && pat[1].text == "<-" {
        if let GoType::Chan(inner, _) = actual {
            unify_type_pattern(&pat[2..], inner, tp_names, out);
        }
        return;
    }
    if pat.len() >= 3 && pat[0].text == "<-" && pat[1].text == "chan" {
        if let GoType::Chan(inner, _) = actual {
            unify_type_pattern(&pat[2..], inner, tp_names, out);
        }
        return;
    }
    if pat.len() >= 2 && pat[0].text == "chan" {
        if let GoType::Chan(inner, _) = actual {
            unify_type_pattern(&pat[1..], inner, tp_names, out);
        }
        return;
    }
    if pat.len() >= 4 && pat[0].text == "map" && pat[1].text == "[" {
        if let GoType::Map(key_ty, val_ty) = actual {
            let mut depth = 0usize;
            let mut close_idx = None;
            for (idx, t) in pat.iter().enumerate().skip(1) {
                if t.text == "[" {
                    depth += 1;
                } else if t.text == "]" {
                    depth -= 1;
                    if depth == 0 {
                        close_idx = Some(idx);
                        break;
                    }
                }
            }
            if let Some(cidx) = close_idx {
                unify_type_pattern(&pat[2..cidx], key_ty, tp_names, out);
                if cidx + 1 < pat.len() {
                    unify_type_pattern(&pat[cidx + 1..], val_ty, tp_names, out);
                }
            }
        }
    }
}

pub(super) fn binary_op(tok: &str) -> Option<(BinOp, u8)> {
    Some(match tok {
        "||" => (BinOp::Or, 1),
        "&&" => (BinOp::And, 2),
        "==" => (BinOp::Eq, 3),
        "!=" => (BinOp::Ne, 3),
        "<" => (BinOp::Lt, 3),
        "<=" => (BinOp::Le, 3),
        ">" => (BinOp::Gt, 3),
        ">=" => (BinOp::Ge, 3),
        "+" => (BinOp::Add, 4),
        "-" => (BinOp::Sub, 4),
        "|" => (BinOp::BitOr, 4),
        "^" => (BinOp::BitXor, 4),
        "*" => (BinOp::Mul, 5),
        "/" => (BinOp::Div, 5),
        "%" => (BinOp::Rem, 5),
        "<<" => (BinOp::Shl, 5),
        ">>" => (BinOp::Shr, 5),
        "&" => (BinOp::BitAnd, 5),
        "&^" => (BinOp::BitClear, 5),
        _ => return None,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn type_mismatch(
    file: &str,
    span: Range<usize>,
    code: &str,
    expected: &GoType,
    actual: &GoType,
    env: &GoTypeEnv,
    constraint: &str,
    explain: &str,
) -> Box<Diagnostic> {
    let exp = env.display_name(expected);
    let act = env.display_name(actual);
    let mut diag = go1_error(
        file,
        span,
        code,
        "type_check",
        format!("expected {exp}, found {act} (go1/0.2 performs no implicit type conversion)"),
    );
    diag.expected = Some(Box::new(exp.into()));
    diag.actual = Some(Box::new(act.into()));
    diag.constraint_id = Some(constraint.to_owned());
    diag.explain_id = Some(explain.to_owned());
    diag.note.push(
        "no machine-applicable edit is offered because implicit conversion is disallowed in Go"
            .to_owned(),
    );
    diag
}
