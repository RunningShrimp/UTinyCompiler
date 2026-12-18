//! Constant-context GNU builtins for the `c11-native/0.5` profile:
//! `__builtin_choose_expr`, `__builtin_constant_p`, `__builtin_expect`,
//! `__builtin_bswap{16,32,64}` and the bit-count family (`clz`/`ctz`/`ffs`/
//! `popcount`/`parity`/`clrsb`/`abs` with `_l`/`_ll`, table in
//! `bitops_const_fn`). Values are typed `ConstVal`s pinned against
//! `clang -std=gnu11` (K-11 differential run, 2026-12-17). Strict profiles
//! keep their baseline rejection: the dispatch is
//! `CStandardMode::C11Native`-gated and falls through to the pre-existing
//! "expected integer constant" diagnostic.

use super::*;

pub(in crate::c11) mod bitops_const_fn;
use bitops_const_fn::{lookup_const_bitop, parse_const_bitop};

/// Scans one balanced `__builtin_choose_expr` argument, returning the token
/// range before the top-level `,` or closing `)` (shared with the `typeof`
/// operand path, which previously owned this helper).
pub(crate) fn choose_expr_arg_range(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
) -> C11Result<(usize, usize)> {
    let start = *index;
    let mut depth = 0i32;
    loop {
        let Some(tok) = tokens.get(*index) else {
            return Err(c11_error(
                file,
                span_at(tokens, *index, source_len),
                "E-C11-SYNTAX",
                "parse",
                "unterminated __builtin_choose_expr argument",
            ));
        };
        if let TokenKind::Symbol(s) = &tok.kind {
            if depth == 0 && (s == "," || s == ")") {
                return Ok((start, *index));
            }
            match s.as_str() {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth -= 1,
                _ => {}
            }
        }
        *index += 1;
    }
}

/// `__builtin_choose_expr(c, a, b)` as a constant expression: evaluates the
/// constant condition and folds ONLY the selected branch; the unselected
/// branch is balance-scanned but never evaluated (clang semantics, GNU
/// `const_true` relies on it). The result keeps the selected branch's type.
pub(super) fn parse_const_choose_expr(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    *index += 1;
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let cond = parse_const_i128(tokens, index, file, source_len, env)?;
    expect_slice_sym(tokens, index, ",", file, source_len)?;
    let (then_start, _) = choose_expr_arg_range(tokens, index, file, source_len)?;
    expect_slice_sym(tokens, index, ",", file, source_len)?;
    let (else_start, _) = choose_expr_arg_range(tokens, index, file, source_len)?;
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    let resume = *index;
    *index = if cond != 0 { then_start } else { else_start };
    let value = parse_const_ternary(tokens, index, file, source_len, env)?;
    *index = resume;
    Ok(value)
}

/// `__builtin_constant_p(x)` as a constant expression: 1 when `x` folds as a
/// constant expression (clang: the operand is an integer constant
/// expression), 0 otherwise. The operand is never evaluated: a failed fold
/// restores the index and balance-scans past the single operand. The result
/// is int-typed (C11 6.5.3.3 logical form).
pub(super) fn parse_const_constant_p(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    *index += 1;
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let entry = *index;
    let folded = parse_const_i128(tokens, index, file, source_len, env).ok();
    let is_constant = folded.is_some()
        && matches!(
            tokens.get(*index),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == ")"
        );
    if !is_constant {
        *index = entry;
        choose_expr_arg_range(tokens, index, file, source_len)?;
    }
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(ConstVal::logical(is_constant))
}

/// `__builtin_expect(a, b)` as a constant expression passes `a` through with
/// its own type; `b` is a pure hint and is balance-scanned without being
/// evaluated.
pub(super) fn parse_const_expect(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    *index += 1;
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let value = parse_const_ternary(tokens, index, file, source_len, env)?;
    expect_slice_sym(tokens, index, ",", file, source_len)?;
    choose_expr_arg_range(tokens, index, file, source_len)?;
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(value)
}

