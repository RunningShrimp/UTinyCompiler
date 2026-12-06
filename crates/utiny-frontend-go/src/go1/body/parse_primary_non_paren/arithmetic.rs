use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn primary_complex(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let r = self.parse_expr(1)?;
        self.cursor.expect(",")?;
        let i = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        self.check_builtin_complex(r, i, span.start..end)
    }

    pub(super) fn primary_real_imag(
        &mut self,
        tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let is_real = tok.text == "real";
        let arg = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        self.check_builtin_real_imag(is_real, arg, span.start..end)
    }

    pub(super) fn primary_min_max(
        &mut self,
        tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let is_min = tok.text == "min";
        let mut args = Vec::new();
        while !self.cursor.consume(")") {
            args.push(self.parse_expr(1)?);
            if self.cursor.consume(")") {
                break;
            }
            self.cursor.expect(",")?;
        }
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.start);
        if args.is_empty() {
            return Err(go1_error(
                self.cursor.file,
                span.start..end,
                "E-GO1-CALL-ARITY",
                "type_check",
                format!("{}() requires at least 1 argument", tok.text),
            ));
        }
        if args.iter().any(Expr::is_poisoned) {
            let root = args.iter().find_map(|a| a.poison_info().0);
            return Ok(Expr::error_expr(span.start..end, root, true));
        }
        // Determine unified target type from first typed argument (or default to first resolved type)
        let target_ty = if let Some(typed) = args.iter().find_map(|a| a.ty.clone()) {
            typed
        } else {
            self.resolve_expr_type(&args[0], None)?
        };
        for arg in &args {
            self.check_assignable(arg, &target_ty, None, "E-TYPE-ARGUMENT")?;
        }
        Ok(Expr {
            span: span.start..end,
            ty: Some(target_ty),
            multi: Vec::new(),
            kind: ExprKind::BuiltinMinMax { is_min, args },
        })
    }
}
