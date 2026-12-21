//! `sizeof` / `_Alignof` / `offsetof` unary hooks and the explicit
//! pointer↔integer cast emitter, split out of `parse_expr.rs` and
//! `eval_sizeof_expr.rs` to keep those dispatchers within the layout budget.

use super::*;
use crate::c11::CStandardMode;
use crate::c11::parse_abstract_type_name_fn::parse_abstract_type_name;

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
                let ty = parse_abstract_type_name(
                    ty,
                    q,
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                    self.env,
                )?;
                let end = self.expect_sym(")")?.end;
                return Ok(Some(Expr::SizeofType(ty, span.start..end)));
            }
            let operand = self.parse_unary()?;
            let end = operand.span().end;
            return Ok(Some(Expr::SizeofValue(Box::new(operand), span.start..end)));
        }
        if self.consume_kw("_Alignof") || self.consume_kw("alignof") {
            if self.peek_sym("(")
                && !is_type_specifier_start(self.tokens.get(self.index + 1), self.env)
            {
                self.index += 1;
                let operand = self.parse_expr()?;
                let end = self.expect_sym(")")?.end;
                return Ok(Some(Expr::AlignofValue(Box::new(operand), span.start..end)));
            }
            self.expect_sym("(")?;
            let (ty, q) = parse_type_specifier_with_quals(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?;
            let ty = parse_abstract_type_name(
                ty,
                q,
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?;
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
                return Ok(Some(self.parse_offsetof_body(span)?));
            }
            // W13-A: `__builtin_va_arg(ap, type-name)` — the second argument
            // is a type, so it is parsed here and not as an expression.
            if name == "__builtin_va_arg" {
                return Ok(Some(self.parse_va_arg_body(span)?));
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
                    "__builtin_types_compatible_p" => {
                        return Ok(Some(self.parse_types_compatible_p_body(span)?));
                    }
                    "__builtin_object_size" => {
                        return Ok(Some(self.parse_object_size_body(span)?));
                    }
                    "__builtin_strlen" => {
                        if let Some(expr) = self.parse_strlen_body(span)? {
                            return Ok(Some(expr));
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(None)
    }

    /// `__builtin_va_arg(ap, type-name)`: parses the operand expression and
    /// the type name and yields the `Expr::VaArg` the lowering handles.
    fn parse_va_arg_body(&mut self, span: Range<usize>) -> C11Result<Expr> {
        self.index += 1;
        self.expect_sym("(")?;
        let ap = self.parse_expr_no_comma()?;
        self.expect_sym(",")?;
        let (base, q) = parse_type_specifier_with_quals(
            self.tokens,
            &mut self.index,
            self.file,
            self.source_len,
            self.env,
        )?;
        let (ty, _) =
            parse_pointer_stars(base, q, self.tokens, &mut self.index, self.file, self.env)?;
        let end = self.expect_sym(")")?.end;
        Ok(Expr::VaArg(Box::new(ap), ty, span.start..end))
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

    /// `__builtin_strlen(<string literal>)` in the body channel: folds to a
    /// `size_t` constant from the same decoded bytes the const folder uses
    /// (N, without the NUL — W5-J). A non-literal argument restores the
    /// index and yields `None`: the call then reaches the ordinary call
    /// path, where `lower_call` lowers it to the C library `strlen`
    /// (W12-C1).
    fn parse_strlen_body(&mut self, span: Range<usize>) -> C11Result<Option<Expr>> {
        let entry = self.index;
        self.index += 1;
        self.expect_sym("(")?;
        let bytes = match crate::c11::parse_const_unary_fn::take_string_literal_bytes(
            self.tokens,
            &mut self.index,
        ) {
            Some(bytes) => bytes,
            None => {
                self.index = entry;
                return Ok(None);
            }
        };
        let end = self.expect_sym(")")?.end;
        let n = match bytes.iter().position(|&b| b == 0) {
            Some(stop) => stop,
            None => bytes.len(),
        };
        Ok(Some(Expr::IntLit(C11Type::ULong, n as _, span.start..end)))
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
        // r18 card 27: an enum is compatible with its underlying integer
        // type (C11 6.7.2.2p4), but the IR cast modes require the integer
        // carrier, not the `Enum` nominal type. Unwrap the enum operand
        // before casting (kernel `(void *)flags` in mm/rmap.c).
        let from_unwrapped = if matches!(from, C11Type::Enum(_)) {
            let under = self.env.unwrap_enum(from).clone();
            self.emit_unwrap_enum(from, &under);
            under
        } else {
            from.clone()
        };
        let (to_unwrapped, wrap_back) = if matches!(to, C11Type::Enum(_)) {
            (self.env.unwrap_enum(to).clone(), Some(to.clone()))
        } else {
            (to.clone(), None)
        };
        let fir = self.env.intern_ir(&from_unwrapped);
        let tir = self.env.intern_ir(&to_unwrapped);
        self.emit(InstructionV2::CastAt {
            from: fir,
            to: tir,
            mode,
            source: self.span(span),
        });
        if let Some(enum_ty) = wrap_back {
            let enum_ir = self.env.intern_ir(&enum_ty);
            self.emit(InstructionV2::WrapNamed {
                from: tir,
                to: enum_ir,
            });
        }
    }
}
