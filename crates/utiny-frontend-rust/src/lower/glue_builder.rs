use super::*;

// ============================================================================
// GlueBuilder: helper for constructing drop-glue / debug / cmp synthetic fns
// ============================================================================

pub(super) struct GlueBuilder<'a, 'p, 'x> {
    pub(super) fl: &'a mut FnLower<'p, 'x>,
    pub(super) insts: Vec<Inst>,
    pub(super) blocks: Vec<BlockIrV2>,
    pub(super) scratch: usize,
}

impl<'a, 'p, 'x> GlueBuilder<'a, 'p, 'x> {
    pub(super) fn emit(&mut self, inst: Inst) {
        self.insts.push(inst);
    }

    pub(super) fn finish(mut self) -> Vec<BlockIrV2> {
        self.blocks.push(BlockIrV2 {
            instructions: std::mem::take(&mut self.insts),
            terminator: TerminatorV2::Return { count: 0 },
        });
        self.blocks
    }

    /// Drops the contents of a VALUE of `ty` currently on the stack.
    /// Drops the contents of a VALUE of `ty` currently on the stack.
    ///
    /// Compound cleanups go through per-type `__drop_val` FUNCTIONS (never structural
    /// inlining) so recursive types like `enum Expr { Add(Box<Expr>) }` terminate.
    pub(super) fn drop_value(&mut self, ty: &Ty, value_ty: TypeId) {
        let _ = value_ty;
        match ty {
            Ty::Rc(_) => {
                let rc_ty = self.fl.ty_id(ty);
                self.emit(Inst::RcDropAt {
                    rc_ty,
                    source: dummy_span(),
                });
            }
            Ty::RefGuard { .. } | Ty::RefCell(_) => {
                self.emit(Inst::Drop);
            }
            _ => {
                let glue = self.fl.drop_val_glue_for(ty);
                self.emit(Inst::CallDirect { function: glue });
            }
        }
    }
}
