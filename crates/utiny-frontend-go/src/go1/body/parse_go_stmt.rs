use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_go_stmt(&mut self) -> Go1Result<()> {
        let go_tok = self.cursor.tokens.next().expect("go");
        let call = self.parse_expr(1)?;
        let span = go_tok.span.start..call.span.end;
        if !self.emit_ir || self.current_block.is_none() {
            return Ok(());
        }
        let src = self.span(&span);
        match &call.kind {
            ExprKind::Call { function, args } => {
                let callee_name = self
                    .indices
                    .iter()
                    .find_map(|(name, &i)| (i == *function).then_some(name.as_str()))
                    .expect("callee");
                let param_tys: Vec<GoType> = self.definitions[callee_name]
                    .params
                    .iter()
                    .map(|p| p.ty.clone())
                    .collect();
                for (arg, pty) in args.iter().zip(&param_tys) {
                    self.emit_expr(arg, pty)?;
                }
                self.emit(InstructionV2::SpawnGoroutineDirect {
                    function: *function,
                    source: src,
                });
                Ok(())
            }
            ExprKind::CallDirectTyped {
                function,
                param_tys,
                args,
            } => {
                for (arg, pty) in args.iter().zip(param_tys) {
                    self.emit_expr(arg, pty)?;
                }
                self.emit(InstructionV2::SpawnGoroutineDirect {
                    function: *function,
                    source: src,
                });
                Ok(())
            }
            ExprKind::CallIndirect {
                callee,
                func_ty,
                args,
            } => {
                let GoType::Func { params, .. } = self.env.underlying(func_ty).clone() else {
                    unreachable!()
                };
                self.emit_expr(callee, func_ty)?;
                for (arg, pty) in args.iter().zip(&params) {
                    self.emit_expr(arg, pty)?;
                }
                let fir = self.env.intern_ir(func_ty);
                self.emit(InstructionV2::SpawnGoroutineIndirect {
                    func_ty: fir,
                    source: src,
                });
                Ok(())
            }
            _ => Err(go1_error(
                self.cursor.file,
                span,
                "E-GO1-SYNTAX",
                "type_check",
                "go statement requires a function or closure call",
            )),
        }
    }
}
