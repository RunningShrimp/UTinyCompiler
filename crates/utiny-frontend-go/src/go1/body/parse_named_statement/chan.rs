use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Handles a channel send after `<-` was consumed.
    pub(super) fn parse_channel_send_stmt(&mut self, lhs: Expr) -> Go1Result<()> {
        let raw_val = self.parse_expr(1)?;
        let cty = lhs.concrete_ty();
        let GoType::Chan(elem_ty, dir) = self.env.underlying(&cty).clone() else {
            return Err(go1_error(
                self.cursor.file,
                lhs.span,
                "E-TYPE-OPERATOR",
                "type_check",
                format!(
                    "cannot send to non-channel type {}",
                    self.env.display_name(&cty)
                ),
            ));
        };
        let val = self.resolve_generic_func_ref(raw_val, &elem_ty)?;
        if dir == ChanDir::RecvOnly {
            return Err(go1_error(
                self.cursor.file,
                lhs.span.start..val.span.end,
                "E-TYPE-CHAN-DIR",
                "type_check",
                "cannot send to receive-only channel",
            ));
        }
        if let ExprKind::Load(slot) | ExprKind::LoadCell { slot, .. } = lhs.kind {
            self.mark_slot_read(slot);
            if let Some((cname, cloc)) = self.find_local_by_slot(slot) {
                if cloc.definitely_closed {
                    let cspan = cloc.close_span.clone();
                    let mut err = go1_error(
                        self.cursor.file,
                        lhs.span.start..val.span.end,
                        "E-CHECK-CHAN-CLOSED-SEND",
                        "type_check",
                        format!("send on closed channel `{cname}`"),
                    );
                    err.anchor = Some(format!("fn:{}/closed_send:{cname}", self.function));
                    if let Some(sp) = cspan {
                        err.related.push(
                            RelatedSpan::new(
                                self.cursor.file,
                                sp.start,
                                sp.end,
                                format!("channel `{cname}` closed here"),
                            )
                            .with_kind("close"),
                        );
                    }
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        return Ok(());
                    }
                    return Err(err);
                }
            }
        }
        self.check_assignable(&val, &elem_ty, None, "E-TYPE-ASSIGN")?;
        if self.emit_ir && self.current_block.is_some() {
            let sp = self.span(&(lhs.span.start..val.span.end));
            self.emit_expr(&lhs, &cty)?;
            let u = self.emit_unwrap_to_underlying(&cty);
            let cir = self.env.intern_ir(&u);
            self.emit_expr(&val, &elem_ty)?;
            self.emit(InstructionV2::ChanSendAt {
                chan_ty: cir,
                source: sp,
            });
        }
        Ok(())
    }
}
