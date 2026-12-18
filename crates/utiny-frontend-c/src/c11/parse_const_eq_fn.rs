use std::cmp::Ordering;

use super::*;

/// Untyped entry point kept for the existing call sites (array lengths, enum
/// values, bitfield widths, `static_assert`): folds the expression and
/// returns its stored value. Unsigned results are their non-negative value,
/// e.g. `(u64)(~0U)` folds to 4294967295 (K-14).
pub(crate) fn parse_const_i128(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    Ok(parse_const_ternary(tokens, index, file, source_len, env)?.bits)
}

pub(super) fn parse_const_ternary(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    let cond = parse_const_logor(tokens, index, file, source_len, env)?;
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "?") {
        *index += 1;
        // GNU `a ?: b`: the condition value itself is the taken branch
        // (its own value when non-zero), typed via the same UAC as `a ? a : b`.
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ":")
        {
            *index += 1;
            let f = parse_const_ternary(tokens, index, file, source_len, env)?;
            let (ac, fc) = ConstVal::conditional(cond, f);
            return Ok(if cond.bits != 0 { ac } else { fc });
        }
        let t = parse_const_ternary(tokens, index, file, source_len, env)?;
        expect_slice_sym(tokens, index, ":", file, source_len)?;
        let f = parse_const_ternary(tokens, index, file, source_len, env)?;
        // C11 6.5.15: both ?: result operands take the usual arithmetic
        // conversions, e.g. `(1 ? -1 : 1U) > 0` holds.
        let (tc, fc) = ConstVal::conditional(t, f);
        return Ok(if cond.bits != 0 { tc } else { fc });
    }
    Ok(cond)
}

pub(super) fn parse_const_logor(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    let mut lhs = parse_const_logand(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "||")
    {
        *index += 1;
        let rhs = parse_const_logand(tokens, index, file, source_len, env)?;
        lhs = ConstVal::logical(lhs.bits != 0 || rhs.bits != 0);
    }
    Ok(lhs)
}

pub(super) fn parse_const_logand(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    let mut lhs = parse_const_bitor(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "&&")
    {
        *index += 1;
        let rhs = parse_const_bitor(tokens, index, file, source_len, env)?;
        lhs = ConstVal::logical(lhs.bits != 0 && rhs.bits != 0);
    }
    Ok(lhs)
}

pub(super) fn parse_const_bitor(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    let mut lhs = parse_const_bitxor(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "|") {
        *index += 1;
        lhs = ConstVal::bitor(
            lhs,
            parse_const_bitxor(tokens, index, file, source_len, env)?,
        );
    }
    Ok(lhs)
}

pub(super) fn parse_const_bitxor(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    let mut lhs = parse_const_bitand(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "^") {
        *index += 1;
        lhs = ConstVal::bitxor(
            lhs,
            parse_const_bitand(tokens, index, file, source_len, env)?,
        );
    }
    Ok(lhs)
}

pub(super) fn parse_const_bitand(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    let mut lhs = parse_const_eq(tokens, index, file, source_len, env)?;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "&") {
        *index += 1;
        lhs = ConstVal::bitand(lhs, parse_const_eq(tokens, index, file, source_len, env)?);
    }
    Ok(lhs)
}

pub(super) fn parse_const_eq(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    let mut lhs = parse_const_rel(tokens, index, file, source_len, env)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "==")
        {
            *index += 1;
            let rhs = parse_const_rel(tokens, index, file, source_len, env)?;
            lhs = ConstVal::logical(ConstVal::cmp(lhs, rhs) == Ordering::Equal);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "!=")
        {
            *index += 1;
            let rhs = parse_const_rel(tokens, index, file, source_len, env)?;
            lhs = ConstVal::logical(ConstVal::cmp(lhs, rhs) != Ordering::Equal);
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
) -> C11Result<ConstVal> {
    let mut lhs = parse_const_shift(tokens, index, file, source_len, env)?;
    loop {
        let kind = match tokens.get(*index) {
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == "<" => Some(0_u8),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == "<=" => Some(1),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == ">" => Some(2),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == ">=" => Some(3),
            _ => None,
        };
        let Some(kind) = kind else { break };
        *index += 1;
        let rhs = parse_const_shift(tokens, index, file, source_len, env)?;
        let ord = ConstVal::cmp(lhs, rhs);
        lhs = ConstVal::logical(match kind {
            0 => ord == Ordering::Less,
            1 => ord != Ordering::Greater,
            2 => ord == Ordering::Greater,
            _ => ord != Ordering::Less,
        });
    }
    Ok(lhs)
}

pub(super) fn parse_const_shift(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    let mut lhs = parse_const_add(tokens, index, file, source_len, env)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "<<")
        {
            *index += 1;
            let rhs = parse_const_add(tokens, index, file, source_len, env)?;
            lhs = ConstVal::shl(lhs, rhs);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ">>")
        {
            *index += 1;
            let rhs = parse_const_add(tokens, index, file, source_len, env)?;
            lhs = ConstVal::shr(lhs, rhs);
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
) -> C11Result<ConstVal> {
    let mut lhs = parse_const_mul(tokens, index, file, source_len, env)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "+")
        {
            *index += 1;
            lhs = ConstVal::add(lhs, parse_const_mul(tokens, index, file, source_len, env)?);
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "-")
        {
            *index += 1;
            lhs = ConstVal::sub(lhs, parse_const_mul(tokens, index, file, source_len, env)?);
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
) -> C11Result<ConstVal> {
    let mut lhs = parse_const_unary(tokens, index, file, source_len, env)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "*")
        {
            *index += 1;
            lhs = ConstVal::mul(
                lhs,
                parse_const_unary(tokens, index, file, source_len, env)?,
            );
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "/")
        {
            *index += 1;
            let rhs = parse_const_unary(tokens, index, file, source_len, env)?;
            lhs = ConstVal::div(lhs, rhs).ok_or_else(|| {
                c11_error(
                    file,
                    source_len..source_len,
                    "E-TYPE-ARRAY-LENGTH",
                    "type_check",
                    "division by zero in constant expression",
                )
            })?;
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "%")
        {
            *index += 1;
            let rhs = parse_const_unary(tokens, index, file, source_len, env)?;
            lhs = ConstVal::rem(lhs, rhs).ok_or_else(|| {
                c11_error(
                    file,
                    source_len..source_len,
                    "E-TYPE-ARRAY-LENGTH",
                    "type_check",
                    "modulo by zero in constant expression",
                )
            })?;
        } else {
            break;
        }
    }
    Ok(lhs)
}
