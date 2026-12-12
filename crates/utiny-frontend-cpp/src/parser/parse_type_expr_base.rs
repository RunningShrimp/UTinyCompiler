use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_type_expr_base(&mut self) -> Result<TypeExpr, ()> {
        let start = self.cur_span().start;
        let mut is_const = false;
        let mut is_volatile = false;
        loop {
            if self.consume_kw("const") {
                is_const = true;
            } else if self.consume_kw("volatile") {
                is_volatile = true;
            } else if self.consume_kw("typename")
                || self.consume_kw("struct")
                || self.consume_kw("class")
                || self.consume_kw("enum")
                || self.consume_kw("union")
            {
                // elaborated type specifier
            } else {
                break;
            }
        }

        if self.consume_kw("void") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::Void,
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("bool") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::Bool,
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("auto") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::Auto,
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("decltype") {
            self.expect_sym("(")?;
            // Comma form `decltype(a, b)`: each top-level comma separates
            // another operand; the last one determines the value type.
            let mut e = self.parse_expr()?;
            while self.consume_sym(",") {
                e = self.parse_expr()?;
            }
            let end = self.expect_sym(")")?.end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::Decltype(Box::new(e)),
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("char8_t") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::UChar,
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("char16_t") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::UShort,
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("char32_t") || self.consume_kw("wchar_t") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::UInt,
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("float") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::Float,
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("double") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::Double,
                is_const,
                is_volatile,
                start..end,
            ));
        }

        // Integral type combinations: signed/unsigned/short/long/char/int
        let mut saw_int_spec = false;
        let mut is_signed = false;
        let mut is_unsigned = false;
        let mut is_char = false;
        let mut is_short = false;
        let mut long_cnt = 0_u8;
        let mut is_double = false;
        loop {
            if self.consume_kw("signed") {
                is_signed = true;
                saw_int_spec = true;
            } else if self.consume_kw("unsigned") {
                is_unsigned = true;
                saw_int_spec = true;
            } else if self.consume_kw("char") {
                is_char = true;
                saw_int_spec = true;
            } else if self.consume_kw("short") {
                is_short = true;
                saw_int_spec = true;
            } else if self.consume_kw("long") {
                long_cnt = long_cnt.saturating_add(1);
                saw_int_spec = true;
            } else if self.consume_kw("int") {
                saw_int_spec = true;
            } else if saw_int_spec && self.consume_kw("double") {
                is_double = true;
            } else if saw_int_spec && self.consume_kw("const") {
                is_const = true;
            } else {
                break;
            }
        }
        if saw_int_spec {
            let kind = if is_double {
                TypeExprKind::Double
            } else if is_char {
                if is_unsigned {
                    TypeExprKind::UChar
                } else if is_signed {
                    TypeExprKind::SChar
                } else {
                    TypeExprKind::Char
                }
            } else if is_short {
                if is_unsigned {
                    TypeExprKind::UShort
                } else {
                    TypeExprKind::Short
                }
            } else if long_cnt >= 2 {
                if is_unsigned {
                    TypeExprKind::ULongLong
                } else {
                    TypeExprKind::LongLong
                }
            } else if long_cnt == 1 {
                if is_unsigned {
                    TypeExprKind::ULong
                } else {
                    TypeExprKind::Long
                }
            } else if is_unsigned {
                TypeExprKind::UInt
            } else {
                TypeExprKind::Int
            };
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(kind, is_const, is_volatile, start..end));
        }

        // Qualified type name (e.g. `std::vector<int>`, `::std::exception`, `MyClass`)
        let qn = self.parse_qualified_name(true)?;
        let end = qn.span.end;
        Ok(self.finish_trailing_cv(TypeExprKind::Named(qn), is_const, is_volatile, start..end))
    }

    fn finish_trailing_cv(
        &mut self,
        kind: TypeExprKind,
        mut is_const: bool,
        mut is_volatile: bool,
        span: Span,
    ) -> TypeExpr {
        loop {
            if self.consume_kw("const") {
                is_const = true;
            } else if self.consume_kw("volatile") {
                is_volatile = true;
            } else {
                break;
            }
        }
        TypeExpr {
            kind,
            is_const,
            is_volatile,
            span,
        }
    }

    pub(super) fn parse_qualified_name(
        &mut self,
        allow_template_args: bool,
    ) -> Result<QualifiedName, ()> {
        let start = self.cur_span().start;
        let global = self.consume_sym("::");
        let mut segments = Vec::new();
        loop {
            let (name, nsp) = self.expect_ident()?;
            let template_args = if allow_template_args && self.peek_sym("<") {
                self.parse_template_args()?
            } else {
                Vec::new()
            };
            segments.push(QualifiedSeg {
                name,
                template_args,
                span: nsp,
            });
            if !self.consume_sym("::") {
                break;
            }
            let _ = self.consume_kw("template");
        }
        let end = self.prev_span().end;
        Ok(QualifiedName {
            global,
            segments,
            span: start..end,
        })
    }

    pub(super) fn parse_block_stmts(&mut self) -> Result<(Vec<Stmt>, usize), ()> {
        self.enter_depth()?;
        let res = (|| {
            self.expect_sym("{")?;
            let mut stmts = Vec::new();
            while !self.at_end() && !self.peek_sym("}") {
                let prev = self.pos;
                match self.parse_stmt() {
                    Ok(s) => stmts.push(s),
                    Err(()) => {
                        if !self.sync_to_stmt_or_item(prev) {
                            break;
                        }
                    }
                }
            }
            let end = self.expect_sym("}")?.end;
            Ok((stmts, end))
        })();
        self.leave_depth();
        res
    }

    pub(super) fn parse_stmt(&mut self) -> Result<Stmt, ()> {
        self.enter_depth()?;
        let res = self.parse_stmt_inner();
        self.leave_depth();
        res
    }
}
