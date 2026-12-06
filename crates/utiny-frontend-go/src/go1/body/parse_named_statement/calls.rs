use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Handles a discarded statement-level call to a generic function.
    pub(super) fn parse_generic_call_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let call = self.parse_generic_call(first)?;
        self.emit_multi_expr(&call)?;
        let drop_count = if !call.multi.is_empty() {
            call.multi.len()
        } else if call.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
            1
        } else {
            0
        };
        for _ in 0..drop_count {
            self.emit(InstructionV2::Drop);
        }
        Ok(())
    }

    /// Handles a discarded statement-level call through a local callee or package function.
    pub(super) fn parse_indirect_call_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let call = if let Some(local) = self.find_local(first.text) {
            self.mark_local_read(first.text);
            let callee = Expr {
                span: first.span.clone(),
                ty: Some(local.ty.clone()),
                multi: Vec::new(),
                kind: if local.is_heap_cell {
                    ExprKind::LoadCell {
                        slot: local.slot,
                        ty: local.ty,
                    }
                } else {
                    ExprKind::Load(local.slot)
                },
            };
            self.parse_indirect_call(callee)?
        } else {
            self.parse_call(first)?
        };
        self.emit_multi_expr(&call)?;
        let drop_count = if !call.multi.is_empty() {
            call.multi.len()
        } else if call.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
            1
        } else {
            0
        };
        for _ in 0..drop_count {
            self.emit(InstructionV2::Drop);
        }
        Ok(())
    }

    /// Handles a discarded statement-level call on a package-level variable chain.
    pub(super) fn parse_pkgvar_call_stmt(&mut self, first: &Token<'a>) -> Go1Result<bool> {
        let pkgvar_name = format!("__utiny_pkgvar_{}", first.text);
        if self.find_local(first.text).is_none() {
            if let Some(vdecl) = self.definitions.get(&pkgvar_name) {
                if let Some(&vidx) = self.indices.get(&pkgvar_name) {
                    let ty = vdecl.results.first().cloned().unwrap_or(GoType::Unit);
                    let mut lhs = Expr {
                        span: first.span.clone(),
                        ty: Some(ty),
                        multi: Vec::new(),
                        kind: ExprKind::CallDirectTyped {
                            function: vidx,
                            param_tys: Vec::new(),
                            args: Vec::new(),
                        },
                    };
                    lhs = self.parse_postfix(lhs)?;
                    if matches!(
                        lhs.kind,
                        ExprKind::CallMethod { .. }
                            | ExprKind::CallInterface { .. }
                            | ExprKind::CallIndirect { .. }
                            | ExprKind::CallDirectTyped { .. }
                    ) {
                        self.emit_multi_expr(&lhs)?;
                        let drop_count = if !lhs.multi.is_empty() {
                            lhs.multi.len()
                        } else if lhs.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
                            1
                        } else {
                            0
                        };
                        for _ in 0..drop_count {
                            self.emit(InstructionV2::Drop);
                        }
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// Handles a discarded statement-level method, interface or indirect call.
    pub(super) fn parse_discarded_call_stmt(
        &mut self,
        first: &Token<'a>,
        lhs: &Expr,
    ) -> Go1Result<()> {
        self.mark_local_read(first.text);
        self.emit_multi_expr(lhs)?;
        let drop_count = if !lhs.multi.is_empty() {
            lhs.multi.len()
        } else if lhs.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
            1
        } else {
            0
        };
        for _ in 0..drop_count {
            self.emit(InstructionV2::Drop);
        }
        Ok(())
    }
}
