use super::*;

pub(crate) fn parse_c23_attributes(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
) -> C11Result<C23Attrs> {
    let mut attrs = C23Attrs::default();
    while matches!(
        (tokens.get(*index), tokens.get(*index + 1)),
        (
            Some(Token { kind: TokenKind::Symbol(a), .. }),
            Some(Token { kind: TokenKind::Symbol(b), .. })
        ) if a == "[" && b == "["
    ) {
        *index += 2;
        loop {
            if matches!(
                (tokens.get(*index), tokens.get(*index + 1)),
                (
                    Some(Token { kind: TokenKind::Symbol(a), .. }),
                    Some(Token { kind: TokenKind::Symbol(b), .. })
                ) if a == "]" && b == "]"
            ) {
                *index += 2;
                break;
            }
            if *index >= tokens.len() {
                return Err(c11_error(
                    file,
                    source_len..source_len,
                    "E-C11-SYNTAX",
                    "parse",
                    "unterminated C23 attribute `[[...]]`",
                ));
            }
            // Optional vendor prefix `prefix::attr`
            let mut attr_name = match tokens.get(*index) {
                Some(Token {
                    kind: TokenKind::Ident(n) | TokenKind::Keyword(n),
                    ..
                }) => {
                    *index += 1;
                    n.clone()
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
                        "expected attribute identifier inside `[[...]]`",
                    ));
                }
            };
            if matches!(
                (tokens.get(*index), tokens.get(*index + 1)),
                (
                    Some(Token { kind: TokenKind::Symbol(a), .. }),
                    Some(Token { kind: TokenKind::Symbol(b), .. })
                ) if a == ":" && b == ":"
            ) {
                *index += 2;
                if let Some(Token {
                    kind: TokenKind::Ident(n) | TokenKind::Keyword(n),
                    ..
                }) = tokens.get(*index)
                {
                    attr_name = n.clone();
                    *index += 1;
                }
            }
            // Optional attribute argument clause `(...)`
            if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "(")
            {
                *index += 1;
                let mut depth = 1usize;
                while *index < tokens.len() && depth > 0 {
                    match &tokens[*index].kind {
                        TokenKind::Symbol(s) if s == "(" => depth += 1,
                        TokenKind::Symbol(s) if s == ")" => depth -= 1,
                        _ => {}
                    }
                    *index += 1;
                }
            }
            let norm = attr_name.trim_matches('_');
            match norm {
                "nodiscard" => attrs.nodiscard = true,
                "maybe_unused" => attrs.maybe_unused = true,
                "deprecated" => attrs.deprecated = true,
                "noreturn" => attrs.noreturn = true,
                "fallthrough" => attrs.fallthrough = true,
                _ => {}
            }
            if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ",")
            {
                *index += 1;
            }
        }
    }
    Ok(attrs)
}

pub(crate) fn parse_static_assert_decl(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<()> {
    let kw_span = tokens[*index].span.clone();
    let is_c23_kw = matches!(
        tokens.get(*index),
        Some(Token { kind: TokenKind::Keyword(k), .. }) if k == "static_assert"
    );
    *index += 1;
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let cond_span = tokens
        .get(*index)
        .map(|t| t.span.clone())
        .unwrap_or_else(|| kw_span.clone());
    let cond = parse_const_i128(tokens, index, file, source_len, env)?;
    let msg = if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ",")
    {
        *index += 1;
        let mut s = String::new();
        while let Some(Token {
            kind: TokenKind::StringLit(bytes),
            ..
        }) = tokens.get(*index)
        {
            s.push_str(&String::from_utf8_lossy(bytes));
            *index += 1;
        }
        Some(s)
    } else {
        let _ = (is_c23_kw, env.mode.is_c23());
        None
    };
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    expect_slice_sym(tokens, index, ";", file, source_len)?;
    if cond == 0 {
        let detail = match msg {
            Some(m) if !m.is_empty() => format!("static assertion failed: {m}"),
            _ => "static assertion failed".to_owned(),
        };
        return Err(c11_error(
            file,
            cond_span,
            "E-C11-STATIC-ASSERT",
            "type_check",
            detail,
        ));
    }
    Ok(())
}

pub(crate) fn parse_const_i128(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    parse_const_ternary(tokens, index, file, source_len, env)
}

pub(super) fn parse_const_ternary(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let cond = parse_const_logor(tokens, index, file, source_len, env)?;
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "?") {
        *index += 1;
        let t = parse_const_i128(tokens, index, file, source_len, env)?;
        expect_slice_sym(tokens, index, ":", file, source_len)?;
        let f = parse_const_ternary(tokens, index, file, source_len, env)?;
        return Ok(if cond != 0 { t } else { f });
    }
    Ok(cond)
}

pub(super) fn parse_const_logor(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_logand(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "||")
    {
        *index += 1;
        let rhs = parse_const_logand(tokens, index, file, source_len, env)?;
        lhs = i128::from(lhs != 0 || rhs != 0);
    }
    Ok(lhs)
}

pub(super) fn parse_const_logand(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_bitor(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "&&")
    {
        *index += 1;
        let rhs = parse_const_bitor(tokens, index, file, source_len, env)?;
        lhs = i128::from(lhs != 0 && rhs != 0);
    }
    Ok(lhs)
}

pub(super) fn parse_const_bitor(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_bitxor(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "|") {
        *index += 1;
        lhs |= parse_const_bitxor(tokens, index, file, source_len, env)?;
    }
    Ok(lhs)
}

pub(super) fn parse_const_bitxor(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_bitand(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "^") {
        *index += 1;
        lhs ^= parse_const_bitand(tokens, index, file, source_len, env)?;
    }
    Ok(lhs)
}

pub(super) fn parse_const_bitand(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_eq(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "&") {
        *index += 1;
        lhs &= parse_const_eq(tokens, index, file, source_len, env)?;
    }
    Ok(lhs)
}
