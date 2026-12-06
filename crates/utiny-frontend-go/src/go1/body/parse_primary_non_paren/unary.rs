use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn primary_recv(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let ch_expr = self.parse_operand()?;
        let end = ch_expr.span.end;
        let cty = ch_expr.concrete_ty();
        let GoType::Chan(elem, dir) = self.env.underlying(&cty).clone() else {
            return Err(go1_error(
                self.cursor.file,
                span,
                "E-TYPE-OPERATOR",
                "type_check",
                format!(
                    "cannot receive from non-channel type {}",
                    self.env.display_name(&cty)
                ),
            ));
        };
        if dir == ChanDir::SendOnly {
            return Err(go1_error(
                self.cursor.file,
                span.start..end,
                "E-TYPE-CHAN-DIR",
                "type_check",
                "cannot receive from send-only channel",
            ));
        }
        Ok(Expr {
            span: span.start..end,
            ty: Some(*elem),
            multi: Vec::new(),
            kind: ExprKind::ChanRecv {
                chan: Box::new(ch_expr),
                chan_ty: cty,
                checked: false,
            },
        })
    }

    pub(super) fn primary_addr(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let inner = self.parse_operand()?;
        let end = inner.span.end;
        let inner_ty = inner.concrete_ty();
        let ptr_ty = GoType::Pointer(Box::new(inner_ty));
        self.env.intern_ir(&ptr_ty);
        Ok(Expr {
            span: span.start..end,
            ty: Some(ptr_ty),
            multi: Vec::new(),
            kind: ExprKind::AddrOf(Box::new(inner)),
        })
    }

    pub(super) fn primary_deref(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let inner = self.parse_operand()?;
        let end = inner.span.end;
        let deref_span = span.start..end;
        let inner_ty = inner.concrete_ty();
        let GoType::Pointer(target) = self.env.underlying(&inner_ty).clone() else {
            return Err(go1_error(
                self.cursor.file,
                span,
                "E-TYPE-OPERATOR",
                "type_check",
                format!(
                    "cannot dereference non-pointer type {}",
                    self.env.display_name(&inner_ty)
                ),
            ));
        };
        self.check_nil_deref(&inner, &deref_span)?;
        Ok(Expr {
            span: deref_span,
            ty: Some(*target),
            multi: Vec::new(),
            kind: ExprKind::Deref(Box::new(inner)),
        })
    }

    pub(super) fn primary_paren(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let mut inner = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        inner.span = span.start..end;
        Ok(inner)
    }
}
