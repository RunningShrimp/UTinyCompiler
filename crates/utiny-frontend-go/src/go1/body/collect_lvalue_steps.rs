use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn collect_lvalue_steps(
        &mut self,
        expr: &Expr,
        steps: &mut Vec<GoLvalueStep>,
    ) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::Load(_) | ExprKind::LoadCell { .. } => Ok(()),
            ExprKind::Field { base, path } => {
                self.collect_lvalue_steps(base, steps)?;
                for &(sid, fidx) in path {
                    steps.push(GoLvalueStep::Field(sid, fidx));
                }
                Ok(())
            }
            ExprKind::Index {
                base,
                index,
                array_ty,
            } => {
                self.collect_lvalue_steps(base, steps)?;
                let idx_ty = index.ty.clone().unwrap_or(GoType::Int);
                self.emit_expr(index, &idx_ty)?;
                let idx_slot = self.new_local(&idx_ty, index.span.clone())?;
                self.emit(InstructionV2::StoreLocal(idx_slot));
                steps.push(GoLvalueStep::Index(
                    array_ty.clone(),
                    idx_slot,
                    index.span.clone(),
                ));
                Ok(())
            }
            _ => Err(go1_error(
                self.cursor.file,
                expr.span.clone(),
                "E-TYPE-ASSIGN",
                "type_check",
                "cannot assign to non-addressable expression",
            )),
        }
    }

    pub(super) fn emit_named_or_zero_return(&mut self, span: &Range<usize>) {
        if self.named_results.len() == self.results.len() {
            let names = self.named_results.clone();
            for n in &names {
                if let Some(loc) = self.find_local(n) {
                    if loc.is_heap_cell {
                        let ptr_ty = GoType::Pointer(Box::new(loc.ty.clone()));
                        let ptr_ir = self.env.intern_ir(&ptr_ty);
                        self.emit(InstructionV2::LoadLocal(loc.slot));
                        self.emit(InstructionV2::LoadPtrAt {
                            ptr_ty: ptr_ir,
                            volatile: false,
                            atomic: false,
                            source: self.span(span),
                        });
                    } else {
                        self.emit(InstructionV2::LoadLocal(loc.slot));
                    }
                }
            }
        } else {
            for rty in self.results {
                let rir = self.env.intern_ir(rty);
                self.emit(InstructionV2::ZeroInit(rir));
            }
        }
        self.end_block(TerminatorV2::Return {
            count: self.results.len(),
        });
    }

    pub(super) fn ensure_recover_block(&mut self, span: &Range<usize>) -> Option<usize> {
        if !self.emit_ir {
            return None;
        }
        if let Some(rb) = self.recover_block {
            return Some(rb);
        }
        let rb = self.new_block();
        let saved = self.current_block.replace(rb);
        self.emit_named_or_zero_return(span);
        self.current_block = saved;
        self.recover_block = Some(rb);
        Some(rb)
    }
}
