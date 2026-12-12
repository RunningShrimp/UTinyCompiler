use super::*;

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
