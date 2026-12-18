//! Bit-count GNU builtins folded in integer constant expressions
//! (`c11-native/0.5`): `clz`/`ctz`/`ffs`/`popcount`/`parity` (with `_l`/
//! `_ll`), `clrsb` (with `_l`/`_ll`) and `abs`. GCC semantics, pinned against
//! `clang -std=gnu11` (2026-12-18): the operand is converted to the builtin's
//! parameter type (`unsigned int`/`unsigned long`/`unsigned long long`/`int`/
//! `long`/`long long` at this target's widths) and the result is `int`.
//! `clz(0)`/`ctz(0)` are undefined: clang rejects them in integer constant
//! contexts (a file-scope array length is treated as a VLA, `_Static_assert`
//! says "not an integral constant expression"), so the fold fails there.
//! One `(name -> parameter type -> fold)` table drives every constant
//! context: file- and block-scope array lengths, `_Static_assert`, enum
//! values, case labels, bit-field widths, static initializers,
//! `aligned(...)` arguments and `__builtin_choose_expr` conditions.

use super::*;

/// The builtin parameter type the argument is converted to.
#[derive(Clone, Copy)]
pub(super) enum ArgTy {
    U32,
    U64,
    I32,
    I64,
}

impl ArgTy {
    fn width(self) -> u32 {
        match self {
            ArgTy::U32 | ArgTy::I32 => 32,
            ArgTy::U64 | ArgTy::I64 => 64,
        }
    }

    fn unsigned(self) -> bool {
        matches!(self, ArgTy::U32 | ArgTy::U64)
    }
}

/// The fold applied to the converted operand.
#[derive(Clone, Copy)]
pub(super) enum BitopFold {
    Clz,
    Ctz,
    Ffs,
    Popcount,
    Parity,
    Clrsb,
    Abs,
}

/// `name -> (parameter type, fold)`. The `_l`/`_ll` suffixes only widen the
/// parameter: `unsigned long` and `unsigned long long` are both 64-bit at
/// this target, so the rows share a width.
const BITOPS: &[(&str, ArgTy, BitopFold)] = &[
    ("__builtin_clz", ArgTy::U32, BitopFold::Clz),
    ("__builtin_clzl", ArgTy::U64, BitopFold::Clz),
    ("__builtin_clzll", ArgTy::U64, BitopFold::Clz),
    ("__builtin_ctz", ArgTy::U32, BitopFold::Ctz),
    ("__builtin_ctzl", ArgTy::U64, BitopFold::Ctz),
    ("__builtin_ctzll", ArgTy::U64, BitopFold::Ctz),
    ("__builtin_ffs", ArgTy::U32, BitopFold::Ffs),
    ("__builtin_ffsl", ArgTy::U64, BitopFold::Ffs),
    ("__builtin_ffsll", ArgTy::U64, BitopFold::Ffs),
    ("__builtin_popcount", ArgTy::U32, BitopFold::Popcount),
    ("__builtin_popcountl", ArgTy::U64, BitopFold::Popcount),
    ("__builtin_popcountll", ArgTy::U64, BitopFold::Popcount),
    ("__builtin_parity", ArgTy::U32, BitopFold::Parity),
    ("__builtin_parityl", ArgTy::U64, BitopFold::Parity),
    ("__builtin_parityll", ArgTy::U64, BitopFold::Parity),
    ("__builtin_clrsb", ArgTy::I32, BitopFold::Clrsb),
    ("__builtin_clrsbl", ArgTy::I64, BitopFold::Clrsb),
    ("__builtin_clrsbll", ArgTy::I64, BitopFold::Clrsb),
    ("__builtin_abs", ArgTy::I32, BitopFold::Abs),
];

/// Table lookup for the constant-context dispatch; `None` keeps the caller on
/// the pre-existing "expected integer constant" diagnostic.
pub(super) fn lookup_const_bitop(name: &str) -> Option<(ArgTy, BitopFold)> {
    BITOPS
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|&(_, arg, fold)| (arg, fold))
}

/// Parses `NAME(arg)` in a constant context and folds it to an `int` result.
pub(super) fn parse_const_bitop(
    name: &str,
    arg: ArgTy,
    fold: BitopFold,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    *index += 1;
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let operand_sp = span_at(tokens, *index, source_len);
    let value = parse_const_ternary(tokens, index, file, source_len, env)?;
    if !matches!(
        tokens.get(*index),
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) if s == ")"
    ) {
        return Err(c11_error(
            file,
            span_at(tokens, *index, source_len),
            "E-C11-SYNTAX",
            "parse",
            format!("expected ')' after {name} argument"),
        ));
    }
    *index += 1;
    let converted = value.cast(arg.width(), arg.unsigned());
    let out = fold_bitop(fold, arg, converted.bits).ok_or_else(|| {
        c11_error(
            file,
            operand_sp,
            "E-TYPE-ARRAY-LENGTH",
            "type_check",
            format!("{name}(0) is undefined; not an integer constant expression"),
        )
    })?;
    Ok(ConstVal::new(out, 32, false))
}

/// Applies the fold to the operand's converted bit pattern; `None` marks the
/// value domains where the builtin is undefined (`clz`/`ctz` of 0).
fn fold_bitop(fold: BitopFold, arg: ArgTy, bits: i128) -> Option<i128> {
    let w = arg.width();
    let u: u64 = (bits as u64) & width_mask(w);
    match fold {
        BitopFold::Clz => {
            if u == 0 {
                None
            } else {
                Some(i128::from(u.leading_zeros() - (64 - w)))
            }
        }
        BitopFold::Ctz => {
            if u == 0 {
                None
            } else {
                Some(i128::from(u.trailing_zeros()))
            }
        }
        BitopFold::Ffs => Some(if u == 0 {
            0
        } else {
            i128::from(u.trailing_zeros()) + 1
        }),
        BitopFold::Popcount => Some(i128::from(u.count_ones())),
        BitopFold::Parity => Some(i128::from(u.count_ones() & 1)),
        BitopFold::Clrsb => {
            // Redundant sign bits: XOR with the sign fill and count the
            // leading zeros above the sign bit. `xored` never has its top
            // bit set (sign extension), so the arithmetic below stays in
            // range; the i128 math keeps it panic-free regardless.
            let i: i64 = if w == 32 {
                bits as i32 as i64
            } else {
                bits as i64
            };
            let sign_fill = i >> (w - 1);
            let xored = ((i ^ sign_fill) as u64) & width_mask(w);
            let lz = i128::from(xored.leading_zeros()) - i128::from(64 - w) - 1;
            Some(lz)
        }
        BitopFold::Abs => Some(i128::from((bits as i32).wrapping_abs())),
    }
}

/// A `w`-bit mask (w is 16/32/64 at this target).
fn width_mask(w: u32) -> u64 {
    if w >= 64 { u64::MAX } else { (1u64 << w) - 1 }
}
