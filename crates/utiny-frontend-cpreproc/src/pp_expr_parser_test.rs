//! FIX-04 regression tests: `#if` integer literals must evaluate in `u64`
//! (the C preprocessor uses `intmax_t`/`uintmax_t` width), so
//! `ULONG_MAX 18446744073709551615UL` in the virtual `limits.h` evaluates
//! instead of failing with `E-PP-EXPR: invalid int literal`.

use super::tokenize_pp_expr_fn::{PpExprParser, tokenize_pp_expr};
use super::*;

/// Evaluates a `#if` expression body the same way `eval_if_expr` does.
fn eval(expr: &str) -> DiagnosticResult<u64> {
    let toks = tokenize_pp_expr(expr);
    let span = 0..expr.len();
    let mut parser = PpExprParser {
        toks: &toks,
        pos: 0,
        file: "probe.c",
        span: &span,
    };
    parser.parse_ternary()
}

#[test]
fn fix04_i64_max_still_passes() {
    assert_eq!(
        eval("9223372036854775807").expect("i64::MAX"),
        i64::MAX as u64
    );
}

#[test]
fn fix04_u64_max_decimal_passes() {
    assert_eq!(
        eval("18446744073709551615").expect("u64::MAX decimal"),
        u64::MAX
    );
}

#[test]
fn fix04_u64_max_with_ul_suffix_passes() {
    assert_eq!(
        eval("18446744073709551615UL").expect("u64::MAX + UL"),
        u64::MAX
    );
    assert_eq!(
        eval("18446744073709551615ULL").expect("u64::MAX + ULL"),
        u64::MAX
    );
}

#[test]
fn fix04_i63_boundary_passes() {
    assert_eq!(
        eval("9223372036854775808").expect("2^63"),
        9223372036854775808
    );
}

#[test]
fn fix04_hex_u64_max_passes() {
    assert_eq!(eval("0xFFFFFFFFFFFFFFFF").expect("hex u64::MAX"), u64::MAX);
    assert_eq!(
        eval("0xFFFFFFFFFFFFFFFFu").expect("hex u64::MAX + u"),
        u64::MAX
    );
}

#[test]
fn fix04_small_suffixes_pass() {
    assert_eq!(eval("1u").expect("1u"), 1);
    assert_eq!(eval("1UL").expect("1UL"), 1);
    assert_eq!(eval("1LL").expect("1LL"), 1);
}

#[test]
fn fix04_ulong_max_comparison_is_true() {
    // The actual limits.h usage: `#if ULONG_MAX > 0`.
    assert_eq!(eval("18446744073709551615 > 0").expect("cmp"), 1);
}

#[test]
fn fix04_negative_wraps_in_u64() {
    // `-1` in the preprocessor is `uintmax_t` wraparound, not a parse error.
    assert_eq!(eval("-1").expect("-1"), u64::MAX);
}

#[test]
fn fix04_beyond_u64_still_errors() {
    assert!(
        eval("18446744073709551616").is_err(),
        "2^64 must still fail"
    );
}

#[test]
fn fix04_undefined_identifier_is_zero() {
    assert_eq!(eval("UNDEFINED_MACRO").expect("undef"), 0);
}
