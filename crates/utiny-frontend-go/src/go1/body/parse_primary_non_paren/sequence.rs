use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn primary_append(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let slice = self.parse_expr(1)?;
        let st = slice.concrete_ty();
        let GoType::Slice(elem_ty) = self.env.underlying(&st).clone() else {
            return Err(go1_error(
                self.cursor.file,
                slice.span,
                "E-TYPE-ARGUMENT",
                "type_check",
                "append() first argument must be a slice",
            ));
        };
        let mut elems = Vec::new();
        let mut spread = false;
        while self.cursor.consume(",") {
            let e = self.parse_expr(1)?;
            if self.cursor.consume("...") {
                spread = true;
                let ety = e.concrete_ty();
                let ok_spread = self.env.underlying(&ety) == self.env.underlying(&st)
                    || (*elem_ty == GoType::Uint8 && *self.env.underlying(&ety) == GoType::String);
                if !ok_spread {
                    self.check_assignable(&e, &st, None, "E-TYPE-ARGUMENT")?;
                }
                elems.push(e);
                break;
            }
            self.check_assignable(&e, &elem_ty, None, "E-TYPE-ARGUMENT")?;
            elems.push(e);
        }
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        Ok(Expr {
            span: span.start..end,
            ty: Some(st.clone()),
            multi: Vec::new(),
            kind: ExprKind::BuiltinAppend {
                slice: Box::new(slice),
                elems,
                slice_ty: st,
                spread,
            },
        })
    }

    pub(super) fn primary_copy(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let dst = self.parse_expr(1)?;
        self.cursor.expect(",")?;
        let src = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        let dty = dst.concrete_ty();
        let sty = src.concrete_ty();
        if dty != sty || !matches!(self.env.underlying(&dty), GoType::Slice(_)) {
            return Err(go1_error(
                self.cursor.file,
                span,
                "E-TYPE-ARGUMENT",
                "type_check",
                "copy() requires matching slice types",
            ));
        }
        Ok(Expr {
            span: span.start..end,
            ty: Some(GoType::Int),
            multi: Vec::new(),
            kind: ExprKind::BuiltinCopy {
                dst: Box::new(dst),
                src: Box::new(src),
                slice_ty: dty,
            },
        })
    }

    pub(super) fn primary_len_cap(
        &mut self,
        tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let is_len = tok.text == "len";
        let arg = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        let arg_ty = arg.concrete_ty();
        match self.env.underlying(&arg_ty).clone() {
            GoType::Array(_, len) => Ok(Expr {
                span: span.start..end,
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::Const(ConstValue::Int(BigInt::from_u64(len))),
            }),
            GoType::Slice(_) | GoType::Chan(_, _) => Ok(Expr {
                span: span.start..end,
                ty: Some(GoType::Int),
                multi: Vec::new(),
                kind: if is_len {
                    ExprKind::BuiltinLen(Box::new(arg))
                } else {
                    ExprKind::BuiltinCap(Box::new(arg))
                },
            }),
            GoType::String | GoType::Map(_, _) if is_len => Ok(Expr {
                span: span.start..end,
                ty: Some(GoType::Int),
                multi: Vec::new(),
                kind: ExprKind::BuiltinLen(Box::new(arg)),
            }),
            _ => Err(go1_error(
                self.cursor.file,
                arg.span,
                "E-TYPE-ARGUMENT",
                "type_check",
                format!(
                    "{}() does not accept {}",
                    tok.text,
                    self.env.display_name(&arg_ty)
                ),
            )),
        }
    }
}
