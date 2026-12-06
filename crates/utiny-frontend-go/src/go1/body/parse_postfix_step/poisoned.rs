use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_postfix_poisoned(&mut self, expr: Expr) -> Go1Result<Expr> {
        let (root_fp, recorded) = expr.poison_info();
        if self.cursor.consume(".") {
            if self.cursor.consume("(") {
                let _ = self.cursor.expect_type(self.env);
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                let _ = self.cursor.consume(")");
                if !recorded {
                    self.record_suppressed(root_fp.as_deref());
                }
                return Ok(Expr::error_expr(expr.span.start..end, root_fp, true));
            }
            let end = self
                .cursor
                .tokens
                .next()
                .map_or(expr.span.end, |t| t.span.end);
            if !recorded {
                self.record_suppressed(root_fp.as_deref());
            }
            return Ok(Expr::error_expr(expr.span.start..end, root_fp, true));
        }
        if self.cursor.consume("(") {
            while let Some(t) = self.cursor.peek() {
                if t.text == ")" {
                    let end = t.span.end;
                    self.cursor.tokens.next();
                    if !recorded {
                        self.record_suppressed(root_fp.as_deref());
                    }
                    return Ok(Expr::error_expr(expr.span.start..end, root_fp, true));
                }
                let _ = self.parse_expr(1);
                if !self.cursor.consume(",") {
                    let _ = self.cursor.consume(")");
                    break;
                }
            }
            if !recorded {
                self.record_suppressed(root_fp.as_deref());
            }
            return Ok(Expr::error_expr(expr.span, root_fp, true));
        }
        if self.cursor.consume("[") {
            let mut depth = 1usize;
            let mut end = expr.span.end;
            while depth > 0 {
                let Some(t) = self.cursor.tokens.next() else {
                    break;
                };
                end = t.span.end;
                if t.text == "[" {
                    depth += 1;
                } else if t.text == "]" {
                    depth -= 1;
                }
            }
            if !recorded {
                self.record_suppressed(root_fp.as_deref());
            }
            return Ok(Expr::error_expr(expr.span.start..end, root_fp, true));
        }
        Ok(expr)
    }
}
