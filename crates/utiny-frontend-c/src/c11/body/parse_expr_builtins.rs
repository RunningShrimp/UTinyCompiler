//! `sizeof` / `_Alignof` / `offsetof` unary hooks and the explicit
//! pointer↔integer cast emitter, split out of `parse_expr.rs` and
//! `eval_sizeof_expr.rs` to keep those dispatchers within the layout budget.

use super::*;
use crate::c11::CStandardMode;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Tries the builtin unary prefixes at the current token; returns
    /// `None` when none of them matches so the caller keeps parsing.
    pub(super) fn try_parse_builtin_unary(&mut self) -> Option<C11Result<Expr>> {
        match self.parse_builtin_unary_inner() {
            Ok(Some(expr)) => Some(Ok(expr)),
            Ok(None) => None,
            Err(e) => Some(Err(e)),
        }
    }

    fn parse_builtin_unary_inner(&mut self) -> C11Result<Option<Expr>> {
        let span = self.current_span();
        if self.consume_kw("sizeof") {
            if self.peek_sym("(")
                && is_type_specifier_start(self.tokens.get(self.index + 1), self.env)
            {
                self.index += 1;
                let (ty, q) = parse_type_specifier_with_quals(
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                    self.env,
                )?;
                let (ty, _) =
                    parse_pointer_stars(ty, q, self.tokens, &mut self.index, self.file, self.env)?;
                let end = self.expect_sym(")")?.end;
                return Ok(Some(Expr::SizeofType(ty, span.start..end)));
            }
            let operand = self.parse_unary()?;
            let end = operand.span().end;
            return Ok(Some(Expr::SizeofValue(Box::new(operand), span.start..end)));
        }
        if self.consume_kw("_Alignof") || self.consume_kw("alignof") {
            self.expect_sym("(")?;
            let (ty, q) = parse_type_specifier_with_quals(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?;
            let (ty, _) =
                parse_pointer_stars(ty, q, self.tokens, &mut self.index, self.file, self.env)?;
            let end = self.expect_sym(")")?.end;
            return Ok(Some(Expr::AlignofType(ty, span.start..end)));
        }
        // offsetof(T, m) expands to this builtin (virtual stddef.h); fold the
        // member offset at parse time from the interned IR layout.
        if let Some(Token {
            kind: TokenKind::Ident(name),
            ..
        }) = self.peek()
        {
            if name == "__builtin_offsetof" {
                self.index += 1;
                self.expect_sym("(")?;
                let (ty, q) = parse_type_specifier_with_quals(
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                    self.env,
                )?;
                let (ty, _) =
                    parse_pointer_stars(ty, q, self.tokens, &mut self.index, self.file, self.env)?;
                self.expect_sym(",")?;
                let (member, member_span) = self.expect_ident()?;
                let end = self.expect_sym(")")?.end;
                let Some(offset) = self.env.offsetof_fold(&ty, &member) else {
                    let desc = self.env.display_name(&ty);
                    return Err(c11_error(
                        self.file,
                        member_span,
                        "E-TYPE-UNKNOWN-FIELD",
                        "type_check",
                        format!("offsetof: {desc} has no field {member}"),
                    ));
                };
                return Ok(Some(Expr::IntLit(C11Type::ULong, offset, span.start..end)));
            }
            // GNU constant-expression builtins (c11-native/0.5): the
            // condition folds at parse time, so the unselected
            // `__builtin_choose_expr` branch never reaches the lowering and
            // `__builtin_constant_p` answers without evaluating its operand.
            if self.env.mode == CStandardMode::C11Native {
                match name.as_str() {
                    "__builtin_choose_expr" => {
                        return Ok(Some(self.parse_choose_expr_body()?));
                    }
                    "__builtin_constant_p" => {
                        return Ok(Some(self.parse_constant_p_body(span)?));
                    }
                    _ => {}
                }
            }
        }
        Ok(None)
    }

    /// `__builtin_choose_expr(c, a, b)`: folds the constant condition and
    /// returns only the selected branch; the unselected branch parses for
    /// validity but is never lowered (clang differential: side effects in
    /// the unselected branch must not run).
    fn parse_choose_expr_body(&mut self) -> C11Result<Expr> {
        self.index += 1;
        self.expect_sym("(")?;
        let cond = parse_const_i128(
            self.tokens,
            &mut self.index,
            self.file,
            self.source_len,
            self.env,
        )?;
        self.expect_sym(",")?;
        // parse_expr_no_comma: a comma expression inside a branch would
        // swallow the argument separator.
        let yes = self.parse_expr_no_comma()?;
        self.expect_sym(",")?;
        let no = self.parse_expr_no_comma()?;
        self.expect_sym(")")?;
        Ok(if cond != 0 { yes } else { no })
    }

    /// `__builtin_constant_p(x)`: 1 when the operand folds as a constant
    /// expression, 0 otherwise; the operand is never lowered.
    fn parse_constant_p_body(&mut self, span: Range<usize>) -> C11Result<Expr> {
        self.index += 1;
        self.expect_sym("(")?;
        let entry = self.index;
        let folded = parse_const_i128(
            self.tokens,
            &mut self.index,
            self.file,
            self.source_len,
            self.env,
        )
        .is_ok()
            && matches!(
                self.tokens.get(self.index),
                Some(Token {
                    kind: TokenKind::Symbol(s),
                    ..
                }) if s == ")"
            );
        let value = if folded {
            1
        } else {
            self.index = entry;
            // Parse the operand for validity, then drop it (no IR).
            let _operand = self.parse_expr()?;
            0
        };
        let end = self.expect_sym(")")?.end;
        Ok(Expr::IntLit(C11Type::Int, value, span.start..end))
    }

    /// C11 6.3.2.3: explicit pointer↔integer casts are well-defined
    /// (implementation-defined value / mapping; null round-trips to 0).
    pub(super) fn emit_ptr_int_cast(
        &mut self,
        from: &C11Type,
        to: &C11Type,
        mode: CastMode,
        span: &Range<usize>,
    ) {
        let fir = self.env.intern_ir(from);
        let tir = self.env.intern_ir(to);
        self.emit(InstructionV2::CastAt {
            from: fir,
            to: tir,
            mode,
            source: self.span(span),
        });
    }
}
