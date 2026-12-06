use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Handles a `close(channel)` statement.
    pub(super) fn parse_close_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let ch_expr = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        let cty = ch_expr.concrete_ty();
        let GoType::Chan(_, dir) = self.env.underlying(&cty).clone() else {
            return Err(go1_error(
                self.cursor.file,
                ch_expr.span,
                "E-TYPE-ARGUMENT",
                "type_check",
                "close() requires a channel argument",
            ));
        };
        if dir == ChanDir::RecvOnly {
            return Err(go1_error(
                self.cursor.file,
                first.span.start..end,
                "E-TYPE-CHAN-DIR",
                "type_check",
                "cannot close receive-only channel",
            ));
        }
        if let ExprKind::Load(slot) | ExprKind::LoadCell { slot, .. } = ch_expr.kind {
            self.set_slot_closed(slot, true, Some(first.span.start..end));
        }
        if self.emit_ir && self.current_block.is_some() {
            self.emit_expr(&ch_expr, &cty)?;
            let u = self.emit_unwrap_to_underlying(&cty);
            let cir = self.env.intern_ir(&u);
            self.emit(InstructionV2::ChanCloseAt {
                chan_ty: cir,
                source: self.span(&(first.span.start..end)),
            });
        }
        Ok(())
    }

    /// Handles a `panic(value)` statement.
    pub(super) fn parse_panic_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let msg = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        let any_ty = GoType::Interface(0);
        if self.emit_ir && self.current_block.is_some() {
            self.emit_expr(&msg, &any_ty)?;
            let any_ir = self.env.intern_ir(&any_ty);
            self.emit(InstructionV2::PanicAt {
                any_ty: any_ir,
                source: self.span(&(first.span.start..end)),
            });
        }
        Ok(())
    }

    /// Handles a `copy(dst, src)` statement.
    pub(super) fn parse_copy_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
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
                first.span.start..end,
                "E-TYPE-ARGUMENT",
                "type_check",
                "copy() requires matching slice types",
            ));
        }
        let copy_expr = Expr {
            span: first.span.start..end,
            ty: Some(GoType::Int),
            multi: Vec::new(),
            kind: ExprKind::BuiltinCopy {
                dst: Box::new(dst),
                src: Box::new(src),
                slice_ty: dty,
            },
        };
        self.emit_expr(&copy_expr, &GoType::Int)?;
        self.emit(InstructionV2::Drop);
        Ok(())
    }

    /// Handles a `delete(map, key)` statement.
    pub(super) fn parse_delete_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let map_expr = self.parse_expr(1)?;
        self.cursor.expect(",")?;
        let key_expr = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        let mty = map_expr.concrete_ty();
        let GoType::Map(kty, _) = self.env.underlying(&mty).clone() else {
            return Err(go1_error(
                self.cursor.file,
                map_expr.span,
                "E-TYPE-ARGUMENT",
                "type_check",
                "delete() first argument must be a map",
            ));
        };
        self.check_assignable(&key_expr, &kty, None, "E-TYPE-ARGUMENT")?;
        if self.emit_ir && self.current_block.is_some() {
            self.emit_expr(&map_expr, &mty)?;
            self.emit_unwrap_to_underlying(&mty);
            self.emit_expr(&key_expr, &kty)?;
            let map_under = self.env.underlying(&mty).clone();
            let map_ir = self.env.intern_ir(&map_under);
            self.emit(InstructionV2::MapDeleteAt {
                map_ty: map_ir,
                source: self.span(&(first.span.start..end)),
            });
        }
        Ok(())
    }
}