/// `__builtin_bswap{16,32,64}(x)` as a constant expression: byte-reverses
/// the operand's bit pattern at the builtin's width (clang:
/// bswap32(0x12345678u) == 0x78563412u); the result is unsigned at the
/// builtin's width (`uint16_t` / `unsigned int` / `unsigned long long`).
pub(super) fn parse_const_bswap(
    name: &str,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    let bits: u32 = if name.ends_with("16") {
        16
    } else if name.ends_with("32") {
        32
    } else {
        64
    };
    *index += 1;
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let value = parse_const_i128(tokens, index, file, source_len, env)?;
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(ConstVal::new(bswap_bits(value, bits), bits, true))
}

/// Byte-reverses the low `bits` of `value` (bits is 16/32/64).
fn bswap_bits(value: i128, bits: u32) -> i128 {
    let mask = (1u128 << bits) - 1;
    let uv = (value as u128) & mask;
    let bytes = bits / 8;
    let mut reversed = 0u128;
    for i in 0..bytes {
        reversed |= ((uv >> (8 * i)) & 0xFF) << (8 * (bytes - 1 - i));
    }
    reversed as i128
}

/// Dispatches the GNU builtin constant forms at the current identifier
/// (c11-native/0.5 only). `None` keeps the caller on the pre-existing
/// diagnostic path so strict-profile behavior stays byte-identical.
pub(super) fn try_parse_const_gnu_builtin(
    name: &str,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> Option<C11Result<ConstVal>> {
    if env.mode != CStandardMode::C11Native {
        return None;
    }
    let res = match name {
        "__builtin_choose_expr" => parse_const_choose_expr(tokens, index, file, source_len, env),
        "__builtin_constant_p" => parse_const_constant_p(tokens, index, file, source_len, env),
        "__builtin_expect" => parse_const_expect(tokens, index, file, source_len, env),
        "__builtin_bswap16" | "__builtin_bswap32" | "__builtin_bswap64" => {
            parse_const_bswap(name, tokens, index, file, source_len, env)
        }
        "__builtin_strlen" => parse_const_strlen(tokens, index, file, source_len),
        _ => {
            let spec = lookup_const_bitop(name)?;
            parse_const_bitop(name, spec, tokens, index, file, source_len, env)
        }
    };
    Some(res)
}

pub(in crate::c11) fn span_at(tokens: &[Token], index: usize, source_len: usize) -> Range<usize> {
    tokens
        .get(index)
        .map(|t| t.span.clone())
        .unwrap_or(source_len..source_len)
}

/// `__builtin_strlen(<string literal>)` as a constant expression: the
/// character count of the concatenated literal WITHOUT the terminating NUL
/// (clang -std=gnu11: strlen("abc") == 3, strlen("") == 0, W5-J). The bytes
/// come from the same decoded token payload as W5-H's `sizeof(<string
/// literal>)` (which counts N + 1), so the two agree by construction;
/// kernel blocker: MODULE_INFO's
/// `sizeof(info) - 1 == __builtin_strlen(info)` at
/// include/linux/moduleparam.h:29-35. A non-literal argument keeps the
/// pre-existing "expected integer constant" diagnostic (clang: not an
/// integer constant expression). The result is size_t (unsigned 64-bit).
pub(super) fn parse_const_strlen(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
) -> C11Result<ConstVal> {
    let sp = span_at(tokens, *index, source_len);
    *index += 1;
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let bytes = take_string_literal_bytes(tokens, index).ok_or_else(|| {
        c11_error(
            file,
            sp,
            "E-TYPE-ARRAY-LENGTH",
            "type_check",
            "expected integer constant, found __builtin_strlen",
        )
    })?;
    let n = match bytes.iter().position(|&b| b == 0) {
        Some(stop) => stop,
        None => bytes.len(),
    };
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(ConstVal::new(i128::from(n as u64), 64, true))
}
