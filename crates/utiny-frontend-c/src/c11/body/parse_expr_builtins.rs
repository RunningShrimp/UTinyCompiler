//! `sizeof` / `_Alignof` / `offsetof` unary hooks and the explicit
//! pointer↔integer cast emitter, split out of `parse_expr.rs` and
//! `eval_sizeof_expr.rs` to keep those dispatchers within the layout budget.

use super::*;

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
        }
        Ok(None)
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
