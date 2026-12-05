use super::*;

pub(super) fn parse_const_eq(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_rel(tokens, index, file, source_len, env)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "==")
        {
            *index += 1;
            let rhs = parse_const_rel(tokens, index, file, source_len, env)?;
            lhs = i128::from(lhs == rhs);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "!=")
        {
            *index += 1;
            let rhs = parse_const_rel(tokens, index, file, source_len, env)?;
            lhs = i128::from(lhs != rhs);
        } else {
            break;
        }
    }
    Ok(lhs)
}

pub(super) fn parse_const_rel(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_shift(tokens, index, file, source_len, env)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "<")
        {
            *index += 1;
            let rhs = parse_const_shift(tokens, index, file, source_len, env)?;
            lhs = i128::from(lhs < rhs);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "<=")
        {
            *index += 1;
            let rhs = parse_const_shift(tokens, index, file, source_len, env)?;
            lhs = i128::from(lhs <= rhs);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ">")
        {
            *index += 1;
            let rhs = parse_const_shift(tokens, index, file, source_len, env)?;
            lhs = i128::from(lhs > rhs);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ">=")
        {
            *index += 1;
            let rhs = parse_const_shift(tokens, index, file, source_len, env)?;
            lhs = i128::from(lhs >= rhs);
        } else {
            break;
        }
    }
    Ok(lhs)
}

pub(super) fn parse_const_shift(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_add(tokens, index, file, source_len, env)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "<<")
        {
            *index += 1;
            let rhs = parse_const_add(tokens, index, file, source_len, env)?;
            lhs = lhs.wrapping_shl((rhs.clamp(0, 127)) as u32);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ">>")
        {
            *index += 1;
            let rhs = parse_const_add(tokens, index, file, source_len, env)?;
            lhs = lhs.wrapping_shr((rhs.clamp(0, 127)) as u32);
        } else {
            break;
        }
    }
    Ok(lhs)
}

pub(super) fn parse_const_add(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_mul(tokens, index, file, source_len, env)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "+")
        {
            *index += 1;
            lhs = lhs.wrapping_add(parse_const_mul(tokens, index, file, source_len, env)?);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "-")
        {
            *index += 1;
            lhs = lhs.wrapping_sub(parse_const_mul(tokens, index, file, source_len, env)?);
        } else {
            break;
        }
    }
    Ok(lhs)
}

pub(super) fn parse_const_mul(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let mut lhs = parse_const_unary(tokens, index, file, source_len, env)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "*")
        {
            *index += 1;
            lhs = lhs.wrapping_mul(parse_const_unary(tokens, index, file, source_len, env)?);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "/")
        {
            *index += 1;
            let rhs = parse_const_unary(tokens, index, file, source_len, env)?;
            if rhs == 0 {
                return Err(c11_error(
                    file,
                    source_len..source_len,
                    "E-TYPE-ARRAY-LENGTH",
                    "type_check",
                    "division by zero in constant expression",
                ));
            }
            lhs = lhs.wrapping_div(rhs);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "%")
        {
            *index += 1;
            let rhs = parse_const_unary(tokens, index, file, source_len, env)?;
            if rhs == 0 {
                return Err(c11_error(
                    file,
                    source_len..source_len,
                    "E-TYPE-ARRAY-LENGTH",
                    "type_check",
                    "modulo by zero in constant expression",
                ));
            }
            lhs = lhs.wrapping_rem(rhs);
        } else {
            break;
        }
    }
    Ok(lhs)
}
