use std::ops::Range;
use utiny_base::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};

// --- pp_expr_parser ---

/// FIX-04: every `#if` operand and intermediate is evaluated in `u64`
/// (C11 `uintmax_t` width), so `ULONG_MAX 18446744073709551615UL` parses;
/// the caller only consumes truthiness (`!= 0`).
impl<'a> PpExprParser<'a> {
    fn peek(&self) -> Option<&str> {
        self.toks.get(self.pos).map(String::as_str)
    }

    fn consume(&mut self, expected: &str) -> bool {
        if self.peek() == Some(expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    pub(crate) fn parse_ternary(&mut self) -> DiagnosticResult<u64> {
        let cond = self.parse_log_or()?;
        if self.consume("?") {
            let yes = self.parse_ternary()?;
            if !self.consume(":") {
                return Err(pp_err(
                    self.file,
                    self.span.clone(),
                    "E-PP-EXPR",
                    "expected ':' in #if ternary",
                ));
            }
            let no = self.parse_ternary()?;
            return Ok(if cond != 0 { yes } else { no });
        }
        Ok(cond)
    }

    fn parse_log_or(&mut self) -> DiagnosticResult<u64> {
        let mut lhs = self.parse_log_and()?;
        while self.consume("||") {
            let rhs = self.parse_log_and()?;
            lhs = u64::from(lhs != 0 || rhs != 0);
        }
        Ok(lhs)
    }

    fn parse_log_and(&mut self) -> DiagnosticResult<u64> {
        let mut lhs = self.parse_bit_or()?;
        while self.consume("&&") {
            let rhs = self.parse_bit_or()?;
            lhs = u64::from(lhs != 0 && rhs != 0);
        }
        Ok(lhs)
    }

    fn parse_bit_or(&mut self) -> DiagnosticResult<u64> {
        let mut lhs = self.parse_bit_xor()?;
        while self.consume("|") {
            lhs |= self.parse_bit_xor()?;
        }
        Ok(lhs)
    }

    fn parse_bit_xor(&mut self) -> DiagnosticResult<u64> {
        let mut lhs = self.parse_bit_and()?;
        while self.consume("^") {
            lhs ^= self.parse_bit_and()?;
        }
        Ok(lhs)
    }

    fn parse_bit_and(&mut self) -> DiagnosticResult<u64> {
        let mut lhs = self.parse_eq()?;
        while self.consume("&") {
            lhs &= self.parse_eq()?;
        }
        Ok(lhs)
    }

    fn parse_eq(&mut self) -> DiagnosticResult<u64> {
        let mut lhs = self.parse_rel()?;
        loop {
            if self.consume("==") {
                lhs = u64::from(lhs == self.parse_rel()?);
            } else if self.consume("!=") {
                lhs = u64::from(lhs != self.parse_rel()?);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_rel(&mut self) -> DiagnosticResult<u64> {
        let mut lhs = self.parse_shift()?;
        loop {
            if self.consume("<") {
                lhs = u64::from(lhs < self.parse_shift()?);
            } else if self.consume("<=") {
                lhs = u64::from(lhs <= self.parse_shift()?);
            } else if self.consume(">") {
                lhs = u64::from(lhs > self.parse_shift()?);
            } else if self.consume(">=") {
                lhs = u64::from(lhs >= self.parse_shift()?);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_shift(&mut self) -> DiagnosticResult<u64> {
        let mut lhs = self.parse_add()?;
        loop {
            if self.consume("<<") {
                let r = self.parse_add()?;
                lhs = lhs.wrapping_shl(r as u32);
            } else if self.consume(">>") {
                let r = self.parse_add()?;
                lhs = lhs.wrapping_shr(r as u32);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> DiagnosticResult<u64> {
        let mut lhs = self.parse_mul()?;
        loop {
            if self.consume("+") {
                lhs = lhs.wrapping_add(self.parse_mul()?);
            } else if self.consume("-") {
                lhs = lhs.wrapping_sub(self.parse_mul()?);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> DiagnosticResult<u64> {
        let mut lhs = self.parse_unary()?;
        loop {
            if self.consume("*") {
                lhs = lhs.wrapping_mul(self.parse_unary()?);
            } else if self.consume("/") {
                let r = self.parse_unary()?;
                if r == 0 {
                    return Err(pp_err(
                        self.file,
                        self.span.clone(),
                        "E-PP-EXPR",
                        "division by zero in #if",
                    ));
                }
                lhs = lhs.wrapping_div(r);
            } else if self.consume("%") {
                let r = self.parse_unary()?;
                if r == 0 {
                    return Err(pp_err(
                        self.file,
                        self.span.clone(),
                        "E-PP-EXPR",
                        "modulo by zero in #if",
                    ));
                }
                lhs = lhs.wrapping_rem(r);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> DiagnosticResult<u64> {
        if self.consume("!") {
            return Ok(u64::from(self.parse_unary()? == 0));
        }
        if self.consume("~") {
            return Ok(!self.parse_unary()?);
        }
        if self.consume("-") {
            return Ok(self.parse_unary()?.wrapping_neg());
        }
        if self.consume("+") {
            return self.parse_unary();
        }
        if self.consume("(") {
            let v = self.parse_ternary()?;
            if !self.consume(")") {
                return Err(pp_err(
                    self.file,
                    self.span.clone(),
                    "E-PP-EXPR",
                    "expected ')' in #if",
                ));
            }
            return Ok(v);
        }
        let Some(tok) = self.peek().map(ToOwned::to_owned) else {
            return Err(pp_err(
                self.file,
                self.span.clone(),
                "E-PP-EXPR",
                "expected operand in #if",
            ));
        };
        self.pos += 1;
        if tok.starts_with('\'') && tok.ends_with('\'') && tok.len() >= 3 {
            let ch = tok.as_bytes()[1];
            return Ok(u64::from(ch));
        }
        let cleaned = tok.trim_end_matches(['u', 'U', 'l', 'L']);
        if let Some(hex) = cleaned
            .strip_prefix("0x")
            .or_else(|| cleaned.strip_prefix("0X"))
        {
            return u64::from_str_radix(hex, 16).map_err(|_| {
                pp_err(
                    self.file,
                    self.span.clone(),
                    "E-PP-EXPR",
                    format!("invalid hex literal {tok}"),
                )
            });
        }
        if cleaned.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            return cleaned.parse::<u64>().map_err(|_| {
                pp_err(
                    self.file,
                    self.span.clone(),
                    "E-PP-EXPR",
                    format!("invalid int literal {tok}"),
                )
            });
        }
        // Per C11 6.10.1: undefined identifiers evaluate to 0
        Ok(0)
    }
}

pub(crate) fn pp_err(
    file: &str,
    span: Range<usize>,
    code: &str,
    msg: impl Into<String>,
) -> Box<Diagnostic> {
    c11_error(file, span, code, "preprocess", msg)
}

/// A `user_source` diagnostic with `code` and `stage` at `span` of `file`.
pub fn c11_error(
    file: &str,
    span: Range<usize>,
    code: &str,
    stage: &str,
    message: impl Into<String>,
) -> Box<Diagnostic> {
    let mut diag =
        Diagnostic::project_config(code, message, "check the C11 source against c11/0.2 rules");
    diag.category = "user_source".to_owned();
    diag.stage = stage.to_owned();
    diag.primary = Some(Box::new(SourceSpan {
        file: file.to_owned(),
        start: span.start,
        end: span.end,
    }));
    diag
}

// --- tokenize_pp_expr_fn ---

pub(crate) fn tokenize_pp_expr(s: &str) -> Vec<String> {
    let mut toks = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let rest = &s[i..];
        if let Some(op) = ["||", "&&", "==", "!=", "<=", ">=", "<<", ">>"]
            .into_iter()
            .find(|o| rest.starts_with(o))
        {
            toks.push(op.to_owned());
            i += op.len();
            continue;
        }
        if b[i].is_ascii_alphanumeric() || b[i] == b'_' {
            let start = i;
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            toks.push(s[start..i].to_owned());
            continue;
        }
        if b[i] == b'\'' {
            let start = i;
            i += 1;
            while i < b.len() {
                if b[i] == b'\\' && i + 1 < b.len() {
                    i += 2;
                    continue;
                }
                if b[i] == b'\'' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            toks.push(s[start..i].to_owned());
            continue;
        }
        toks.push((b[i] as char).to_string());
        i += 1;
    }
    toks
}

pub(crate) struct PpExprParser<'a> {
    pub(crate) toks: &'a [String],
    pub(crate) pos: usize,
    pub(crate) file: &'a str,
    pub(crate) span: &'a Range<usize>,
}

#[cfg(test)]
mod tests {
    use crate::expr::{PpExprParser, tokenize_pp_expr};
    // FIX-04 regression tests: `#if` integer literals must evaluate in `u64`
    // (the C preprocessor uses `intmax_t`/`uintmax_t` width), so
    // `ULONG_MAX 18446744073709551615UL` in the virtual `limits.h` evaluates
    // instead of failing with `E-PP-EXPR: invalid int literal`.

    use utiny_base::diagnostic::DiagnosticResult;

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
}
